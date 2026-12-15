
import { toast } from "@/composables/useToast";
import { useI18n } from "vue-i18n";
import { friendlyError } from "@/errors";

export function useNotify() {
  const { t } = useI18n();
  return {
    ok(message?: string) {
      toast.success(message ?? t("common.success"));
    },
    fail(e: unknown, prefix?: string) {
      const text = friendlyError(e);
      toast.error(prefix ? `${prefix}${text}` : text);
    },
    error(message: string) {
      toast.error(message);
    },
    info(message: string) {
      toast.info(message);
    },
  };
}
