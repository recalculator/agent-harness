import { defineConfig } from "@playwright/test";

// UI tests run the web-rendered interface against the labeled development
// preview backend (src/preview). They do NOT exercise Tauri, the native folder
// picker, process management, or the packaged app; see IMPLEMENTATION_STATUS.md.
export default defineConfig({
  testDir: "e2e",
  workers: 1,
  timeout: 30_000,
  use: { baseURL: "http://localhost:1430", trace: "retain-on-failure", screenshot: "only-on-failure", viewport: { width: 1360, height: 860 }, channel: process.env.PW_CHANNEL ?? "chrome" },
  webServer: { command: "npx vite --port 1430 --strictPort", url: "http://localhost:1430", reuseExistingServer: false, timeout: 60_000 },
});
