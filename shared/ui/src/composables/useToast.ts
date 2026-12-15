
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
  notify(options: { title?: string; message: string; type?: ToastType; duration?: number }) {
    return push(options.type ?? "info", options.message, options);
  },
};
