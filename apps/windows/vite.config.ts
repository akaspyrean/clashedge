import { fileURLToPath, URL } from "node:url";
import { defineConfig } from "vite";
import vue from "@vitejs/plugin-vue";

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST;

export default defineConfig(async () => ({
  root: "../../shared/ui",
  plugins: [vue()],

  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    headers: {
      "Content-Security-Policy":
        "default-src 'self'; script-src 'self' 'unsafe-inline' http://localhost:1420; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self' ws://localhost:1420 http://localhost:1420; object-src 'none'; base-uri 'self'; frame-src 'none'",
    },
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
  resolve: {
    alias: {
      // 注意：不要用 `new URL(...).pathname` —— 含空格路径会被 URL 编码成 %20。
      "@": fileURLToPath(new URL("../../shared/ui/src", import.meta.url)),
    },
  },
  build: {
    outDir: fileURLToPath(new URL("./dist", import.meta.url)),
    emptyOutDir: true,
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            {
              name: "element-plus",
              test: /node_modules[\\/]element-plus[\\/]/,
              priority: 2,
            },
            {
              name: "vue-vendor",
              test: /node_modules[\\/](@vue|vue|vue-router|vue-i18n|pinia)[\\/]/,
              priority: 1,
            },
          ],
        },
      },
    },
  },
}));
