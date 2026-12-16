import { fileURLToPath, URL } from "node:url";
import { defineConfig } from "vitest/config";
import vue from "@vitejs/plugin-vue";

export default defineConfig({
  root: fileURLToPath(new URL("../../shared/ui", import.meta.url)),
  plugins: [vue()],
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("../../shared/ui/src", import.meta.url)),
    },
    dedupe: ["vue", "pinia", "vue-router", "vue-i18n"],
  },
  test: {
    environment: "jsdom",
    globals: true,
    include: ["src/**/*.spec.ts"],
    setupFiles: ["src/test/setup.ts"],
    css: false,
    testTimeout: 30_000,
    hookTimeout: 30_000,
    fsModuleCache: true,
    isolate: false,
    pool: "vmThreads",
  },
});