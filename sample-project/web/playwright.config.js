// Browser tests for Tiny Notes. Uses the Google Chrome already installed on
// this Mac (no browser download) and starts the app on a test port.
import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "e2e",
  workers: 1,
  use: { baseURL: "http://localhost:4199", channel: "chrome", trace: "retain-on-failure", screenshot: "only-on-failure" },
  webServer: { command: "node server.js", url: "http://localhost:4199", env: { PORT: "4199" }, reuseExistingServer: false },
});
