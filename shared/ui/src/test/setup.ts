// src/test/setup.ts - vitest 全局 setup：仅存根浏览器 API，不存根 Tauri API（测试文件自行 mock）。
import { vi } from "vitest";

// 浏览器 API 存根
vi.stubGlobal("matchMedia", (query: string) => ({
  matches: false,
  media: query,
  onchange: null,
  addListener: () => {},
  removeListener: () => {},
  addEventListener: () => {},
  removeEventListener: () => {},
  dispatchEvent: () => false,
}));
vi.stubGlobal(
  "ResizeObserver",
  class {
    observe() {}
    unobserve() {}
    disconnect() {}
  },
);
