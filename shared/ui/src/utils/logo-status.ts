export type LogoStatus = "stopped" | "rule" | "global" | "direct" | "degraded" | "error";

export function resolveLogoStatus(status: string, link: string, mode: string): LogoStatus {
  if (status.startsWith("error:")) return "error";
  if (status === "stopped" || status === "stopping") return "stopped";
  if (status === "starting" || status.startsWith("recovering:")) {
    if (mode === "global" || mode === "direct") return mode;
    return "rule";
  }
  if (status.startsWith("degraded:") || link === "degraded") return "degraded";
  if (status === "running") {
    if (mode === "global" || mode === "direct") return mode;
    return "rule";
  }
  return "stopped";
}
