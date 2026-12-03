import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./test",
  workers: 1,
  timeout: 120_000,
  use: {
    baseURL: "http://127.0.0.1:8085/neogeo-rust/",
    launchOptions: {
      executablePath: process.env.CHROMIUM_EXECUTABLE || undefined,
      args: ["--autoplay-policy=user-gesture-required"],
    },
  },
  webServer: {
    command: "npm run serve",
    env: { PORT: "8085" },
    url: "http://127.0.0.1:8085/neogeo-rust/",
    reuseExistingServer: false,
  },
});
