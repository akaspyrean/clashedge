// src/composables/useToast.ts - 全局轻量提示队列（替代 Element Plus Message / Notification）。
//
// 单例队列由 CeToast 渲染，任何模块都可调用 toast.*。每条提示自动消失，
// 也可手动关闭；错误提示使用 role="alert"，其余为 status。

import { reactive } from "vue";

export type ToastType = "success" | "error" | "info" | "warning";

export interface ToastItem {
  id: number;
  type: ToastType;
  message: string;
  title?: string;
}

export const toasts = reactive<ToastItem[]>([]);

let nextId = 1;

export function dismissToast(id: number): void {
  const index = toasts.findIndex((item) => item.id === id);
  if (index >= 0) toasts.splice(index, 1);
}

function push(
  type: ToastType,
  message: string,
  options: { title?: string; duration?: number } = {},
): number {
  const id = nextId++;
  toasts.push({ id, type, message, title: options.title });
  const duration = options.duration ?? 3000;
  if (duration > 0) window.setTimeout(() => dismissToast(id), duration);
  return id;
}

export const toast = {
  success: (message: string, options?: { title?: string; duration?: number }) =>
    push("success", message, options),
  error: (message: string, options?: { title?: string; duration?: number }) =>
    push("error", message, options),
  info: (message: string, options?: { title?: string; duration?: number }) =>
    push("info", message, options),
  warning: (message: string, options?: { title?: string; duration?: number }) =>
    push("warning", message, options),
  /** Notification-shaped entry point: { title, message, type, duration }. */
  notify(options: { title?: string; message: string; type?: ToastType; duration?: number }) {
    return push(options.type ?? "info", options.message, options);
  },
};
