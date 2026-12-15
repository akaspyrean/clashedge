
import { useI18n } from "vue-i18n";
import { useConfigStore } from "@/stores/config";
import { useAction } from "./useAction";
import { useNotify } from "./useNotify";

export function useSettingsSave() {
  const { t } = useI18n();
  const config = useConfigStore();
  const notify = useNotify();
  const { busy, run } = useAction();

  async function save() {
    if (config.degraded) {
      notify.fail(t("settings.degraded_save_blocked"));
      return;
    }
    await run(() => config.save(), { success: true });
  }

  return { saving: busy, save };
}
