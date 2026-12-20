import { defineConfig } from "@playwright/test";

export default defineConfig({
    testDir: "./tests",
    use: { browserName: "chromium", locale: "ko-KR", headless: true },
    workers: 3,
    timeout: 30_000,
    reporter: "list",
});
