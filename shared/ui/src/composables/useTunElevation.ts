
import { useI18n } from "vue-i18n";
import { proxyApi } from "@/api/proxy";
import { useConfirm } from "./useConfirm";
import { useNotify } from "./useNotify";

export function isTunElevationError(e: unknown): boolean {
  return String(e).includes("管理员权限");
}

export function useTunElevation() {
  const { t } = useI18n();
  const confirm = useConfirm();
  const notify = useNotify();

  async function handleError(e: unknown): Promise<boolean> {
    if (!isTunElevationError(e)) return false;
    const ok = await confirm(t("tun.elevation_body"), {
      title: t("tun.elevation_title"),
      confirmText: t("tun.elevation_confirm"),
      cancelText: t("common.cancel"),
    });
    if (!ok) return true;
    try {
      await proxyApi.relaunchForTun();
    } catch (err) {
      notify.fail(err);
    }
    return true;
  }

  return { handleError };
}
