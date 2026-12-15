
import { reactive } from "vue";
import { useI18n } from "vue-i18n";

export interface ConfirmOptions {
  title?: string;
  type?: "warning" | "info" | "error";
  confirmText?: string;
  cancelText?: string;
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

export const confirmState = reactive<{ current: ConfirmRequest | null }>({ current: null });

export function settleConfirm(value: boolean): void {
  const current = confirmState.current;
  confirmState.current = null;
  current?.resolve(value);
}

export function useConfirm() {
  const { t } = useI18n();
  return function confirm(message: string, options: ConfirmOptions = {}): Promise<boolean> {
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
