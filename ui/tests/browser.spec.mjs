import { test, expect, login, upload } from "./server.mjs";
import { readFile } from "node:fs/promises";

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

test("lost favorite response reconciles without replacing the media or description draft", async ({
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
    const recovered = page.waitForResponse((res) => res.url().includes("handler=FavoriteState"));
    await page.locator("#favorite-button").click();
    await recovered;
    await expect(page.locator("#drop-favorite")).toHaveAttribute("data-favorite-value", "true");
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

test("language, theme, list search, sort, and pagination", async ({ page, request }) => {
    for (let i = 1; i <= 21; i++)
        await upload(request, { name: `note-${String(i).padStart(2, "0")}.txt` }, i === 11 ? "find_%" : "");
    await login(page);
    await expect(page.locator(".td-drop-row")).toHaveCount(20);
    await page.locator("#drop-list-next").click();
    await expect(page.locator(".td-drop-row")).toHaveCount(1);
    await page.locator("#drop-sort-toggle").click();
    await page.locator("#drop-sort-name").click();
    await expect(page.locator(".td-drop-row").first()).toContainText("note-21");
    await page.locator("[data-toggle-search]").click();
    await page.locator("#drop-search-input").fill("find_%");
    await page.locator("#drop-search-submit").click();
    await expect(page.locator(".td-drop-row")).toHaveCount(1);
    await expect(page.locator(".td-drop-row")).toHaveText(/note-11/);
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
