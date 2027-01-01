import { test, expect, credentials, dropId, login, upload } from "./server.mjs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { readFile, writeFile, truncate } from "node:fs/promises";

test("owner uploads, edits, renames, shares and deletes a file", async ({ page, browser, baseURL }) => {
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await login(page);
    await page
        .locator("#upload-file")
        .setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("browser upload") });
    await page.locator("#upload-submit").click();
    await expect(page.locator("#drop-heading")).toHaveText("notes.txt");
    await page.locator("#drop-actions-toggle").click();
    await page.locator("#metadata-open").click();
    await page.locator("#DescriptionInput").fill("워크숍 메모");
    await page.locator("#drop-description-editor button[type=submit]").click();
    await expect(page.locator("#drop-description")).toHaveText("워크숍 메모");
    await page.locator("#drop-actions-toggle").click();
    await page.locator("#slug-open").click();
    await page.locator("#SlugInput").fill("Workshop");
    await page.locator("#url-dialog button[type=submit]").click();
    await expect(page).toHaveURL(baseURL + "/drops/workshop");
    await page.locator("#access-toggle").click();
    await page.locator("#access-public").click();
    await expect(page.locator("#drop-access")).toHaveAttribute("data-access-level", "public");
    const visitor = await browser.newPage({ baseURL });
    await visitor.goto("/workshop");
    await expect(visitor.locator("#public-drop-heading")).toHaveText("notes.txt");
    await expect(visitor.locator("#drop-list")).toHaveCount(0);
    expect(await (await visitor.request.get("/d/workshop")).text()).toBe("browser upload");
    await visitor.close();
    await page.locator("#drop-actions-toggle").click();
    await page.locator("#delete-open").click();
    await page.locator("#delete-dialog button[type=submit]").click();
    await expect(page.locator(".td-alert-success")).toBeVisible();
    expect(errors).toEqual([]);
});

test("lost favorite response prompts a manual refresh without replacing the media or description draft", async ({
    page,
    request,
}) => {
    const buffer = await readFile(new URL("./fixtures/preview.webm", import.meta.url));
    const file = await upload(request, { name: "clip.webm", mimeType: "video/webm", buffer });
    await login(page);
    await page.goto("/drops/" + file.slug);
    await page.locator("video").evaluate((node) => {
        window.originalVideo = node;
    });
    await page.locator("#drop-actions-toggle").click();
    await page.locator("#metadata-open").click();
    await page.locator("#DescriptionInput").fill("unsaved");
    await page.route("**/drops/*?handler=Favorite", async (route) => {
        await route.fetch();
        await route.abort();
    });
    await page.locator("#drop-actions-toggle").click();
    await page.locator("#favorite-button").click();
    await expect(page.locator("[data-operation-error=favorite]")).toHaveAttribute("data-i18n-text", "Operation.Failed");
    await expect(page.locator("#drop-favorite")).toHaveAttribute("data-favorite-value", "false");
    await expect(page.locator("[data-list-favorite]")).toBeHidden();
    expect(await page.locator("video").evaluate((node) => node === window.originalVideo)).toBe(true);
    await expect(page.locator("#DescriptionInput")).toHaveValue("unsaved");
});

test("password unlock shows the PDF and supports page navigation", async ({
    page,
    request,
    browser,
    baseURL,
}) => {
    const buffer = await readFile(new URL("./fixtures/preview.pdf", import.meta.url));
    const file = await upload(request, { name: "report.pdf", mimeType: "application/pdf", buffer });
    await login(page);
    await page.goto("/drops/" + file.slug);
    await page.locator("#access-toggle").click();
    await page.locator("#access-password").click();
    await page.locator("#NewDropPassword").fill("별빛");
    await page.locator("#password-confirm").fill("별빛");
    await page.locator("#password-form button[type=submit]").click();
    await expect(page.locator("#drop-access")).toHaveAttribute("data-access-level", "password");
    const visitor = await browser.newPage({ baseURL, locale: "ko" });
    const locked = await visitor.goto(file.url);
    expect(locked.status()).toBe(401);
    await visitor.route("**/*?handler=Unlock", route => route.fulfill({ status: 429 }), { times: 1 });
    await visitor.locator("#DropPassword").fill("별빛");
    await visitor.locator("[data-public-unlock] button").click();
    await expect(visitor.locator("[data-public-error]")).toHaveText("비밀번호 요청이 많습니다. 잠시 후 다시 시도해 주세요.");
    await expect(visitor.locator("#DropPassword")).toHaveValue("별빛");
    await visitor.locator("#DropPassword").fill("wrong");
    await visitor.locator("[data-public-unlock] button").click();
    await expect(visitor.locator("#unlock-error")).toBeVisible();
    await visitor.locator("#DropPassword").fill("별빛");
    await visitor.locator("[data-public-unlock] button").click();
    await expect(visitor.locator("[data-pdf-canvas]")).toBeVisible();
    await visitor.locator("[data-pdf-next]").click();
    await expect(visitor.locator("[data-pdf-status]")).toHaveText("2 / 2 페이지");
    await visitor.close();
});

test("language, theme, sort, and pagination", async ({ page, request }) => {
    for (let i = 1; i <= 21; i++)
        await upload(request, { name: `note-${String(i).padStart(2, "0")}.txt` });
    await login(page);
    await expect(page.locator(".td-drop-row")).toHaveCount(20);
    await page.locator("#drop-list-next").click();
    await expect(page.locator(".td-drop-row")).toHaveCount(1);
    await page.locator("#drop-sort-toggle").click();
    await page.locator("#drop-sort-name").click();
    await expect(page.locator(".td-drop-row").first()).toContainText("note-21");
    await expect(page.locator(".td-drop-row")).toHaveCount(20);
    await expect(page.locator("#drop-list input, #drop-search-toggle")).toHaveCount(0);
    await page.locator("#language-toggle").click();
    await page.locator("#language-en").click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await page.locator("#theme-toggle").click();
    const theme = await page.locator("html").getAttribute("data-theme");
    await page.reload();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
});

test("plain multipart forms work with JavaScript disabled", async ({ browser, baseURL }) => {
    const page = await browser.newPage({ baseURL, javaScriptEnabled: false });
    await login(page);
    await page
        .locator("#upload-file")
        .setInputFiles({ name: "plain.txt", mimeType: "text/plain", buffer: Buffer.from("plain") });
    await page.locator("#upload-submit").click();
    await expect(page.locator("#drop-heading")).toHaveText("plain.txt");
    await page.locator("#DescriptionInput").fill("plain form");
    await page.locator("#drop-description-editor button[type=submit]").click();
    await expect(page.locator("#DescriptionInput")).toHaveValue("plain form");
    await page.close();
});

for (const action of ["Delete", "Slug"]) {
    test(`lost ${action} response prompts a refresh without automatic navigation`, async ({
        request, page, baseURL,
    }) => {
        const first = await upload(request, { name: "original.txt" });
        const second = await upload(request, { name: "replacement.txt" });
        await login(page);
        await page.goto("/drops/" + first.slug);
        const csrf = await page.locator('#url-dialog input[name="__RequestVerificationToken"]').inputValue();
        const secondId = await dropId(page.request, second.slug);
        let writes = 0;
        await page.route(`**/drops/${first.slug}?handler=${action}`, async route => {
            writes++;
            const written = await route.fetch();
            expect(written.status()).toBe(204);
            const replace = await page.request.post("/drops/" + second.slug + "?handler=Slug", {
                form: { __RequestVerificationToken: csrf, DropId: secondId, SlugInput: first.slug },
                maxRedirects: 0,
            });
            expect(replace.status()).toBe(302);
            await route.abort();
        });
        const deleting = action === "Delete";
        await page.locator("#drop-actions-toggle").click();
        await page.locator(deleting ? "#delete-open" : "#slug-open").click();
        if (!deleting) await page.locator("#SlugInput").fill("renamed-after-retry");
        await page.locator((deleting ? "#delete-dialog" : "#url-dialog") + " button[type=submit]").click();
        await expect(page.locator(`[data-operation-error=${action.toLowerCase()}]`)).toHaveAttribute("data-i18n-text", "Operation.Failed");
        await expect(page).toHaveURL(baseURL + "/drops/" + first.slug);
        expect(writes).toBe(1);
        await page.goto("/drops/" + first.slug);
        await expect(page.locator("#drop-heading")).toHaveText("replacement.txt");
    });
}

test("invalid URL keeps the modal open and releases other actions when dismissed", async ({ page, request }) => {
    const file = await upload(request);
    await login(page);
    await page.goto("/drops/" + file.slug);
    await page.locator("#drop-actions-toggle").click();
    await page.locator("#slug-open").click();
    await page.locator("#SlugInput").fill("invalid!");
    await page.locator("#url-dialog button[type=submit]").click();
    await expect(page.locator("#url-dialog:modal #slug-error")).toBeVisible();
    await expect(page.locator("#SlugInput")).toHaveAttribute("aria-invalid", "true");
    await page.keyboard.press("Escape");
    await expect(page.locator("#drop-actions-toggle")).toBeFocused();
    await page.locator("#drop-actions-toggle").click();
    await page.locator("#favorite-button").click();
    await expect(page.locator("#drop-favorite")).toHaveAttribute("data-favorite-value", "true");
});

test("upload keeps the preview and measures only the last three seconds of transfer", async ({ page }) => {
    await page.setViewportSize({ width: 320, height: 720 });
    await login(page);
    const input = page.locator("#upload-file");
    const card = page.locator("#upload-card");
    const speed = page.locator("#upload-speed");
    await input.setInputFiles(fileURLToPath(new URL("./fixtures/preview.webm", import.meta.url)));
    const preview = page.locator("#upload-video");
    await preview.evaluate(video => video.readyState || new Promise(resolve => video.onloadedmetadata = resolve));
    const source = await preview.getAttribute("src");
    const height = (await card.boundingBox()).height;

    // Control the browser's upload events independently of loopback network timing.
    await page.clock.install({ time: new Date("2026-01-01T00:00:00Z") });
    await page.clock.pauseAt(new Date("2026-01-01T00:00:01Z"));
    await page.evaluate(() => {
        XMLHttpRequest.prototype.send = function () {
            window.transfer = this.upload;
            this.upload.dispatchEvent(new ProgressEvent("loadstart"));
        };
    });
    await page.locator("#upload-submit").click();
    await expect.poll(() => page.evaluate(() => Boolean(window.transfer))).toBe(true);
    await expect(input).toBeDisabled();
    await expect(preview).toBeVisible();
    await expect(preview).toHaveAttribute("src", source);
    await expect(page.locator("#upload-submit")).toBeHidden();
    await page.locator("#upload-zone").evaluate(zone => {
        const dataTransfer = new DataTransfer();
        dataTransfer.items.add(new File(["other"], "other.txt"));
        zone.dispatchEvent(new DragEvent("drop", { dataTransfer }));
    });
    await expect(page.locator("#upload-filename")).toHaveText("preview.webm");
    const progress = loaded => page.evaluate(bytes => {
        window.transfer.dispatchEvent(new ProgressEvent("progress", {
            lengthComputable: true, loaded: bytes, total: 4 * 1024 * 1024,
        }));
    }, loaded);
    await progress(128 * 1024);
    await page.clock.runFor(500);
    await expect(speed).toHaveText("256 KB/s");
    await progress(2 * 1024 * 1024);
    await page.clock.runFor(500);
    await expect(speed).toHaveText("2 MB/s");
    await expect(page.locator("#upload-percent")).toHaveText("50%");
    expect((await card.boundingBox()).height).toBe(height);
    // A late timer tick must exclude the first 128 KB, which is now over three seconds old.
    await page.clock.fastForward(2250);
    await expect(speed).toHaveText("640 KB/s");
    await page.clock.runFor(750);
    await expect(speed).toHaveText("0 B/s");
    await progress(4 * 1024 * 1024 - 1);
    await expect(page.locator("#upload-percent")).toHaveText("99%");
    await page.evaluate(() => {
        window.transfer.dispatchEvent(new ProgressEvent("load"));
        window.transfer.dispatchEvent(new ProgressEvent("loadend"));
    });
    await page.clock.runFor(1000);
    await expect(speed).toBeHidden();
    await expect(page.locator("#upload-progress-title")).toHaveText("저장 확인 중");
    await expect(page.locator("#upload-percent")).toHaveText("전송 100%");
    expect((await card.boundingBox()).height).toBe(height);
});

test("selecting a new file clears the failed transfer and retry action", async ({ page }) => {
    await login(page);
    await page.route("**/upload", route => route.request().method() === "HEAD"
        ? route.continue() : route.fulfill({ status: 500 }));
    const input = page.locator("#upload-file");
    await input.setInputFiles({ name: "first.txt", mimeType: "text/plain", buffer: Buffer.alloc(2048) });
    await expect(page.locator("#upload-size")).toHaveText("2 KB");
    await page.locator("#upload-submit").click();
    await expect(page.locator("#upload-submit")).toHaveText("다시 시도");
    await expect(page.locator("#upload-progress")).toBeHidden();
    await expect(page.locator("#upload-error")).toBeVisible();
    await input.setInputFiles({ name: "next.txt", mimeType: "text/plain", buffer: Buffer.alloc(1) });
    await expect(page.locator("#upload-error")).toBeHidden();
    await expect(page.locator("#upload-size")).toHaveText("1 B");
    await expect(page.locator("#upload-submit")).toHaveText("업로드");
});

test("changing language preserves the selected file and translates a failed upload before retry", async ({ page }) => {
    await login(page);
    const selected = page.locator("#upload-file");
    await selected.setInputFiles({ name: "원본.txt", mimeType: "text/plain", buffer: Buffer.from("retry") });
    await page.route("**/upload", route => {
        if (route.request().method() === "HEAD") return route.continue();
        return route.fulfill({ status: 413 });
    });
    await page.locator("#upload-submit").click();
    await expect(page.locator("#upload-error")).toHaveText("파일이 최대 크기를 초과했습니다.");
    await page.unroute("**/upload");
    await page.locator("#language-toggle").click();
    await page.locator("#language-en").click();
    await expect(page.locator("#upload-error")).toHaveText("The file exceeds the maximum size.");
    expect(await selected.evaluate(e => e.files[0]?.name)).toBe("원본.txt");
    await page.locator("#upload-submit").click();
    await expect(page.locator("#drop-heading")).toHaveText("원본.txt");
});

for (const action of ["Delete", "Access"]) {
    test(`stale ${action} reports the conflict without changing its replacement`, async ({
        request, page, baseURL,
    }) => {
        const a = await upload(request, { name: "original.txt" });
        const b = await upload(request, { name: "replacement.txt" });
        await login(page);
        await page.goto("/drops/" + a.slug);
        if (action === "Delete") {
            await page.locator("#drop-actions-toggle").click();
            await page.locator("#delete-open").click();
            await expect(page.locator("#delete-question")).toContainText("original.txt");
        } else {
            await page.locator("#access-toggle").click();
        }
        const csrf = await page.locator("#delete-dialog [name=__RequestVerificationToken]").inputValue();
        for (const [file, slug] of [[a, "moved"], [b, a.slug]]) {
            const id = await dropId(page.request, file.slug);
            const rename = await page.request.post("/drops/" + file.slug + "?handler=Slug", {
                form: { __RequestVerificationToken: csrf, DropId: id, SlugInput: slug },
                maxRedirects: 0,
            });
            expect(rename.status()).toBe(302);
        }
        const response = page.waitForResponse(r => r.url().includes("handler=" + action));
        await page.locator(action === "Delete" ? "#delete-dialog button[type=submit]" : "#access-public").click();
        expect((await response).status()).toBe(409);
        await expect(page.locator(`[data-operation-error=${action.toLowerCase()}]`).first()).toHaveAttribute("data-i18n-text", "Operation.NotFound");
        await expect(page).toHaveURL(baseURL + "/drops/" + a.slug);
        await expect(page.locator("#drop-heading")).toHaveText("original.txt");
        await page.goto("/drops/" + a.slug);
        await expect(page.locator("#drop-heading")).toHaveText("replacement.txt");
        await expect(page.locator("#drop-access")).toHaveAttribute("data-access-level", "private");
        expect((await request.get(a.url, { maxRedirects: 0 })).status()).toBe(302);
    });
}

for (const fail of [false, true]) {
    test(`single-page PDF keeps the download available when initial rendering ${fail ? "fails" : "succeeds"}`, async ({
        page, request,
    }) => {
        const buffer = await readFile(new URL("./fixtures/single-page.pdf", import.meta.url));
        const file = await upload(request, { name: "one.pdf", mimeType: "application/pdf", buffer });
        await login(page);
        if (fail) {
            await page.addInitScript(() => {
                const original = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function (...args) {
                    if (this.matches("[data-pdf-canvas]") && args[0] === "2d") {
                        throw new Error("Test canvas unavailable");
                    }
                    return original.apply(this, args);
                };
            });
        }
        await page.goto("/drops/" + file.slug);
        await expect(page.locator("[data-pdf-status]")).toHaveAttribute("data-i18n-text", fail ? "Pdf.PageFailed" : "Pdf.Page");
        await expect(page.locator("[data-pdf-canvas]")).toBeVisible({ visible: !fail });
        await expect(page.locator("[data-pdf-next]")).toBeDisabled();
        await expect(page.locator("[data-pdf-prev]")).toBeDisabled();
        const href = await page.locator("#drop-download").getAttribute("href");
        const download = await page.request.get(href);
        expect(download.status()).toBe(200);
        expect(await download.body()).toEqual(buffer);
        expect(await page.pageErrors()).toEqual([]);
    });
}

test("a stale login tab and language form survive changes in sign-in state", async ({ page, context }) => {
    await page.goto("/login");
    const second = await context.newPage();
    await login(second);
    await page.fill("#Username", credentials.Username);
    await page.fill("#Password", credentials.Password);
    await page.click(".td-login button[type=submit]");
    await expect(page.locator("#upload-form")).toBeVisible();
    await context.clearCookies({ name: "teledrop.owner" });
    await page.click("#language-toggle");
    await page.click("#language-en");
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await expect(page.locator("#language-error")).toBeHidden();
});

test("an expired upload checks the session before sending and keeps the selected file for retry", async ({
    page, context, directory,
}) => {
    await login(page);
    const methods = [];
    page.on("request", req => {
        if (new URL(req.url()).pathname === "/upload") methods.push(req.method());
    });
    await context.clearCookies();
    const selected = page.locator("#upload-file");
    for (const size of [80 * 1024 * 1024, 2048]) {
        const path = join(directory, "upload.bin");
        await writeFile(path, "");
        await truncate(path, size);
        await selected.setInputFiles(path);
        await page.click("#upload-submit");
        await expect(page.locator("#upload-login")).toBeVisible();
        await expect(page.locator("#upload-error")).toHaveAttribute("data-i18n-text", "Upload.Expired");
        expect(await selected.evaluate(input => input.files[0].size)).toBe(size);
    }
    expect(methods).toEqual(["HEAD", "HEAD"]);
    const popup = context.waitForEvent("page");
    await page.click("#upload-login");
    const tab = await popup;
    await tab.fill("#Username", credentials.Username);
    await tab.fill("#Password", credentials.Password);
    await tab.click(".td-login button[type=submit]");
    await expect(tab.locator("#upload-form")).toBeVisible();
    await tab.close();
    await page.click("#upload-submit");
    await expect(page.locator("#drop-heading")).toHaveText("upload.bin");
    expect(methods).toEqual(["HEAD", "HEAD", "HEAD", "POST"]);
});

test("theme works without persistent storage", async ({ page }) => {
    await page.addInitScript(() => Object.defineProperty(window, "localStorage", {
        get() { throw new DOMException("Storage blocked", "SecurityError"); },
    }));
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/login");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "teledrop-dark");
    const button = page.locator("#theme-toggle");
    await button.click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "teledrop-light");
    await expect(button).toHaveAttribute("data-i18n-aria-label", "Theme.Dark");
    await expect(button).toHaveAttribute("data-i18n-tooltip", "Theme.Dark");
    expect(await page.pageErrors()).toEqual([]);
});

test("a missing upload redirect releases controls without sending the file again", async ({ page }) => {
    await login(page);
    let posts = 0;
    await page.route("**/upload", route => {
        if (route.request().method() === "HEAD") return route.continue();
        posts++;
        return route.fulfill({ status: 204 });
    });
    const input = page.locator("#upload-file");
    await input.setInputFiles({ name: "a.txt", mimeType: "text/plain", buffer: Buffer.from("a") });
    await page.click("#upload-submit");
    await expect(page.locator("#upload-error")).toHaveAttribute("data-i18n-text", "Operation.Failed");
    await expect(input).toBeEnabled();
    await expect(page.locator("#upload-submit")).toBeEnabled();
    await expect(page.locator("#upload-filename")).toHaveText("a.txt");
    expect(posts).toBe(1);
});

test("a delayed detail uses the current language and preserves unchanged list text", async ({ page }) => {
    const file = await upload(page.request);
    await login(page);
    const ready = Promise.withResolvers();
    const release = Promise.withResolvers();
    await page.route("**/drops/" + file.slug, async route => {
        const response = await route.fetch();
        ready.resolve();
        await release.promise;
        await route.fulfill({ response });
    });
    try {
        await page.click(".td-drop-row");
        await ready.promise;
        await page.click("#language-toggle");
        await page.click("#language-en");
        await expect(page.locator("html")).toHaveAttribute("lang", "en");
        await page.evaluate(() => {
            window.originalSize = document.querySelector("#drop-list [data-file-size]").firstChild;
        });
    } finally {
        release.resolve();
    }
    await expect(page.locator("#drop-heading")).toHaveText("sample.txt");
    await expect(page.locator("#access-current .td-access-full")).toHaveText("Only me");
    expect(await page.evaluate(() => window.originalSize.isConnected)).toBe(true);
});
