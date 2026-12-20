import { test, expect, login, upload } from "./server.mjs";
import { DatabaseSync } from "node:sqlite";
import { existsSync } from "node:fs";
import { join } from "node:path";

async function detail(page) {
    const file = await upload(page.request, { name: "first.txt" });
    await login(page);
    await page.goto("/drops/" + file.slug);
    return file;
}

async function edit(page, text) {
    await page.click("#drop-actions-toggle");
    await page.click("#metadata-open");
    await page.fill("#DescriptionInput", text);
}

async function save(page) {
    await edit(page, "saved");
    await page.click("#drop-description-editor button[type=submit]");
}

// The server commits normally. Only delivery of the response is delayed.
async function holdResponse(page, pattern) {
    const ready = Promise.withResolvers();
    const release = Promise.withResolvers();
    await page.route(pattern, async route => {
        const response = await route.fetch();
        ready.resolve(response.status());
        await release.promise;
        await route.fulfill({ response });
    }, { times: 1 });
    return { status: ready.promise, release: release.resolve };
}

function writes(page) {
    const actions = [];
    page.on("request", req => {
        if (req.method() === "POST") actions.push(new URL(req.url()).searchParams.get("handler"));
    });
    return actions;
}

test.afterEach(async ({ page }) => {
    expect(await page.pageErrors()).toEqual([]);
});

for (const [action, close] of [["delete", "Cancel"], ["delete", "Escape"], ["delete", "backdrop"], ["slug", "Close"]]) {
    test(`${action} cannot be queued during a save or sent after ${close}`, async ({ page, server }) => {
        const file = await detail(page);
        const actions = writes(page);
        const delay = await holdResponse(page, "**/*?handler=Metadata");
        const dialog = page.locator(action === "delete" ? "#delete-dialog" : "#url-dialog");
        try {
            await save(page);
            expect(await delay.status).toBe(200);
            await page.click("#drop-actions-toggle");
            await page.click(`#${action}-open`);
            if (action === "slug") await page.fill("#SlugInput", "not-confirmed");
            await expect(dialog.locator("button[type=submit]")).toBeDisabled();
            await expect(dialog.locator("[data-wait-for-save]")).toBeVisible();
            await dialog.locator("form").evaluate(form => form.requestSubmit());
            if (close === "Escape") await page.keyboard.press("Escape");
            else if (close === "backdrop") await page.mouse.click(5, 5);
            else if (close === "Cancel") await dialog.locator("form [data-dialog-close]").click();
            else await dialog.locator("[data-dialog-close]").first().click();
            await expect(dialog).not.toBeVisible();
        } finally {
            delay.release();
        }
        await expect(page.locator("#drop-description")).toHaveText("saved");
        await expect(page.locator("#favorite-button")).toBeEnabled();
        expect(actions).toEqual(["Metadata"]);
        const db = new DatabaseSync(join(server.directory, "database.db"), { readOnly: true });
        try {
            const row = db.prepare("SELECT Location FROM Drops WHERE Slug=?").get(file.slug);
            expect(row).toBeTruthy();
            expect(existsSync(join(server.directory, row.Location))).toBe(true);
        } finally {
            db.close();
        }
    });
}

test("editing or clearing a slug during a save still requires explicit confirmation", async ({ page, baseURL }) => {
    await detail(page);
    const actions = writes(page);
    const delay = await holdResponse(page, "**/*?handler=Metadata");
    try {
        await save(page);
        expect(await delay.status).toBe(200);
        await page.click("#drop-actions-toggle");
        await page.click("#slug-open");
        await page.fill("#SlugInput", "unconfirmed");
        await page.press("#SlugInput", "Enter");
        await page.fill("#SlugInput", "");
    } finally {
        delay.release();
    }
    const submit = page.locator("#url-dialog button[type=submit]");
    await expect(submit).toBeEnabled();
    await submit.click();
    await expect(page.locator("#favorite-button")).toBeEnabled();
    expect(actions).toEqual(["Metadata"]);
    await page.fill("#SlugInput", "confirmed");
    await submit.click();
    await expect(page).toHaveURL(baseURL + "/drops/confirmed");
    expect(actions).toEqual(["Metadata", "Slug"]);
});

test("a failed save still finishes the latest pending search and keeps the draft", async ({ page }) => {
    await upload(page.request, { name: "other.txt" });
    await detail(page);
    await expect(page.locator(".td-drop-row")).toHaveCount(2);
    await page.route("**/*?handler=Metadata", route => route.abort());
    const delay = await holdResponse(page, "**/*handler=DropList*");
    try {
        await page.click("#drop-search-toggle");
        await page.fill("#drop-search-input", "first.txt");
        await page.click("#drop-search-submit");
        expect(await delay.status).toBe(200);
        await save(page);
        await expect(page.locator("[data-operation-error=metadata]")).toBeVisible();
    } finally {
        delay.release();
    }
    await expect(page.locator(".td-drop-row")).toHaveCount(1);
    await expect(page.locator(".td-drop-row")).toContainText("first.txt");
    await expect(page.locator("#drop-list-status")).not.toHaveAttribute("data-i18n-text", "List.Loading");
    await expect(page.locator("#DescriptionInput")).toHaveValue("saved");
});

test("a late search cannot replace newer results", async ({ page }) => {
    await upload(page.request, { name: "second.txt" });
    await detail(page);
    const delay = await holdResponse(page, "**/*handler=DropList*");
    await page.click("#drop-search-toggle");
    const search = async term => {
        await page.fill("#drop-search-input", term);
        await page.click("#drop-search-submit");
    };
    try {
        await search("first");
        expect(await delay.status).toBe(200);
        await search("second");
        await expect(page.locator(".td-drop-row")).toHaveCount(1);
        await expect(page.locator(".td-drop-row")).toContainText("second.txt");
    } finally {
        delay.release();
    }
    await page.waitForLoadState("networkidle");
    await expect(page.locator(".td-drop-row")).toContainText("second.txt");
    await expect(page.locator("#drop-search-input")).toHaveValue("second");
});

test("successful edits refresh the list and update sharing in the same response", async ({ page }) => {
    await detail(page);
    const otherReads = [];
    page.on("request", req => {
        const handler = new URL(req.url()).searchParams.get("handler");
        if (handler && req.method() === "GET" && handler !== "DropList") otherReads.push(handler);
    });
    await save(page);
    await expect(page.locator("#drop-description")).toHaveText("saved");
    await page.click("#drop-actions-toggle");
    await page.click("#favorite-button");
    await expect(page.locator("#drop-favorite")).toHaveAttribute("data-favorite-value", "true");
    await page.click("#access-toggle");
    await page.click("#access-public");
    await expect(page.locator("#drop-share-state p")).toHaveAttribute("data-i18n-text", "Share.Public");
    await expect(page.locator(".td-drop-row .td-row-public")).toBeVisible();
    await expect(page.locator("[data-list-favorite]")).toBeVisible();
    expect(otherReads).toEqual([]);
});

test("a lost access response and failed verification only retry the read", async ({ page }) => {
    await detail(page);
    await edit(page, "draft");
    const actions = writes(page);
    await page.route("**/*?handler=Access", async route => {
        await route.fetch();
        await route.abort();
    });
    await page.route("**/*handler=RecoveryState*", route => route.abort(), { times: 1 });
    await page.click("#access-toggle");
    await page.click("#access-public");
    await expect(page.locator("[data-operation-error=access]").first()).toHaveAttribute("data-i18n-text", "Operation.CheckFailed");
    await expect(page.locator("#favorite-button")).toBeDisabled();
    await page.click("#drop-list-refresh");
    await expect(page.locator("#drop-access")).toHaveAttribute("data-access-level", "public");
    await expect(page.locator("#drop-share-state p")).toHaveAttribute("data-i18n-text", "Share.Public");
    await expect(page.locator("#DescriptionInput")).toHaveValue("draft");
    await expect(page.locator("#favorite-button")).toBeEnabled();
    expect(actions).toEqual(["Access"]);
});

test("overlapping edits reconcile once by ID and keep the user's search", async ({ page }) => {
    await upload(page.request, { name: "other.txt" });
    await detail(page);
    await page.click("#drop-search-toggle");
    await page.fill("#drop-search-input", "first");
    await page.click("#drop-search-submit");
    await expect(page.locator(".td-drop-row")).toHaveCount(1);

    const actions = writes(page);
    const reads = [];
    page.on("request", req => {
        const handler = new URL(req.url()).searchParams.get("handler");
        if (handler && req.method() === "GET") reads.push(handler);
    });
    const release = Promise.withResolvers();
    await page.route(/\?handler=(Favorite|Access)$/, async route => {
        await route.fetch();
        if (route.request().url().endsWith("Favorite")) await release.promise;
        await route.abort();
    });
    try {
        await page.click("#drop-actions-toggle");
        await page.click("#favorite-button");
        await page.click("#access-toggle");
        await page.click("#access-public");
        await expect(page.locator("#access-menu")).toHaveAttribute("aria-busy", "false");
        expect(reads).toEqual([]);
    } finally {
        release.resolve();
    }
    await expect(page.locator(".td-drop-row .td-row-public")).toBeVisible();
    await expect(page.locator("[data-list-favorite]")).toBeVisible();
    await expect(page.locator("#drop-search-input")).toHaveValue("first");
    await expect(page.locator(".td-drop-row")).toHaveCount(1);
    expect(actions).toEqual(["Favorite", "Access"]);
    expect(reads).toEqual(["RecoveryState", "DropList"]);
});

test.describe("plain forms", () => {
    test.use({ javaScriptEnabled: false });

    test("password confirmation must match before a private file is shared", async ({ page, request }) => {
        const file = await detail(page);
        await page.fill("#NewDropPassword", "first");
        await page.fill("#password-confirm", "different");
        await page.click("#password-form button[type=submit]");
        await expect(page.locator("#password-error")).toHaveAttribute("data-i18n-text", "Password.Mismatch");
        await expect(page.locator("#NewDropPassword")).toHaveValue("");
        await expect(page.locator("#password-confirm")).toHaveValue("");
        await expect(page.locator("#drop-access")).toHaveAttribute("data-access-level", "private");
        expect((await request.get(file.url, { maxRedirects: 0 })).status()).toBe(302);
        await page.fill("#NewDropPassword", "same");
        await page.fill("#password-confirm", "same");
        await page.click("#password-form button[type=submit]");
        expect((await request.get(file.url)).status()).toBe(401);
    });

    test("keyboard traversal reaches the visible owner actions and sorting links", async ({ page, browserName }) => {
        await detail(page);
        const ids = new Set(["favorite-button", "access-public", "drop-sort-name"]);
        // macOS WebKit's default Tab sequence skips buttons and links. Option+Tab includes them.
        const key = browserName === "webkit" && process.platform === "darwin" ? "Alt+Tab" : "Tab";
        for (let i = 0; i < 45 && ids.size; i++) {
            await page.keyboard.press(key);
            ids.delete(await page.evaluate(() => document.activeElement.id));
        }
        expect([...ids]).toEqual([]);
    });
});
