// Job contract for validate-merge.
//
// Every job listed in the workflow's `needs` must appear here with the exact
// condition that decides whether skipping it is legitimate. The gate never
// trusts a `skipped` conclusion by itself: a skip is accepted only when this
// contract says the job was not required for the classified change.
//
// Keep this table in lockstep with the `if:` expressions in
// .github/workflows/auto-validate-clashedge.yml. The unit tests encode the
// historical PR #258 / #260 failures as mandatory-failure cases.

export const GATE_JOBS = [
  "changes",
  "repo-basics",
  "quality-ui",
  "quality-rust",
  "quality-windows",
  "dependency-policy",
  "ci-contract",
  "ios-core",
  "ios-tauri",
  "desktop-cross",
  "mihomo-aar",
  "android-compile",
  "android-product",
] as const;

export type GateJob = (typeof GATE_JOBS)[number];

// `impact === null` means the impact analysis is unavailable: every job is
// treated as required so a merge can only proceed when everything succeeded.
export function expectedJobs(impact: Record<string, boolean> | null, event: string): Record<GateJob, boolean> {
  if (!impact) {
    return Object.fromEntries(GATE_JOBS.map((job) => [job, true])) as Record<GateJob, boolean>;
  }
  const yes = (...keys: string[]): boolean => keys.some((key) => impact[key] === true);
  void event; // pr-title is folded into the `changes` job, so no job is event-gated.
  return {
    changes: true,
    "repo-basics": true,
    "quality-ui": yes("ui"),
    "quality-rust": yes("rust"),
    "quality-windows": yes("windows"),
    "dependency-policy": yes("rust", "ui"),
    "ci-contract": yes("ci"),
    // The Linux cross-check is redundant when the real macOS iOS build runs.
    "ios-core": yes("ios_core") && !yes("ios_build"),
    "ios-tauri": yes("ios_build"),
    "desktop-cross": yes("macos", "linux"),
    "mihomo-aar": yes("android_product"),
    // The compile-only Android job is redundant when the real product build
    // (which must include the Mihomo AAR) runs.
    "android-compile": yes("android") && !yes("android_product"),
    "android-product": yes("android_product"),
  };
}
