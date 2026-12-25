import { DatabaseSync } from "node:sqlite";
import { existsSync, readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { test, expect, apiHeaders, binary, credentials, dropId, login, loginHttp, ownerHash, startServer, upload } from "./server.mjs";

const noRedirect = { maxRedirects: 0 };
const partial = { "HX-Request": "true" };

test("a share called fonts coexists with real fonts, including its trailing slash", async ({ request, page }) => {
    const file = await upload(request);
    const csrf = await loginHttp(request);
    const id = await dropId(request, file.slug);
    const update = (handler, fields) => request.post(`/drops/${file.slug}?handler=${handler}`, {
        form: { __RequestVerificationToken: csrf, DropId: id, ...fields }, headers: partial,
    });
    await update("Access", { Access: "public" });
    const rename = await update("Slug", { SlugInput: "fonts" });
    expect(rename.headers()["hx-redirect"]).toBe("/drops/fonts");
    for (const path of ["/fonts", "/fonts/"]) {
        const response = await page.request.get(path, noRedirect);
        expect(response.status()).toBe(200);
        expect(await response.text()).toContain("sample.txt");
    }
    expect(await (await page.request.get("/D/fonts/")).text()).toBe("0123456789");
    expect((await page.request.get("/fonts/Pretendard-Regular.woff2")).status()).toBe(200);
    expect((await page.request.get("/Fonts", noRedirect)).status()).toBe(302);
});

test("route literals ignore case and one final slash while preserving the slug and query", async ({ request }) => {
    expect((await request.get("/Login/", noRedirect)).status()).toBe(200);
    expect((await request.get("/api/upload", noRedirect)).status()).toBe(405);
    const created = await request.post("/API/UPLOAD/", {
        headers: apiHeaders,
        multipart: { file: { name: "route.txt", mimeType: "text/plain", buffer: Buffer.from("ok") } },
    });
    expect(created.status()).toBe(200);
    const { slug } = await created.json();
    const detail = "/Drops/" + slug + "/";
    const denied = await request.get(detail, noRedirect);
    expect(denied.status()).toBe(302);
    expect(new URL(denied.headers().location, denied.url()).searchParams.get("ReturnUrl")).toBe(detail);
    await loginHttp(request);
    expect((await request.get("/Index/", noRedirect)).status()).toBe(200);
    expect((await request.get(detail)).status()).toBe(200);
    expect((await request.get("/D/" + slug + "/?Inline=true")).headers()["content-disposition"]).toContain("inline;");
    expect((await request.get("/d/" + slug.toUpperCase())).status()).toBe(404);
    expect((await request.get("/d/" + slug + "//")).status()).toBe(404);
    expect((await request.get("/api/upload")).status()).toBe(405);
});

test("conditional downloads resume only for a current file and normalize ranges", async ({ request }) => {
    const file = await upload(request);
    await loginHttp(request);
    const path = "/d/" + file.slug;
    const get = (headers) => request.get(path, { headers });
    const current = (await get({})).headers()["last-modified"];
    expect(current).toBeTruthy();
    const older = new Date(Date.parse(current) - 10000).toUTCString();
    const future = new Date(Date.now() + 86400000).toUTCString();
    for (const headers of [
        { Range: "bytes=2-", "If-Range": older },
        { Range: "bytes=2-", "If-Range": future },
        { Range: "bytes=2-", "If-Range": "invalid" },
        { Range: "bytes=0-1,5-7" },
        { Range: "bytes=bad" },
        { Range: "bytes=4-2" },
        { Range: "bytes=+1-4" },
        { "If-Modified-Since": future },
    ]) {
        const res = await get(headers);
        expect(res.status(), JSON.stringify(headers)).toBe(200);
        expect(res.headers()["content-range"]).toBeUndefined();
        expect(await res.text()).toBe("0123456789");
    }
    expect((await get({ "If-Modified-Since": current })).status()).toBe(304);
    expect((await get({ "If-Unmodified-Since": older })).status()).toBe(412);
    for (const [range, expected, body] of [
        ["2-", "2-9", "23456789"], ["-100", "0-9", "0123456789"], ["-3", "7-9", "789"],
        ["4-92", "4-9", "456789"], ["0002-03", "2-3", "23"],
    ]) {
        const headers = { Range: "bytes=" + range, "If-Range": current };
        const res = await get(headers);
        expect(res.status()).toBe(206);
        expect(res.headers()["content-range"]).toBe("bytes " + expected + "/10");
        expect(await res.text()).toBe(body);
        const head = await request.head(path, { headers });
        expect(head.headers()["content-length"]).toBe(String(body.length));
        expect(await head.body()).toHaveLength(0);
    }
    for (const range of ["bytes=12-", "bytes=-0"]) {
        const res = await get({ Range: range });
        expect(res.status()).toBe(416);
        expect(res.headers()["content-range"]).toBe("bytes */10");
        expect(await res.body()).toHaveLength(0);
    }
    const empty = await upload(request, { buffer: Buffer.alloc(0) });
    const emptyPath = "/d/" + empty.slug;
    expect((await request.get(emptyPath)).status()).toBe(200);
    for (const range of ["bytes=0-", "bytes=-1", "bytes=0-0"]) {
        const res = await request.get(emptyPath, { headers: { Range: range } });
        expect(res.status()).toBe(416);
        expect(res.headers()["content-range"]).toBe("bytes */0");
        expect(await res.body()).toHaveLength(0);
    }
});

test("web binding ignores field name casing and invalid Int32 page numbers fall back to page one", async ({
    request,
}) => {
    const file = await upload(request, {}, "before");
    const csrf = await loginHttp(request);
    const id = await dropId(request, file.slug);
    const update = (handler, form) => request.post(`/drops/${file.slug}?Handler=${handler}`, {
        form: { __RequestVerificationToken: csrf, dropid: id, ...form }, headers: partial,
    });
    expect((await update("Metadata", { descriptionInput: "after" })).headers()["x-drop-outcome"]).toBe("changed");
    expect((await update("Favorite", { isFavorite: "true" })).headers()["x-drop-outcome"]).toBe("changed");
    for (let i = 0; i < 20; i++) await upload(request);
    const list = async (query) => (await (await request.get("/?Handler=DropList&" + query)).text());
    const filtered = await list("Search=after");
    expect(filtered.match(/class="td-drop-row/g)).toHaveLength(1);
    expect(filtered).toContain(file.slug);
    expect((await list("PageNumber=2")).match(/class="td-drop-row/g)).toHaveLength(1);
    expect((await list("PageNumber=2147483648")).match(/class="td-drop-row/g)).toHaveLength(20);
});

test("API description limit counts UTF-16 units independently of the total body limit", async ({
    directory, playwright,
}) => {
    const server = await startServer(directory, { MAX_UPLOAD_BYTES: "16000000" });
    const api = await playwright.request.newContext({ baseURL: server.url });
    try {
        const text = "한".repeat(1400000);
        const entry = await upload(api, {}, text);
        const db = new DatabaseSync(join(directory, "database.db"));
        try {
            expect(db.prepare("SELECT length(Description) AS n FROM Drops WHERE Slug=?").get(entry.slug).n)
                .toBe(text.length);
        } finally {
            db.close();
        }
        const over = await api.post("/api/upload", {
            headers: apiHeaders,
            multipart: { file: { name: "a", mimeType: "text/plain", buffer: Buffer.from("ok") },
                description: "😀".repeat(2 * 1024 * 1024) + "x" },
        });
        expect(over.status()).toBe(400);
    } finally {
        await api.dispose();
        await server.stop();
    }
});

test("default database and quoted paths keep the same drops with a separate share", async ({
    directory, playwright,
}) => {
    const files = join(directory, "blobs");
    const db = join(directory, "share", "database.db");
    const settings = { TELEDROP_DATABASE: undefined, ConnectionStrings__DefaultConnection: undefined };
    let file;
    for (const config of [
        { TELEDROP_DATABASE: db },
        {},
        { ConnectionStrings__DefaultConnection: 'Data Source="' + db + '";Mode=ReadWrite;Cache=Shared' },
    ]) {
        const server = await startServer(files, { ...settings, ...config }, { cwd: directory });
        const c = await playwright.request.newContext({ baseURL: server.url });
        try {
            file ??= await upload(c);
            await loginHttp(c);
            expect(await (await c.get("/d/" + file.slug)).text()).toBe("0123456789");
            expect(existsSync(join(files, "database.db"))).toBe(false);
        } finally {
            await c.dispose();
            await server.stop();
        }
    }
});

test("connection modes cannot upgrade read-only access or create a missing ReadWrite database", async ({
    directory,
}) => {
    const file = join(directory, "mode-test.db");
    const checkStartup = mode => {
        const result = spawnSync(binary, [], {
            encoding: "utf8",
            timeout: 5000,
            env: {
                ...process.env,
                WEB_USERNAME: credentials.Username,
                WEB_PASSWORD: ownerHash,
                SHARE_DIRECTORY: directory,
                TELEDROP_LISTEN: "127.0.0.1:0",
                TELEDROP_DATABASE: undefined,
                ConnectionStrings__DefaultConnection: `Data Source="${file}";Mode=${mode}`,
            },
        });
        expect(result.error).toBeUndefined();
        expect(result.status).not.toBe(0);
        expect(result.stderr).not.toContain("Listening on");
        return result.stderr;
    };
    expect(checkStartup("ReadWrite")).toMatch(/unable to open database/i);
    expect(existsSync(file)).toBe(false);
    expect(checkStartup("ReadOnly")).toContain("Mode=ReadOnly");
    expect(existsSync(file)).toBe(false);

    const server = await startServer(directory, {
        TELEDROP_DATABASE: undefined,
        ConnectionStrings__DefaultConnection: `Data Source="${file}";Mode=ReadWriteCreate`,
    });
    await server.stop();
    const before = readFileSync(file);
    expect(checkStartup("ReadOnly")).toContain("Mode=ReadOnly");
    expect(readFileSync(file)).toEqual(before);
});

test("a database failure shows a trace ID logged with the forwarded client address", async ({
    directory, playwright,
}) => {
    const logs = [];
    const server = await startServer(directory, { TELEDROP_FORWARDED_HEADERS: "true" },
        { onLog: line => logs.push(line) });
    const c = await playwright.request.newContext({ baseURL: server.url });
    try {
        await loginHttp(c);
        const db = new DatabaseSync(join(directory, "database.db"));
        db.exec("DROP TABLE Drops");
        db.close();
        const r = await c.get("/", { headers: { "X-Forwarded-For": "192.0.2.1, 192.0.2.8" } });
        expect(r.status()).toBe(500);
        const html = await r.text();
        const id = html.match(/<code[^>]*>([^<]+)<\/code>/)?.[1];
        expect(id).toMatch(/^00-[a-f0-9]{32}-[a-f0-9]{16}-00$/);
        expect(r.headers()["content-security-policy"]).not.toContain(id);
        expect(html).not.toContain("no such table");
        await expect.poll(() => logs.find(line => line.includes(id))).toContain("192.0.2.8");
    } finally {
        await c.dispose();
        await server.stop();
    }
});

test("browser rejects whitespace-only drop passwords and keeps the access level", async ({ page, request }) => {
    const file = await upload(request);
    await login(page);
    await page.goto("/drops/" + file.slug);
    await page.locator("#access-toggle").click();
    await page.locator("#access-password").click();
    for (const selector of ["#NewDropPassword", "#password-confirm"]) await page.locator(selector).fill("   ");
    await page.locator("#password-form button[type=submit]").click();
    await expect(page.locator("#password-error")).toBeVisible();
    await expect(page.locator("#drop-access")).toHaveAttribute("data-access-level", "private");
    await expect(page.locator("#NewDropPassword")).toHaveValue("");
});

test("mobile error page fits and the sort button and menu show direction icons", async ({ page, request }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/Error");
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
    await upload(request);
    await login(page);
    for (const id of ["toggle", "desc", "asc"]) await expect(page.locator("#drop-sort-" + id + " svg")).toHaveCount(2);
    const arrow = () => page.locator("#drop-sort-toggle svg path").first().getAttribute("d");
    const desc = await arrow();
    await page.locator("#drop-sort-toggle").click();
    await page.locator("#drop-sort-asc").click();
    await expect(page.locator("#drop-sort-asc")).toHaveAttribute("aria-checked", "true");
    expect(await arrow()).not.toEqual(desc);
});

test("no-script rendering handles timestamps, grouped sizes, sorting and padded MIME types", async ({
    directory, browser, playwright,
}) => {
    const server = await startServer(directory, { TZ: "Asia/Seoul" });
    const api = await playwright.request.newContext({ baseURL: server.url });
    const page = await browser.newPage({ baseURL: server.url, javaScriptEnabled: false, locale: "ko-KR" });
    try {
        const file = await upload(api, { name: "a.png", mimeType: "image/png", buffer: Buffer.alloc(1023) });
        const db = new DatabaseSync(join(directory, "database.db"));
        db.prepare("UPDATE Drops SET CreatedAt=?, ContentType=? WHERE Slug=?")
            .run("2026-10-28 11:12:45.1234567", " image/png ", file.slug);
        db.close();
        await login(page);
        const time = page.locator(".td-row-meta time");
        await expect(time).toHaveText("2026-10-28 20:12");
        await expect(time).toHaveAttribute("title", "2026-10-28 20:12:45");
        await expect(page.locator(".td-row-meta")).toContainText("1,023 B");
        await upload(api, { name: "b.txt" });
        await page.locator("#drop-sort-name").click();
        await expect(page.locator(".td-drop-row").first()).toContainText("b.txt");
        await page.locator("#drop-sort-asc").click();
        const state = JSON.parse(await page.locator("#drop-list").getAttribute("data-list-state"));
        expect(state).toMatchObject({ sort: "name", direction: "asc" });
        await expect(page.locator(".td-drop-row").first()).toContainText("a.png");
        await page.goto("/drops/" + file.slug);
        await expect(page.locator(".td-file-card-meta time")).toHaveText("2026-10-28 11:12:45Z");
        await expect(page.locator(".td-preview img")).toHaveCount(1);
        const inline = await page.request.get("/d/" + file.slug + "?inline=true");
        expect(inline.headers()["content-disposition"]).toContain("inline;");
    } finally {
        await page.close();
        await api.dispose();
        await server.stop();
    }
});

test("legacy HTTP listeners work with ASPNETCORE_URLS and both CLI forms", async ({ directory, playwright }) => {
    const url = "http://127.0.0.1:0";
    for (const args of [[], ["--urls", url], ["--urls=" + url]]) {
        const server = await startServer(directory, {
            TELEDROP_LISTEN: undefined,
            ASPNETCORE_URLS: args.length === 0 ? url : "invalid",
        }, { args });
        const c = await playwright.request.newContext({ baseURL: server.url });
        try {
            expect((await c.get("/login")).status()).toBe(200);
        } finally {
            await c.dispose();
            await server.stop();
        }
    }
});

test("large API descriptions remain editable in both web form encodings", async ({ directory, playwright }) => {
    const server = await startServer(directory, { MAX_UPLOAD_BYTES: "16000000" });
    const client = await playwright.request.newContext({ baseURL: server.url });
    const db = new DatabaseSync(join(directory, "database.db"));
    try {
        const text = "한".repeat(1400000);
        const file = await upload(client, {}, text);
        const csrf = await loginHttp(client);
        const row = db.prepare("SELECT Id FROM Drops WHERE Slug=?").get(file.slug);
        const save = (encoding, description) => client.post("/drops/" + file.slug + "?handler=Metadata", {
            [encoding]: { __RequestVerificationToken: csrf, DropId: row.Id, DescriptionInput: description },
            maxRedirects: 0,
        });
        for (const encoding of ["form", "multipart"]) {
            expect((await save(encoding, text + encoding)).status()).toBe(302);
            const saved = db.prepare("SELECT length(Description) AS n, substr(Description,?) AS suffix FROM Drops")
                .get(text.length + 1);
            expect(saved).toEqual({ n: text.length + encoding.length, suffix: encoding });
        }
        const limit = "😀".repeat(2 * 1024 * 1024);
        expect((await save("multipart", limit)).status()).toBe(302);
        expect((await save("multipart", limit + "x")).status()).toBe(400);
        expect(db.prepare("SELECT length(Description) AS n FROM Drops").get().n).toBe(limit.length / 2);
    } finally {
        db.close();
        await client.dispose();
        await server.stop();
    }
});

test("an invalid upload limit stops startup instead of silently removing the cap", async ({ directory }) => {
    const db = join(directory, "invalid-limit.db");
    for (const value of ["", "0", "-4", "1 GB", "9223372036854775808"]) {
        const result = spawnSync(binary, [], {
            encoding: "utf8", timeout: 5000,
            env: {
                ...process.env, WEB_USERNAME: credentials.Username, WEB_PASSWORD: ownerHash,
                SHARE_DIRECTORY: directory, TELEDROP_DATABASE: db,
                TELEDROP_LISTEN: "127.0.0.1:0", MAX_UPLOAD_BYTES: value,
            },
        });
        expect(result.error).toBeUndefined();
        expect(result.status).not.toBe(0);
        expect(result.stderr).toContain("MAX_UPLOAD_BYTES");
    }
    expect(existsSync(db)).toBe(false);
});
