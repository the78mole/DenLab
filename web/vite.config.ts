import { defineConfig } from "vitest/config";

export default defineConfig({
  // Relative addresses, so that the built UI works under any path.
  base: "./",
  test: {
    environment: "jsdom",
    include: ["tests/**/*.test.ts"],
    coverage: {
      provider: "v8",
      include: ["src/**/*.ts"],
      reporter: ["text", "html", "json-summary"],
      reportsDirectory: "../reports/coverage-web",
    },
  },
});
