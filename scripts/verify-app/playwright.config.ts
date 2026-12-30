import { defineConfig } from "@playwright/test";

// Checks the real app. The root config tests the pages in a browser instead.
export default defineConfig({
  testDir: ".",
  outputDir: "../../src-tauri/target/verify/test-results",
  // The checks share the keyboard and one copy of the app.
  workers: 1,
  reporter: "list",
  forbidOnly: !!process.env.CI,
  timeout: 180_000,
});
