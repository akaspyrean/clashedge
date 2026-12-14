// src/composables/useConfirm.ts - 二次确认对话框（Promise<boolean>）。
//
// 自研实现（不依赖 Element Plus MessageBox）：保持原 API 不变，由 App.vue
// 中的 CeConfirmDialog 渲染。全局同一时刻只允许一个确认框。

import { reactive } from "vue";
import { useI18n } from "vue-i18n";

export interface ConfirmOptions {
  title?: string;
  type?: "warning" | "info" | "error";
  confirmText?: string;
  cancelText?: string;
  /** 危险操作：确认按钮用危险红，且默认焦点放在「取消」上，防止回车误删。 */
  danger?: boolean;
}

export interface ConfirmRequest {
  message: string;
  title: string;
  type: "warning" | "info" | "error";
  confirmText: string;
  cancelText: string;
  danger: boolean;
  resolve: (value: boolean) => void;
}

/** 全局单例状态：由 CeConfirmDialog 渲染。 */
export const confirmState = reactive<{ current: ConfirmRequest | null }>({ current: null });

/** 关闭当前对话框并兑现其 Promise（由组件调用）。 */
export function settleConfirm(value: boolean): void {
  const current = confirmState.current;
  confirmState.current = null;
  current?.resolve(value);
}

export function useConfirm() {
  const { t } = useI18n();
  /** 用户确认返回 true，取消 / 关闭返回 false；永不抛出。 */
  return function confirm(message: string, options: ConfirmOptions = {}): Promise<boolean> {
    // 旧的确认框按取消处理，避免其 Promise 永久悬挂。
    settleConfirm(false);
    return new Promise<boolean>((resolve) => {
      confirmState.current = {
        message,
        title: options.title ?? t("common.confirm"),
        type: options.type ?? "warning",
        confirmText: options.confirmText ?? t("common.confirm"),
        cancelText: options.cancelText ?? t("common.cancel"),
        danger: options.danger ?? false,
        resolve,
      };
    });
  };
}
