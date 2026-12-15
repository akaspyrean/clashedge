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
    // element-plus.ts 引入各组件的 .css：让 vite 处理（否则 node 直接 import 报 Unknown file extension）。
    server: { deps: { inline: ["element-plus"] } },
    css: false,
    testTimeout: 30_000,
    hookTimeout: 30_000,
    fsModuleCache: true,
    isolate: false,
    pool: "vmThreads",
  },
});