import { fileURLToPath, URL } from "node:url";
import { defineConfig } from "vitest/config";
import vue from "@vitejs/plugin-vue";

// Vitest 配置（与 vite.config.ts 共享 alias / Vue 插件）。
// 单独一份配置而非 merge vite.config.ts：后者包含 Tauri dev server 相关设置
// （端口、CSP、watch 忽略 src-tauri），对单元测试无意义且会干扰 jsdom 环境。
export default defineConfig({
  root: fileURLToPath(new URL("../../shared/ui", import.meta.url)),
  plugins: [vue()],
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("../../shared/ui/src", import.meta.url)),
    },
    // pnpm keeps one physical copy per store entry, but a workspace package can
    // still resolve a second instance through its own symlink. Vue must exist
    // exactly once or render helpers (resolveComponent / inject) break.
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
    // 满载并行时重型视图的按需转换可能超出默认 5s（历史 flaky：Settings 两个 spec）。
    testTimeout: 30_000,
    hookTimeout: 30_000,
    // transform 结果跨运行持久化（vitest 官方提示）：全量跑的 transform 占比 ~36%。
    fsModuleCache: true,
    // CI/CD 提速（任务目标）：vitest 官方实测 `isolate: false` 复用 worker，
    // 消除每文件 jsdom 环境创建（原 30 workers × ~2.4s ≈ 70s 开销）。
    // 测试均为独立 spec 文件，不依赖文件间隔离；若未来出现状态污染再按需打开。
    isolate: false,
    pool: "vmThreads",
  },
});