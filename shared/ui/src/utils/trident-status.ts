export type TridentState = "stopped" | "rule" | "global" | "direct" | "error";

export function resolveTridentState(status: string, link: string, mode: string): TridentState {
  if (status.startsWith("error:") || status.startsWith("degraded:")) return "error";
  if (status === "stopped" || status === "stopping") return "stopped";
  if (status === "starting" || status.startsWith("recovering:")) {
    return mode === "global" || mode === "direct" ? mode : "rule";
  }
  if (status === "running") {
    if (link === "degraded") return "error";
    return mode === "global" || mode === "direct" ? mode : "rule";
  }
  return "stopped";
}
