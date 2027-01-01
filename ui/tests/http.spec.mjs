import {
    test,
    expect,
    apiHeaders,
    credentials,
    dropId,
    loginHttp,
    ownerHash,
    startServer,
    token,
    upload,
} from "./server.mjs";
import { DatabaseSync } from "node:sqlite";
import { readdir, readFile, unlink } from "node:fs/promises";
import { join } from "node:path";
import { createHash } from "node:crypto";
import { request as httpRequest } from "node:http";

// Node.js Argon2id fixture for the test password, independent of the server's hash command.
const fourLaneHash = "$argon2id$v=19$m=65536,t=3,p=4$dGVsZWRyb3AtZml4dHVyZQ$y8skk5o36Qx9brxsai6nRt4fx1r3cmSbvMz8UjZNnGw";
for (const [lanes, hash] of [[1, ownerHash], [4, fourLaneHash]]) {
    test(`Argon2id p=${lanes} works for owner sign-in and password-protected drops`, async ({
        directory, playwright,
    }) => {
        const server = await startServer(directory, { WEB_PASSWORD: hash });
        const owner = await playwright.request.newContext({ baseURL: server.url });
        const guest = await playwright.request.newContext({ baseURL: server.url });
        try {
            const rejected = await owner.post("/login", {
                form: { ...credentials, Password: "incorrect", __RequestVerificationToken: await token(owner) },
                maxRedirects: 0,
            });
            expect(rejected.status()).toBe(200);
            expect((await owner.get("/", { maxRedirects: 0 })).status()).toBe(302);
            await loginHttp(owner);
            const file = await upload(owner);
            const db = new DatabaseSync(join(directory, "database.db"));
            try {
                db.prepare("UPDATE Drops SET IsPrivate=0, DropPasswordHash=? WHERE Slug=?").run(hash, file.slug);
            } finally {
                db.close();
            }
            const path = "/d/" + file.slug;
            expect((await owner.get(path)).status()).toBe(200);
            const csrf = await token(guest, file.url);
            const unlock = password => guest.post(file.url + "?handler=Unlock", {
                form: { DropPassword: password, __RequestVerificationToken: csrf },
                maxRedirects: 0,
            });
            expect((await unlock("incorrect")).status()).toBe(401);
            expect((await guest.get(path)).status()).toBe(401);
            expect((await unlock(credentials.Password)).status()).toBe(302);
            expect(await (await guest.get(path)).text()).toBe("0123456789");
        } finally {
            await guest.dispose();
            await owner.dispose();
            await server.stop();
        }
    });
}

test("API key and session have separate scopes, with CSRF on web mutations", async ({ request }) => {
    expect((await request.post("/api/upload")).status()).toBe(401);
    expect((await request.get("/", { headers: apiHeaders, maxRedirects: 0 })).status()).toBe(302);
    expect((await request.post("/login", { form: credentials })).status()).toBe(400);
    const file = await upload(request);
    const csrf = await loginHttp(request);
    expect((await request.post("/api/upload")).status()).toBe(401);
    expect((await request.post("/drops/" + file.slug + "?handler=Delete", { form: {} })).status()).toBe(400);
    expect(
        (await request.post("/?handler=Delete", { form: { __RequestVerificationToken: csrf } })).status(),
    ).toBe(404);
    const response = await request.post("/?handler=Logout", {
        form: { __RequestVerificationToken: csrf },
        maxRedirects: 0,
    });
    expect(response.status()).toBe(302);
    expect((await request.get(file.url, { maxRedirects: 0 })).status()).toBe(302);
    expect((await request.get("/d/" + file.slug, { maxRedirects: 0 })).status()).toBe(302);
});

test("streamed file, SHA-256, range, disposition, and missing blob", async ({ request, server }) => {
    const data = Buffer.from("0123456789");
    const created = await upload(request, { name: "시험.txt", buffer: data });
    expect(created).toEqual({
        fileName: "시험.txt",
        sizeBytes: 10,
        slug: expect.any(String),
        url: "/" + created.slug,
    });
    const db = new DatabaseSync(join(server.directory, "database.db"));
    const row = db.prepare("SELECT * FROM Drops WHERE Slug=?").get(created.slug);
    expect(row.IsPrivate).toBe(1);
    expect(row.FileHash).toBe(createHash("sha256").update(data).digest("hex"));
    expect(await readFile(join(server.directory, row.Location))).toEqual(data);
    const csrf = await loginHttp(request);
    const path = "/d/" + created.slug;
    const res = await request.get(path + "?inline=true", { headers: { Range: "bytes=2-6" } });
    expect(res.status()).toBe(206);
    expect(await res.text()).toBe("23456");
    expect(res.headers()["content-range"]).toBe("bytes 2-6/10");
    expect(res.headers()["content-disposition"]).toContain("inline;");
    expect(res.headers()["content-disposition"]).toContain(
        "filename*=UTF-8''" + encodeURIComponent("시험.txt"),
    );
    expect((await request.head(path)).headers()["content-length"]).toBe("10");
    expect((await request.get(path, { headers: { Range: "bytes=22-" } })).status()).toBe(416);
    expect((await request.get(path)).headers()["content-disposition"]).toContain("attachment;");
    const active = await upload(request, { mimeType: "image/svg+xml", name: "drawing.svg" });
    expect(
        (await request.get("/d/" + active.slug + "?inline=true")).headers()["content-disposition"],
    ).toContain("attachment;");
    const renamed = await request.post("/drops/" + created.slug + "?handler=Slug", {
        form: { DropId: row.Id, SlugInput: "fixed-url", __RequestVerificationToken: csrf },
        maxRedirects: 0,
    });
    expect(renamed.headers().location).toBe("/drops/fixed-url");
    await request.post("/drops/fixed-url?handler=Delete", {
        form: { DropId: row.Id, __RequestVerificationToken: csrf },
    });
    expect(await readdir(server.directory)).not.toContain(row.Location);
    const other = db.prepare("SELECT Location FROM Drops WHERE Slug=?").get(active.slug);
    await unlink(join(server.directory, other.Location));
    const missing = "/d/" + active.slug;
    expect((await request.get(missing)).status()).toBe(404);
    expect((await request.head(missing)).status()).toBe(404);
    const retry = await request.get(missing + "?inline=true", { headers: { Range: "bytes=2-" } });
    expect(retry.status()).toBe(404);
    expect(retry.headers()["content-range"]).toBeUndefined();
    db.close();
});

function chunked(url, body) {
    return new Promise((resolve, reject) => {
        const req = httpRequest(
            url,
            {
                method: "POST",
                headers: {
                    ...apiHeaders,
                    "content-type": "multipart/form-data; boundary=test",
                    "transfer-encoding": "chunked",
                },
            },
            (res) => {
                res.resume();
                res.on("end", () => resolve(res.statusCode));
            },
        );
        req.on("error", reject);
        req.write(body.subarray(0, 100));
        req.end(body.subarray(100));
    });
}

test("malformed and unauthorized uploads leave neither rows nor files", async ({
    request,
    server,
}) => {
    const baseline = await readdir(server.directory);
    const fields = {
        file: { name: "a.txt", mimeType: "text/plain", buffer: Buffer.from("data") },
        unknown: "x",
    };
    expect((await request.post("/api/upload", { headers: apiHeaders, multipart: fields })).status()).toBe(
        400,
    );
    const first = await token(request);
    await loginHttp(request);
    expect(
        (
            await request.post("/upload", {
                multipart: { File: fields.file, __RequestVerificationToken: first },
            })
        ).status(),
    ).toBe(400);
    expect(
        (
            await request.post("/upload", {
                multipart: { __RequestVerificationToken: first, File: fields.file },
            })
        ).status(),
    ).toBe(400);
    const prefix = Buffer.from(
        '--test\r\nContent-Disposition: form-data; name="file"; filename="a.txt"\r\n\r\n',
    );
    expect(await chunked(server.url + "/api/upload", Buffer.concat([prefix, Buffer.from("partial")]))).toBe(
        400,
    );
    expect(await readdir(server.directory)).toEqual(baseline);
    const db = new DatabaseSync(join(server.directory, "database.db"));
    expect(db.prepare("SELECT count(*) AS n FROM Drops").get().n).toBe(0);
    db.close();
});

test("locale negotiation, safe return location and immutable assets", async ({ request }) => {
    const login = await request.get("/login", {
        headers: { "Accept-Language": "fr, zh;q=0.9, ko-KR;q=0.8, en;q=0.5" },
    });
    expect(login.headers()["content-language"]).toBe("ko");
    const markup = await login.text();
    const nonce = /'nonce-([^']+)'/.exec(login.headers()["content-security-policy"])[1];
    expect(markup).toContain('nonce="' + nonce + '"');
    const sheet = /href="(\/fonts\/pretendard\.[a-f0-9]{20}\.css)"/.exec(markup.replaceAll("&#x2f;", "/"))[1];
    const css = await request.get(sheet);
    expect(css.status()).toBe(200);
    expect(css.headers()["cache-control"]).toContain("immutable");
    expect((await request.get(sheet, { headers: { "if-none-match": css.headers().etag } })).status()).toBe(304);
    const source = await css.text();
    const fonts = [...source.matchAll(/url\("(\/fonts\/[^"]+\.[a-f0-9]{20}\.woff2)"\)/g)];
    expect(fonts.length).toBeGreaterThan(0);
    expect(fonts).toHaveLength(source.match(/@font-face/g).length);
    for (const [, font] of fonts) {
        const { headers, status } = await request
            .get(font)
            .then((r) => ({ headers: r.headers(), status: r.status() }));
        expect(status).toBe(200);
        expect(headers["cache-control"]).toContain("immutable");
        expect((await request.get(font, { headers: { "if-none-match": headers.etag } })).status()).toBe(304);
    }
    const csrf = await token(request);
    const response = await request.post("/login", {
        form: { ...credentials, __RequestVerificationToken: csrf, ReturnUrl: "//invalid.example" },
        maxRedirects: 0,
    });
    expect(response.headers().location).toBe("/");
});

test("multipart filenames, repeated metadata and field validation", async ({ request, server }) => {
    const boundary = "data";
    const part = (disposition, body) =>
        "--data\r\nContent-Disposition: " + disposition + "\r\n\r\n" + body + "\r\n";
    const data =
        part('form-data; name="Description"', "first") +
        part(
            `form-data; name="FiLe"; filename="fallback.txt"; filename*=UTF-8''C%3A%5Cdir%5C%ED%8C%8C%EC%9D%BC.txt`,
            "data",
        ) +
        part('form-data; name="description"', " last ") +
        "--data--\r\n";
    const headers = { ...apiHeaders, "content-type": "multipart/form-data; boundary=" + boundary };
    const response = await request.post("/api/upload", { headers, data });
    expect(response.status()).toBe(200);
    const created = await response.json();
    expect(created.fileName).toBe("파일.txt");
    const db = new DatabaseSync(join(server.directory, "database.db"));
    expect(db.prepare("SELECT Description FROM Drops WHERE Slug=?").get(created.slug).Description).toBe(
        " last ",
    );
    db.close();
    const bad = part('attachment; name="file"; filename="invalid.txt"', "bad") + "--data--\r\n";
    expect((await request.post("/api/upload", { headers, data: bad })).status()).toBe(400);
});

test("parallel updates preserve independent fields and a conflicting URL leaves both drops intact", async ({
    request,
    server,
}) => {
    const first = await upload(request);
    const second = await upload(request);
    const csrf = await loginHttp(request);
    const id = await dropId(request, first.slug);
    const modify = (handler, fields) =>
        request.post("/drops/" + first.slug + "?handler=" + handler, {
            form: { __RequestVerificationToken: csrf, DropId: id, ...fields },
            headers: { "HX-Request": "true" },
        });
    const changes = await Promise.all([
        modify("Favorite", { IsFavorite: "true" }),
        modify("Metadata", { DescriptionInput: " <문서> & notes " }),
        modify("Access", { Access: "public" }),
    ]);
    expect(changes.map((r) => r.headers()["x-drop-outcome"])).toEqual(["changed", "changed", "changed"]);
    const collision = await modify("Slug", { SlugInput: second.slug });
    expect(collision.headers()["x-drop-outcome"]).toBe("invalid");
    const db = new DatabaseSync(join(server.directory, "database.db"));
    expect(
        db.prepare("SELECT IsFavorite,Description,IsPrivate FROM Drops WHERE Slug=?").get(first.slug),
    ).toEqual({ IsFavorite: 1, Description: "<문서> & notes", IsPrivate: 0 });
    expect(db.prepare("SELECT count(*) AS total FROM Drops").get().total).toBe(2);
    db.close();
    const html = await (await request.get(first.url)).text();
    expect(html).toContain("&lt;문서&gt; &amp; notes");
    expect(html).not.toContain("<문서>");
});

test("changing access revokes an old unlock cookie and a bad password cannot renew it", async ({
    request,
    playwright,
    baseURL,
}) => {
    const file = await upload(request);
    const csrf = await loginHttp(request);
    const id = await dropId(request, file.slug);
    const access = (mode, password) =>
        request.post("/drops/" + file.slug + "?handler=Access", {
            form: { __RequestVerificationToken: csrf, DropId: id, Access: mode, NewDropPassword: password, ConfirmDropPassword: password },
        });
    await access("password", "first");
    const visitor = await playwright.request.newContext({ baseURL });
    try {
        const guestCsrf = await token(visitor, file.url);
        const unlock = (password) =>
            visitor.post(file.url + "?handler=Unlock", {
                form: { __RequestVerificationToken: guestCsrf, DropPassword: password },
                maxRedirects: 0,
            });
        expect((await unlock("first")).status()).toBe(302);
        expect((await unlock("wrong")).status()).toBe(401);
        expect((await visitor.get("/d/" + file.slug)).status()).toBe(200);
        await access("private", "");
        expect((await visitor.get("/d/" + file.slug, { maxRedirects: 0 })).status()).toBe(302);
        await access("password", "second");
        expect((await visitor.get("/d/" + file.slug)).status()).toBe(401);
        expect((await unlock("second")).status()).toBe(302);
    } finally {
        await visitor.dispose();
    }
});

test("a failed delete commit preserves both the row and the file", async ({ request, server }) => {
    const file = await upload(request);
    const csrf = await loginHttp(request);
    const db = new DatabaseSync(join(server.directory, "database.db"));
    try {
        // In rollback journal mode a reader allows DELETE RETURNING but blocks COMMIT.
        db.exec("PRAGMA journal_mode=DELETE; BEGIN");
        const lookup = db.prepare("SELECT Id,Location FROM Drops WHERE Slug=?");
        const row = lookup.get(file.slug);
        const response = await request.post("/drops/" + file.slug + "?handler=Delete", {
            form: { __RequestVerificationToken: csrf, DropId: row.Id },
            maxRedirects: 0,
        });
        db.exec("ROLLBACK");
        expect(response.status()).toBe(500);
        expect(lookup.get(file.slug)).toEqual(row);
        expect(await (await request.get("/d/" + file.slug)).text()).toBe("0123456789");
    } finally {
        db.close();
    }
});

test("resuming after a URL is reused requires the current strong content tag", async ({ request }) => {
    const a = await upload(request);
    const b = await upload(request, { buffer: Buffer.from("ABCDEFGHIJ") });
    const csrf = await loginHttp(request);
    const path = "/d/" + a.slug;
    const get = headers => request.get(path, { headers });
    const tag = text => `"${createHash("sha256").update(text).digest("hex")}"`;
    const first = await get({ Range: "bytes=0-4" });
    expect(await first.text()).toBe("01234");
    const old = first.headers().etag;
    expect(old).toBe(tag("0123456789"));
    for (const [file, slug] of [[a, "moved"], [b, a.slug]]) {
        const renamed = await request.post("/drops/" + file.slug + "?handler=Slug", {
            form: { __RequestVerificationToken: csrf, DropId: await dropId(request, file.slug), SlugInput: slug },
            maxRedirects: 0,
        });
        expect(renamed.status()).toBe(302);
    }
    const current = (await request.head(path)).headers().etag;
    expect(current).toBe(tag("ABCDEFGHIJ"));
    const resume = value => get({ Range: "bytes=5-", "If-Range": value });
    for (const validator of [old, "W/" + current]) {
        const full = await resume(validator);
        expect(full.status()).toBe(200);
        expect(full.headers()["content-range"]).toBeUndefined();
        expect(await full.text()).toBe("ABCDEFGHIJ");
    }
    const rest = await resume(current);
    expect(rest.status()).toBe(206);
    expect(await rest.text()).toBe("FGHIJ");
    expect((await get({ "If-Match": old })).status()).toBe(412);
    expect((await get({ "If-Match": "W/" + current })).status()).toBe(412);
    expect((await get({ "If-Match": old + ", " + current })).status()).toBe(200);
    const cached = await get({ "If-None-Match": "W/" + current });
    expect(cached.status()).toBe(304);
    expect(cached.headers().etag).toBe(current);
});

test("a reused slug rejects stale forms", async ({ request, server }) => {
    const a = await upload(request);
    const b = await upload(request);
    const csrf = await loginHttp(request);
    const db = new DatabaseSync(join(server.directory, "database.db"));
    try {
        const lookup = db.prepare("SELECT * FROM Drops WHERE Slug=?");
        const original = lookup.get(a.slug);
        const post = (handler, fields) => request.post("/drops/" + a.slug + "?handler=" + handler, {
            form: { __RequestVerificationToken: csrf, ...fields },
            maxRedirects: 0,
        });
        const move = db.prepare("UPDATE Drops SET Slug=? WHERE Slug=?");
        move.run("moved", a.slug);
        move.run(a.slug, b.slug);
        const replacement = lookup.get(a.slug);
        for (const [handler, fields] of [
            ["Access", { Access: "public" }],
            ["Favorite", { IsFavorite: "true" }],
            ["Metadata", { DescriptionInput: "stale" }],
            ["Slug", { SlugInput: "oops" }],
            ["Delete", {}],
        ]) {
            const response = await post(handler, { DropId: original.Id, ...fields });
            expect(response.status(), handler).toBe(409);
        }
        expect((await post("Delete", {})).status()).toBe(400);
        expect(lookup.get(a.slug)).toEqual(replacement);
        expect(lookup.get("moved").Id).toBe(original.Id);
    } finally {
        db.close();
    }
});

test("repeated forwarding and language headers retain their wire order", async ({ directory }) => {
    const server = await startServer(directory, {
        TELEDROP_FORWARDED_HEADERS: "true",
    });
    try {
        const headers = await new Promise((resolve, reject) => {
            httpRequest(server.url + "/login", {
                headers: {
                    "X-Forwarded-Proto": ["http", "http, https"],
                    "Accept-Language": ["en;q=0.1", "fr, ko-KR;q=0.9"],
                },
            }, res => {
                res.resume();
                resolve(res.headers);
            }).on("error", reject).end();
        });
        expect(headers["set-cookie"][0]).toContain("; Secure");
        expect(headers["content-language"]).toBe("ko");
    } finally {
        await server.stop();
    }
});

test("forwarded headers are ignored when the proxy setting is disabled", async ({
    directory, playwright,
}) => {
    const server = await startServer(directory, {
        TELEDROP_FORWARDED_HEADERS: "false",
    });
    const client = await playwright.request.newContext({ baseURL: server.url });
    try {
        const response = await client.get("/login", { headers: { "X-Forwarded-Proto": "https" } });
        expect(response.status()).toBe(200);
        expect(response.headers()["set-cookie"]).not.toContain("; Secure");
        expect(response.headers()["strict-transport-security"]).toBeUndefined();
    } finally {
        await client.dispose();
        await server.stop();
    }
});

test("language selection persists in a teledrop cookie", async ({ request }) => {
    const response = await request.post("/settings/language", {
        form: { language: "ko", __RequestVerificationToken: await token(request) },
        maxRedirects: 0,
    });
    expect(response.headers()["set-cookie"]).toContain("teledrop.language=ko;");
    const page = await request.get("/login", { headers: { "Accept-Language": "en" } });
    expect(page.headers()["content-language"]).toBe("ko");
});

test("missing, blank or different password confirmation leaves the prior access unchanged", async ({
    request, server,
}) => {
    const file = await upload(request);
    const csrf = await loginHttp(request);
    const id = await dropId(request, file.slug);
    const save = confirmation => request.post("/drops/" + file.slug + "?handler=Access", {
        form: {
            DropId: id,
            __RequestVerificationToken: csrf,
            Access: "password",
            NewDropPassword: " secret-value ",
            ...confirmation,
        },
        headers: { "HX-Request": "true" },
    });
    const db = new DatabaseSync(join(server.directory, "database.db"), { readOnly: true });
    try {
        const state = () => db.prepare("SELECT IsPrivate, DropPasswordHash FROM Drops WHERE Id=?").get(id);
        const initial = state();
        expect((await save({})).headers()["x-drop-outcome"]).toBe("invalid");
        expect(state()).toEqual(initial);
        expect((await save({ ConfirmDropPassword: " secret-value " })).headers()["x-drop-outcome"]).toBe("changed");
        const protectedState = state();
        expect(protectedState.IsPrivate).toBe(0);
        expect(protectedState.DropPasswordHash).toMatch(/^\$argon2id\$v=19\$m=65536,t=3,p=4\$/);
        for (const confirmation of [{}, { ConfirmDropPassword: " " }, { ConfirmDropPassword: "secret-value" }]) {
            const response = await save(confirmation);
            expect(response.headers()["x-drop-outcome"]).toBe("invalid");
            const html = await response.text();
            expect(html).not.toContain("secret-value");
            expect(html).not.toContain(protectedState.DropPasswordHash);
            expect(state()).toEqual(protectedState);
        }
    } finally {
        db.close();
    }
});

test("the owner uses a session cookie renewed on authenticated web and Range requests only", async ({ request }) => {
    const file = await upload(request);
    const ownerCookies = res => res.headersArray()
        .filter(({ name, value }) => name.toLowerCase() === "set-cookie" && value.startsWith("teledrop.owner="))
        .map(({ value }) => value);
    const session = res => {
        const cookies = ownerCookies(res);
        expect(cookies).toHaveLength(1);
        expect(cookies[0]).toContain("HttpOnly");
        expect(cookies[0]).not.toMatch(/Max-Age|Expires/i);
        return cookies[0].split(";")[0];
    };
    const login = await request.post("/login", {
        form: { ...credentials, __RequestVerificationToken: await token(request) },
        maxRedirects: 0,
    });
    const initial = session(login);
    const home = await request.get("/");
    session(home);
    expect(ownerCookies(await request.get("/css/app.css"))).toHaveLength(0);
    expect(ownerCookies(await request.post("/api/upload", { headers: apiHeaders }))).toHaveLength(0);

    const resource = "/d/" + file.slug;
    // Signed timestamps have second precision. Wait for the clock to tick without polling the server.
    await new Promise(resolve => setTimeout(resolve, 1010));
    const range = await request.get(resource, { headers: { Range: "bytes=2-5" } });
    expect(range.status()).toBe(206);
    expect(await range.text()).toBe("2345");
    expect(session(range)).not.toBe(initial);
    session(await request.head(resource));

    const logout = await request.post("/?handler=Logout", {
        form: { __RequestVerificationToken: await token(request, "/") },
        maxRedirects: 0,
    });
    expect(ownerCookies(logout)).toEqual([expect.stringContaining("Max-Age=0")]);
    const denied = await request.get(resource, { headers: { Range: "bytes=6-" }, maxRedirects: 0 });
    expect(denied.status()).toBe(302);
    expect(denied.headers().location).toContain("/login?ReturnUrl=");
});

test("unconfigured web and API uploads stream beyond the framework limit", async ({ request, server }) => {
    const file = { name: "large.bin", mimeType: "application/octet-stream", buffer: Buffer.alloc(3 * 1024 * 1024, 31) };
    const csrf = await loginHttp(request);
    const response = await request.post("/upload", {
        multipart: { __RequestVerificationToken: csrf, File: file },
        maxRedirects: 0,
    });
    expect(response.status()).toBe(302);
    const created = await upload(request, file);
    expect(created.sizeBytes).toBe(file.buffer.length);
    const db = new DatabaseSync(join(server.directory, "database.db"), { readOnly: true });
    try {
        const rows = db.prepare("SELECT FileSizeBytes,FileHash,IsPrivate FROM Drops").all();
        const expected = {
            FileSizeBytes: file.buffer.length,
            FileHash: createHash("sha256").update(file.buffer).digest("hex"),
            IsPrivate: 1,
        };
        expect(rows).toEqual([expected, expected]);
    } finally {
        db.close();
    }
});

test("no implicit 1 GiB upload ceiling at request admission", async ({ server }) => {
    // Exercise a large Content-Length without sending a gigabyte in every test run.
    const result = await new Promise((resolve, reject) => {
        const req = httpRequest(server.url + "/api/upload", {
            method: "POST",
            headers: {
                ...apiHeaders,
                "Content-Type": "multipart/form-data; boundary=test",
                "Content-Length": String(1024 ** 3 + 1),
                Expect: "100-continue",
            },
        }, res => { res.resume(); resolve(res.statusCode); });
        req.on("error", reject);
        req.on("continue", () => { resolve(100); req.destroy(); });
        req.flushHeaders();
    });
    expect(result).toBe(100);
});

test("explicit limits apply to each upload path and to chunked multipart overhead", async ({
    directory, playwright,
}) => {
    const server = await startServer(directory, { MAX_UPLOAD_BYTES: "4096" });
    const client = await playwright.request.newContext({ baseURL: server.url });
    try {
        const csrf = await loginHttp(client);
        const prefix = Buffer.from('--test\r\nContent-Disposition: form-data; name="file"; filename="a.txt"\r\n\r\n');
        const end = Buffer.from("\r\n--test--\r\n");
        const tooLarge = { name: "big.txt", mimeType: "text/plain", buffer: Buffer.alloc(4097, 97) };
        const baseline = await readdir(directory);
        expect((await client.post("/upload", {
            multipart: { __RequestVerificationToken: csrf, File: tooLarge },
        })).status()).toBe(413);
        expect((await client.post("/api/upload", {
            headers: apiHeaders, multipart: { file: tooLarge },
        })).status()).toBe(413);
        const exact = Buffer.concat([prefix, Buffer.alloc(4096 - prefix.length - end.length, 97), end]);
        expect(await chunked(server.url + "/api/upload", Buffer.concat([exact, Buffer.from("x")]))).toBe(413);
        expect(await readdir(directory)).toEqual(baseline);
        expect(await chunked(server.url + "/api/upload", exact)).toBe(200);
        const db = new DatabaseSync(join(directory, "database.db"), { readOnly: true });
        try {
            expect(db.prepare("SELECT count(*) AS n FROM Drops").get().n).toBe(1);
        } finally { db.close(); }
    } finally {
        await client.dispose();
        await server.stop();
    }
});

test("disconnecting a streamed upload discards the temporary file before any row is committed", async ({
    server,
}) => {
    const baseline = await readdir(server.directory);
    const req = httpRequest(server.url + "/api/upload", {
        method: "POST",
        headers: { ...apiHeaders, "Content-Type": "multipart/form-data; boundary=stream" },
    });
    req.on("error", () => {}); // Destroying a request before its final boundary resets the connection.
    try {
        req.write('--stream\r\nContent-Disposition: form-data; name="file"; filename="partial.bin"\r\n\r\n');
        req.write(Buffer.alloc(256 * 1024, 97));
        await expect.poll(async () => (await readdir(server.directory)).length).toBe(baseline.length + 1);
    } finally {
        req.destroy();
    }
    await expect.poll(() => readdir(server.directory)).toEqual(baseline);
    const db = new DatabaseSync(join(server.directory, "database.db"), { readOnly: true });
    try {
        expect(db.prepare("SELECT count(*) AS n FROM Drops").get().n).toBe(0);
    } finally { db.close(); }
});

test("owner pane requests return only their content and recheck authorization", async ({
    request, playwright, baseURL,
}) => {
    const file = await upload(request);
    await loginHttp(request);
    const guest = await playwright.request.newContext({ baseURL });
    try {
        const headers = { "HX-Request": "true", "HX-Target": "div#drop-pane" };
        for (const [path, content] of [["/", "upload-form"], ["/drops/" + file.slug, "drop-detail"], [file.url, "public-drop"]]) {
            const response = await request.get(path, { headers });
            const html = await response.text();
            expect(response.headers()["cache-control"]).toBe("no-store");
            expect(html).toContain(`id="${content}"`);
            expect(html).not.toMatch(/<html|<noscript|<script|id="drop-list"/);
            const denied = await guest.get(path, { headers });
            expect(denied.headers()["hx-redirect"]).toBe("/login");
            expect(await denied.text()).not.toContain(file.fileName);
        }
    } finally { await guest.dispose(); }
});

test("owner login, session checks and logout work while SQLite is locked", async ({ request, server }) => {
    const db = new DatabaseSync(join(server.directory, "database.db"));
    try {
        expect(db.prepare("SELECT name FROM sqlite_master WHERE name='OwnerSessions'").get()).toBeUndefined();
        db.exec("BEGIN EXCLUSIVE");
        const login = await request.post("/login", {
            form: { ...credentials, __RequestVerificationToken: await token(request) },
            maxRedirects: 0,
        });
        expect(login.status()).toBe(302);
        const check = await request.head("/upload", { maxRedirects: 0 });
        expect(check.status()).toBe(204);
        const logout = await request.post("/?handler=Logout", {
            form: { __RequestVerificationToken: check.headers()["x-csrf-token"] },
            maxRedirects: 0,
        });
        expect(logout.status()).toBe(302);
        expect((await request.head("/upload", { maxRedirects: 0 })).status()).toBe(302);
    } finally {
        db.close();
    }
});

test("logout revokes one login and restarting the process revokes every owner login", async ({
    directory, playwright,
}) => {
    let server = await startServer(directory);
    const client = () => playwright.request.newContext({ baseURL: server.url });
    const owner = await client();
    const other = await client();
    const cookie = async request => (await request.storageState()).cookies.find(c => c.name === "teledrop.owner").value;
    const status = async value => (await fetch(server.url + "/", {
        headers: { Cookie: "teledrop.owner=" + value }, redirect: "manual",
    })).status;
    try {
        const csrf = await loginHttp(owner);
        const original = await cookie(owner);
        await loginHttp(other);
        const independent = await cookie(other);
        expect(await status(original)).toBe(200);
        await new Promise(resolve => setTimeout(resolve, 1010));
        await owner.head("/upload");
        const renewed = await cookie(owner);
        expect(renewed).not.toBe(original);
        const logout = await owner.post("/?handler=Logout", {
            form: { __RequestVerificationToken: csrf }, maxRedirects: 0,
        });
        expect(logout.status()).toBe(302);
        for (const value of [original, renewed]) expect(await status(value)).toBe(302);
        expect(await status(independent)).toBe(200);
        await server.stop();
        server = await startServer(directory);
        expect(await status(renewed)).toBe(302);
        expect(await status(independent)).toBe(302);
    } finally {
        await owner.dispose();
        await other.dispose();
        await server.stop();
    }
});

for (const action of ["wait", "logout", "login"]) {
    test(`a streaming upload renews at completion only for the original active login (${action})`, async ({
        context, server,
    }) => {
        const request = context.request;
        const csrf = await loginHttp(request);
        const cookies = (await request.storageState()).cookies.map(c => c.name + "=" + c.value).join("; ");
        const baseline = await readdir(server.directory);
        const result = Promise.withResolvers();
        const req = httpRequest(server.url + "/upload", {
            method: "POST",
            headers: { Cookie: cookies, "Content-Type": "multipart/form-data; boundary=stream" },
        }, res => {
            res.resume();
            result.resolve(res);
        });
        req.on("error", result.reject);
        try {
            req.write('--stream\r\nContent-Disposition: form-data; name="__RequestVerificationToken"\r\n\r\n' + csrf);
            req.write('\r\n--stream\r\nContent-Disposition: form-data; name="File"; filename="stream.bin"\r\n\r\n');
            req.write(Buffer.alloc(256 * 1024, 97));
            await expect.poll(async () => (await readdir(server.directory)).length).toBe(baseline.length + 1);
            if (action === "wait") {
                await new Promise(resolve => setTimeout(resolve, 1100));
            } else if (action === "logout") {
                await request.post("/?handler=Logout", { form: { __RequestVerificationToken: csrf } });
            } else {
                // Another tab signs in after expiry without an explicit logout.
                await context.clearCookies({ name: "teledrop.owner" });
                await loginHttp(request);
            }
            const finished = Math.floor(Date.now() / 1000);
            req.end("\r\n--stream--\r\n");
            const response = await result.promise;
            expect(response.statusCode).toBe(302);
            const owner = response.headers["set-cookie"]?.find(cookie => cookie.startsWith("teledrop.owner="));
            if (action === "wait") {
                expect(Number(owner.match(/^teledrop\.owner=(\d+)\./)[1])).toBeGreaterThanOrEqual(finished);
            } else {
                expect(owner).toBeUndefined();
            }
            const detail = await request.get(response.headers.location, { maxRedirects: 0 });
            expect(detail.status()).toBe(action === "logout" ? 302 : 200);
            const replay = await fetch(server.url + "/", { headers: { Cookie: cookies }, redirect: "manual" });
            expect(replay.status).toBe(action === "wait" ? 200 : 302);
        } finally { req.destroy(); }
    });
}

test("web errors have localized content and owner mutations reject browser-only CSRF tokens", async ({ request }) => {
    const guest = await token(request);
    await loginHttp(request);
    const bad = await request.post("/?handler=Logout", {
        form: { __RequestVerificationToken: guest }, headers: { "Accept-Language": "ko" },
    });
    expect(bad.status()).toBe(400);
    expect(await bad.text()).toContain("요청을 처리하지 못했습니다.");
    const missing = await request.get("/no-such-file", { headers: { "Accept-Language": "en" } });
    expect(missing.status()).toBe(404);
    expect(await missing.text()).toContain("File or page not found.");
    const unknown = await request.get("/unknown/nested/path");
    expect(unknown.status()).toBe(404);
    expect(unknown.headers()["content-type"]).toContain("text/html");
    expect((await request.post("/settings/language", { form: { language: "ko" } })).status()).toBe(400);
});

test("sorting by name ignores ASCII letter case in both directions", async ({ request }) => {
    await upload(request, { name: "Zebra.txt" });
    await upload(request, { name: "apple.txt" });
    await loginHttp(request);
    for (const direction of ["asc", "desc"]) {
        const html = await (await request.get("/?handler=DropList&sort=name&direction=" + direction)).text();
        const names = [...html.matchAll(/class="td-row-title" title="([^"]+)"/g)].map(m => m[1]);
        expect(names).toEqual(direction === "asc" ? ["apple.txt", "Zebra.txt"] : ["Zebra.txt", "apple.txt"]);
    }
});

test("login and file password queues reject excess requests independently", async ({ request, server }) => {
    const file = await upload(request);
    const csrf = await loginHttp(request);
    const saved = await request.post("/drops/" + file.slug + "?handler=Access", {
        form: {
            __RequestVerificationToken: csrf, DropId: await dropId(request, file.slug), Access: "password",
            NewDropPassword: "example", ConfirmDropPassword: "example",
        },
        maxRedirects: 0,
    });
    expect(saved.status()).toBe(302);

    // Start both bursts with a guest cookie. Do not reuse a successful login or unlock.
    const login = await fetch(server.url + "/login");
    const cookie = login.headers.getSetCookie().find(c => c.startsWith("teledrop.csrf=")).split(";")[0];
    const token = (await login.text()).match(/name="__RequestVerificationToken" value="([^"]+)"/)[1];
    const post = (path, fields) => fetch(server.url + path, {
        method: "POST", headers: { Cookie: cookie, "Accept-Language": "ko" }, redirect: "manual",
        body: new URLSearchParams({ __RequestVerificationToken: token, ...fields }),
    });
    const signIn = () => post("/login", credentials);
    const unlock = () => post(file.url + "?handler=Unlock", { DropPassword: "example" });
    const burst = send => Promise.all(Array.from({ length: 8 }, send));
    const results = await Promise.all([burst(unlock), burst(signIn)]);
    for (const responses of results) {
        const busy = responses.filter(r => r.status === 429);
        expect(busy.length).toBeGreaterThan(0);
        expect(responses.filter(r => r.status === 302).length).toBeGreaterThanOrEqual(3);
        for (const response of busy) {
            expect(response.headers.get("retry-after")).toBe("1");
            expect(await response.text()).toContain("비밀번호 요청이 많습니다.");
        }
        expect(responses.every(r => [302, 429].includes(r.status))).toBe(true);
    }
    expect((await signIn()).status).toBe(302);
    expect((await unlock()).status).toBe(302);
});
