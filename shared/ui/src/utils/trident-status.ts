export type TridentState = "stopped" | "rule" | "global" | "direct" | "error";

function modeState(mode: string): TridentState {
  return mode === "global" || mode === "direct" ? mode : "rule";
}

export function resolveTridentState(status: string, link: string, mode: string): TridentState {
  if (status.startsWith("error:") || status.startsWith("degraded:")) return "error";
  if (status === "stopped") return "stopped";
  if (status === "starting" || status === "stopping" || status.startsWith("recovering:")) {
    return modeState(mode);
  }
  if (status === "running") {
    if (link === "degraded") return "error";
    return modeState(mode);
  }
  return "stopped";
}
