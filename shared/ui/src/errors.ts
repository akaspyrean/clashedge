
import { t } from "@/i18n";

export function friendlyError(e: unknown): string {
  const raw = typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
  const lower = raw.toLowerCase();
  if (
    lower.includes("error sending request") ||
    lower.includes("timed out") ||
    lower.includes("timeout") ||
    lower.includes("connection refused") ||
    lower.includes("dns error") ||
    lower.includes("unreachable")
  ) {
    return t("errors.network");
  }
  if (
    lower.includes("bind") ||
    lower.includes("port") ||
    lower.includes("address already in use")
  ) {
    return t("errors.port_busy");
  }
  return raw;
}
