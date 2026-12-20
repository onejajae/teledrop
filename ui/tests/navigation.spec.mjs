import { test, expect, login, upload } from "./server.mjs";
import { readFile } from "node:fs/promises";

const row = (page, slug) => page.locator(`#drop-list [data-drop-slug="${slug}"]`);
const openFile = async (page, file) => {
    await row(page, file.slug).click();
    await expect(page.locator("#drop-detail")).toHaveAttribute("data-drop-slug", file.slug);
    await expect(row(page, file.slug)).toHaveAttribute("aria-current", "page");
};

test.afterEach(async ({ page }) => {
    expect(await page.pageErrors()).toEqual([]);
});

test("home, two details and history share one filtered list and keep the visible row in place", async ({
    page, request, baseURL,
}) => {
    await page.setViewportSize({ width: 390, height: 620 });
    const files = [];
    for (let i = 0; i < 34; i++) files.push(await upload(request, { name: "note-" + (i + 10) + ".txt" }));
    await upload(request, { name: "unrelated.txt" });
    await login(page);
    const homeTitle = await page.title();
    await page.click("#drop-search-toggle");
    await page.fill("#drop-search-input", "note-");
    await page.click("#drop-search-submit");
    await expect(page.locator("#drop-search-clear")).toBeVisible();
    await page.click("#drop-sort-toggle");
    await page.click("#drop-sort-name");
    await expect(page.locator(".td-drop-row").first()).toContainText("note-43.txt");
    await page.click("#drop-list-next");
    await expect(page.locator(".td-drop-row")).toHaveCount(14);
    const [a, b] = [files[4], files[5]];
    const list = await page.locator("#drop-list").elementHandle();
    await row(page, a.slug).evaluate(el => el.scrollIntoView({ block: "center" }));
    const position = () => row(page, a.slug).evaluate(el => el.getBoundingClientRect().top);
    const before = await position();
    const fragments = [];
    page.on("request", req => {
        if (["fetch", "document"].includes(req.resourceType())) fragments.push([req.resourceType(), req.url()]);
    });
    await openFile(page, a);
    await expect(page).toHaveTitle("note-14.txt - teledrop");
    await expect(page.locator("#drop-heading")).toBeFocused();
    expect(Math.abs(await position() - before)).toBeLessThan(2);
    await openFile(page, b);
    await expect(page).toHaveURL(baseURL + "/drops/" + b.slug);
    await expect(row(page, a.slug)).not.toHaveAttribute("aria-current");
    await expect(page.locator("#drop-list .is-current")).toHaveCount(1);
    expect(Math.abs(await position() - before)).toBeLessThan(2);
    await page.evaluate(() => scrollTo(0, 0));
    await page.goBack();
    await expect(page.locator("#drop-heading")).toHaveText("note-14.txt");
    expect(Math.abs(await position() - before)).toBeLessThan(2);
    await page.goForward();
    await expect(page.locator("#drop-heading")).toHaveText("note-15.txt");
    await page.goBack();
    await expect(page.locator("#drop-heading")).toHaveText("note-14.txt");
    await page.goBack();
    await expect(page.locator("#upload-form")).toBeVisible();
    await expect(page).toHaveTitle(homeTitle);
    await expect(page.locator("#drop-list .is-current")).toHaveCount(0);
    expect(await list.evaluate(el => el === document.getElementById("drop-list"))).toBe(true);
    await expect(page.locator("#drop-search-input")).toHaveValue("note-");
    await expect(page.locator("#drop-list-prev")).toBeVisible();
    expect(fragments).toEqual([a, b, a, b, a, null].map(file =>
        ["fetch", baseURL + (file ? "/drops/" + file.slug : "/")]));
    await page.locator("#upload-file").setInputFiles({
        name: "after.txt", mimeType: "text/plain", buffer: Buffer.from("after"),
    });
    await expect(page.locator("#upload-filename")).toHaveText("after.txt");
    await page.click("#upload-submit");
    await expect(page.locator("#drop-heading")).toHaveText("after.txt");
});

test("a late file or list response cannot supersede the current selection", async ({ page, request, baseURL }) => {
    const first = await upload(request, { name: "first.txt" });
    const second = await upload(request, { name: "second.txt" });
    await login(page);
    const release = Promise.withResolvers();
    const listReady = Promise.withResolvers();
    const firstReady = Promise.withResolvers();
    await page.route("**/*handler=DropList*", async route => {
        const response = await route.fetch();
        listReady.resolve();
        await release.promise;
        await route.fulfill({ response });
    }, { times: 1 });
    await page.route("**/drops/" + first.slug, async route => {
        const response = await route.fetch();
        firstReady.resolve();
        await release.promise;
        await route.fulfill({ response });
    }, { times: 1 });
    try {
        await page.click("#drop-list-refresh");
        await listReady.promise;
        await row(page, first.slug).click();
        await firstReady.promise;
        await openFile(page, second);
    } finally {
        release.resolve();
    }
    await expect(page.locator("#drop-list-status")).toHaveAttribute("data-i18n-text", "List.Summary");
    await expect(row(page, second.slug)).toHaveAttribute("aria-current", "page");
    await expect(page.locator("#drop-heading")).toHaveText("second.txt");
    await expect(page.locator("#drop-list-refresh")).toHaveAttribute("href", new RegExp("/drops/" + second.slug));
    await expect(page).toHaveURL(baseURL + "/drops/" + second.slug);
    await page.goBack();
    await expect(page.locator("#upload-form")).toBeVisible();
});

test("a failed visit keeps the previous URL, editor and media, and a session challenge replaces the page", async ({
    page, request, baseURL,
}) => {
    const buffer = await readFile(new URL("./fixtures/preview.webm", import.meta.url));
    const first = await upload(request, { name: "watch.webm", mimeType: "video/webm", buffer });
    const other = await upload(request, { name: "other.txt" });
    await login(page);
    await openFile(page, first);
    const video = await page.locator("video").elementHandle();
    await page.click("#drop-actions-toggle");
    await page.click("#metadata-open");
    await page.fill("#DescriptionInput", "not saved");
    for (const failure of [route => route.abort(), route => route.fulfill({ status: 404, body: "gone" })]) {
        await page.route("**/drops/" + other.slug, failure, { times: 1 });
        await row(page, other.slug).click();
        await expect(page.locator("#drop-navigation-error")).toBeVisible();
        await expect(page.locator("#DescriptionInput")).toHaveValue("not saved");
        await expect(page.locator("#DescriptionInput")).toBeEditable();
        await expect(page).toHaveURL(baseURL + "/drops/" + first.slug);
        expect(await video.evaluate(el => el === document.querySelector("video"))).toBe(true);
    }
    await page.context().clearCookies();
    await row(page, other.slug).click();
    await expect(page).toHaveURL(baseURL + "/login");
    await expect(page.locator("#drop-list")).toHaveCount(0);
});

test("after switching files, recovery reads the selected ID and preserves its drafts and preview", async ({
    page, request,
}) => {
    const first = await upload(request, { name: "first.txt" });
    const buffer = await readFile(new URL("./fixtures/preview.webm", import.meta.url));
    const second = await upload(request, { name: "second.webm", mimeType: "video/webm", buffer });
    await login(page);
    await openFile(page, first);
    await openFile(page, second);
    const id = await page.locator("#drop-favorite [name=DropId]").inputValue();
    const video = await page.locator("video").elementHandle();
    await page.click("#drop-actions-toggle");
    await page.click("#metadata-open");
    await page.fill("#DescriptionInput", "draft");
    await page.route("**/drops/*?handler=Favorite", async route => {
        await route.fetch();
        await route.abort();
    });
    const recovery = page.waitForResponse("**/*?handler=RecoveryState*");
    const refresh = page.waitForRequest("**/*handler=DropList*");
    await page.click("#drop-actions-toggle");
    await page.click("#favorite-button");
    const url = new URL((await recovery).url());
    expect(url.pathname).toBe("/drops/" + second.slug);
    expect(url.searchParams.get("id")).toBe(id);
    expect(new URL((await refresh).url()).searchParams.get("currentSlug")).toBe(second.slug);
    await expect(page.locator("#drop-favorite")).toHaveAttribute("data-favorite-value", "true");
    await expect(page.locator("#DescriptionInput")).toHaveValue("draft");
    await expect(row(page, second.slug)).toHaveAttribute("aria-current", "page");
    expect(await video.evaluate(el => el === document.querySelector("video"))).toBe(true);
});

test("an active save blocks navigation until a new explicit click", async ({ page, request }) => {
    const first = await upload(request);
    const second = await upload(request, { name: "second.txt" });
    await login(page);
    await openFile(page, first);
    const saving = Promise.withResolvers();
    const release = Promise.withResolvers();
    await page.route("**/drops/*?handler=Metadata", async route => {
        const response = await route.fetch();
        saving.resolve();
        await release.promise;
        await route.fulfill({ response });
    });
    try {
        await page.click("#drop-actions-toggle");
        await page.click("#metadata-open");
        await page.fill("#DescriptionInput", "saved");
        await page.click("#drop-description-editor button[type=submit]");
        await saving.promise;
        await row(page, second.slug).click();
        await expect(page.locator("#drop-navigation-error")).toHaveAttribute("data-i18n-text", "Navigation.Wait");
    } finally {
        release.resolve();
    }
    await expect(page.locator("#drop-description")).toHaveText("saved");
    await expect(page.locator("#drop-detail")).toHaveAttribute("data-drop-slug", first.slug);
    await openFile(page, second);
    await expect(page.locator("#drop-navigation-error")).toBeHidden();
});

test("owner share view, PDF and home navigation initialize and release previews", async ({ page, request }) => {
    const buffer = await readFile(new URL("./fixtures/preview.pdf", import.meta.url));
    const pdf = await upload(request, { name: "doc.pdf", mimeType: "application/pdf", buffer });
    const text = await upload(request, { name: "memo.txt" });
    await login(page);
    await page.goto(text.url);
    const list = await page.locator("#drop-list").elementHandle();
    await page.click("#public-drop a[data-pane-link]");
    await expect(page.locator("#drop-heading")).toHaveText("memo.txt");
    await page.goBack();
    await expect(page.locator("#public-drop-heading")).toHaveText("memo.txt");
    await openFile(page, pdf);
    await expect(page.locator("[data-pdf-canvas]")).toBeVisible();
    await page.click("[data-pdf-next]");
    await expect(page.locator("[data-pdf-status]")).toHaveText("2 / 2 페이지");
    await page.click(".td-brand a");
    await expect(page.locator("#upload-card")).toBeVisible();
    await expect.poll(() => page.workers().length).toBe(0);
    await page.click("#language-toggle");
    await page.click("#language-en");
    await expect(page).toHaveTitle("Home - teledrop");
    await openFile(page, text);
    await expect(page).toHaveTitle("memo.txt - teledrop");
    expect(await list.evaluate(el => el.isConnected)).toBe(true);
});

test("native links keep list filters without JavaScript", async ({ browser, request, baseURL }) => {
    const file = await upload(request, { name: "match.txt" });
    await upload(request, { name: "other.txt" });
    const plain = await browser.newPage({ baseURL, javaScriptEnabled: false });
    try {
        await login(plain);
        await plain.goto("/?search=match&sort=name&direction=asc");
        await openFile(plain, file);
        expect(new URL(plain.url()).searchParams.get("search")).toBe("match");
        await expect(plain.locator(".td-drop-row")).toHaveCount(1);
        await expect(plain.locator("#drop-sort-name")).toHaveAttribute("aria-checked", "true");
    } finally { await plain.close(); }
});

test("a preview that loads later does not move the list while browsing", async ({ page, request }) => {
    await page.setViewportSize({ width: 390, height: 640 });
    for (let i = 0; i < 6; i++) await upload(request);
    const buffer = await readFile(new URL("./fixtures/preview.pdf", import.meta.url));
    const pdf = await upload(request, { name: "delayed.pdf", mimeType: "application/pdf", buffer });
    for (let i = 0; i < 9; i++) await upload(request);
    await login(page);
    const link = row(page, pdf.slug);
    await link.evaluate(el => el.scrollIntoView({ block: "center" }));
    const top = () => link.evaluate(el => el.getBoundingClientRect().top);
    const position = await top();
    const release = Promise.withResolvers();
    await page.route("**/d/" + pdf.slug + "*", async route => {
        await release.promise;
        await route.continue();
    });
    try {
        await openFile(page, pdf);
        expect(Math.abs(await top() - position)).toBeLessThan(2);
    } finally {
        release.resolve();
    }
    await expect(page.locator("[data-pdf-canvas]")).toBeVisible();
    await expect.poll(async () => Math.abs(await top() - position), { timeout: 1000 }).toBeLessThan(2);
});

test("a failed Back request returns to the open file with the draft intact", async ({ page, request, baseURL }) => {
    const first = await upload(request, { name: "first.txt" });
    const second = await upload(request, { name: "second.txt" });
    await login(page);
    await openFile(page, first);
    await openFile(page, second);
    await page.click("#drop-actions-toggle");
    await page.click("#metadata-open");
    await page.fill("#DescriptionInput", "keep this");
    await page.route("**/drops/" + first.slug, route => route.abort(), { times: 1 });
    await page.goBack();
    await expect(page.locator("#drop-navigation-error")).toBeVisible();
    await expect(page).toHaveURL(baseURL + "/drops/" + second.slug);
    await expect(page.locator("#DescriptionInput")).toHaveValue("keep this");
    await page.goBack();
    await expect(page.locator("#drop-heading")).toHaveText("first.txt");
    await expect(page.locator("#drop-navigation-error")).toBeHidden();
});

test("returning to a public share after sign-out removes the owner controls and list", async ({ page, request }) => {
    const shared = await upload(request, { name: "shared.txt" });
    const privateFile = await upload(request, { name: "private.txt" });
    await login(page);
    await openFile(page, shared);
    await page.click("#access-toggle");
    await page.click("#access-public");
    await expect(page.locator("#drop-access")).toHaveAttribute("data-access-level", "public");
    await page.goto(shared.url);
    await openFile(page, privateFile);
    await page.context().clearCookies();
    await page.goBack();
    await expect(page.locator("#public-drop-heading")).toHaveText("shared.txt");
    await expect(page.locator("#drop-list, #drop-pane, #public-drop [data-pane-link]")).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText("private.txt");
});
