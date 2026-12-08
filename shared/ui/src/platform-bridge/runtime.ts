// shared/ui/src/platform-bridge/runtime.ts
// T09: 共享运行时 — 所有平台使用同一份 invoke/能力声明契约。
// 当前 Windows 实现直接代理 @tauri-apps/api；未来 Android/macOS/Linux
// 通过同一接口注入各自后端，不修改页面源码。
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn, type Event } from "@tauri-apps/api/event";

export type { UnlistenFn, Event };

/** 平台命令调用。Windows 直接走 Tauri invoke；其他平台复用同一签名。 */
export async function platformInvoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(command, args);
}

/** 平台事件订阅。 */
export function platformListen<T>(event: string, handler: (event: Event<T>) => void): Promise<UnlistenFn> {
  return listen<T>(event, handler);
}

/** 当前运行时标识。 */
export function currentPlatform(): "windows" | "android" | "macos" | "linux" | "unknown" {
  const ua = navigator.userAgent.toLowerCase();
  if (/android/.test(ua)) return "android";
  if (/windows/.test(ua)) return "windows";
  if (/macintosh|mac os x/.test(ua)) return "macos";
  if (/linux/.test(ua)) return "linux";
  return "unknown";
}

/** 平台是否已就绪（Tauri 注入的 __TAURI__ 存在）。 */
export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI__" in window;
}

export { invoke, listen };
