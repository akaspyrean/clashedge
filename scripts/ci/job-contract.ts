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

import type { LegacyFlags } from "./classify-changes.ts";

export const GATE_JOBS = [
  "changes",
  "root-hygiene",
  "lint-test",
  "ios-core",
  "ios-tauri",
  "desktop-cross",
  "mihomo-aar",
  "android-tauri",
  "mihomo-wrapper-build",
  "build",
] as const;

export type GateJob = (typeof GATE_JOBS)[number];

// `legacy === null` means the impact analysis is unavailable: every job is
// treated as required so a merge can only proceed when everything succeeded.
export function expectedJobs(legacy: LegacyFlags | null): Record<GateJob, boolean> {
  if (!legacy) {
    return Object.fromEntries(GATE_JOBS.map((job) => [job, true])) as Record<GateJob, boolean>;
  }
  const lint = legacy.ui || legacy.core || legacy.windows;
  return {
    changes: true,
    "root-hygiene": true,
    "lint-test": lint,
    "ios-core": legacy.core || legacy.ios,
    "ios-tauri": legacy.ios || legacy.ui || legacy.core,
    "desktop-cross": legacy.core || legacy.windows || legacy.ui,
    "mihomo-aar": legacy.android || legacy.vpn,
    "android-tauri": legacy.android || legacy.ui || legacy.core || legacy.vpn,
    "mihomo-wrapper-build": legacy.android,
    // `build` has no `if:` of its own: it runs exactly when lint-test runs.
    build: lint,
  };
}
