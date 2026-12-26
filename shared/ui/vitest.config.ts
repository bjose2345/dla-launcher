import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    env: {
      TZ: "UTC",
    },
    // The on-disk module cache keeps a test's `import.meta.glob` list across
    // runs, so a test that reads every style sheet would miss new files.
    fsModuleCache: false,
    include: ["src/**/*.test.{ts,tsx}"],
    setupFiles: ["./src/test/setup.ts"],
    // A screen test takes up to a second here and ten times that on a busy
    // machine. It is longer than one wait (src/test/patience.ts), so a wait that
    // fails still says what was missing.
    testTimeout: 30_000,
    environmentOptions: {
      jsdom: {
        url: "http://localhost/",
      },
    },
  },
});
