import { test as base, expect } from "@playwright/test";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createInterface } from "node:readline";

const root = fileURLToPath(new URL("../../", import.meta.url));
export const binary = resolve(root, process.env.TELEDROP_TEST_BINARY ?? "target/release/teledrop");
export const credentials = { Username: "owner", Password: "password" };
// A fixed single-lane Argon2id fixture for the test owner.
export const ownerHash =
    "$argon2id$v=19$m=65536,t=3,p=1$boeelfdCEZ6HSRecSuVu4g$5jFE58Oj7mQCQhGFb7UV+v9CBjukaNEJ0XrpbhudVA8";
export const apiHeaders = { "X-API-Key": "local-test-key" };

export async function startServer(directory, overrides = {}, { cwd = root, args = [], onLog } = {}) {
    const child = spawn(binary, args, {
        cwd,
        env: {
            ...process.env,
            WEB_USERNAME: credentials.Username,
            WEB_PASSWORD: ownerHash,
            TELEDROP_API_KEY: apiHeaders["X-API-Key"],
            SHARE_DIRECTORY: directory,
            TELEDROP_DATABASE: join(directory, "database.db"),
            TELEDROP_LISTEN: "127.0.0.1:0",
            TELEDROP_ASSETS: join(root, "ui/wwwroot"),
            MAX_UPLOAD_BYTES: undefined,
            ...overrides,
        },
        stdio: ["ignore", "ignore", "pipe"],
    });
    const lines = createInterface({ input: child.stderr });
    const exited = once(child, "close");
    const timer = setTimeout(() => child.kill(), 10000);
    try {
        for await (const line of lines) {
            const match = /^Listening on (127\.0\.0\.1:\d+)$/.exec(line);
            if (match) {
                lines.on("line", onLog ?? ((line) => process.stderr.write(line + "\n")));
                return {
                    url: "http://" + match[1],
                    directory,
                    async stop() {
                        child.kill("SIGTERM");
                        await exited;
                    },
                };
            }
            process.stderr.write(line + "\n");
        }
        throw new Error("teledrop stopped before listening");
    } finally {
        clearTimeout(timer);
    }
}

export const test = base.extend({
    directory: async ({}, use) => {
        const path = await mkdtemp(join(tmpdir(), "teledrop-test-"));
        try {
            await use(path);
        } finally {
            await rm(path, { recursive: true, force: true });
        }
    },
    server: async ({ directory }, use) => {
        const server = await startServer(directory);
        try {
            await use(server);
        } finally {
            await server.stop();
        }
    },
    baseURL: async ({ server }, use) => use(server.url),
});
export { expect };

export async function login(page) {
    await page.goto("/login");
    await page.locator("#Username").fill(credentials.Username);
    await page.locator("#Password").fill(credentials.Password);
    await page.locator(".td-login button[type=submit]").click();
    await expect(page.locator("#upload-form")).toBeVisible();
}

export async function token(request, path = "/login") {
    const response = await request.get(path);
    const html = await response.text();
    const match = /name="__RequestVerificationToken" value="([^"]+)"/.exec(html);
    expect(match, "CSRF token in form").toBeTruthy();
    return match[1];
}

export async function dropId(request, slug) {
    const response = await request.get("/drops/" + slug);
    const match = /name="DropId" value="([^"]+)"/.exec(await response.text());
    expect(match, "Drop ID in owner form").toBeTruthy();
    return match[1];
}

export async function loginHttp(request) {
    const csrf = await token(request);
    const response = await request.post("/login", {
        form: { ...credentials, __RequestVerificationToken: csrf },
        maxRedirects: 0,
    });
    expect(response.status()).toBe(302);
    return token(request, "/");
}

export async function upload(request, file = {}, description = "") {
    const response = await request.post("/api/upload", {
        headers: apiHeaders,
        multipart: {
            file: { name: "sample.txt", mimeType: "text/plain", buffer: Buffer.from("0123456789"), ...file },
            description,
        },
    });
    expect(response.status()).toBe(200);
    return response.json();
}
