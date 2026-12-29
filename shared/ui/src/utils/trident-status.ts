export type TridentState = "stopped" | "rule" | "global" | "direct" | "error";

export interface TakeoverState {
  systemProxyRequired: boolean;
  systemProxyActive: boolean | null | undefined;
  tunRequired: boolean;
  tunActive: boolean | null | undefined;
}

function modeState(mode: string): TridentState {
  return mode === "global" || mode === "direct" ? mode : "rule";
}

export function resolveTridentState(
  status: string,
  link: string,
  mode: string,
  takeover?: TakeoverState,
): TridentState {
  if (status.startsWith("error:") || status.startsWith("degraded:")) return "error";
  if (status === "stopped") {
    return takeover && (takeover.systemProxyActive || takeover.tunActive) ? "error" : "stopped";
  }
  if (status === "starting") return "stopped";
  if (status.startsWith("recovering:")) return "error";
  if (status === "stopping") {
    return takeover && (takeover.systemProxyActive || takeover.tunActive)
      ? modeState(mode)
      : "stopped";
  }
  if (status === "running") {
    if (link === "degraded") return "error";
    if (
      takeover &&
      ((takeover.systemProxyRequired && takeover.systemProxyActive !== true) ||
        (takeover.tunRequired && takeover.tunActive !== true))
    ) {
      return "error";
    }
    if (
      takeover &&
      !takeover.systemProxyActive &&
      !takeover.tunActive
    ) {
      return "stopped";
    }
    return modeState(mode);
  }
  return "stopped";
}
