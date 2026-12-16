import { test } from "node:test";
import assert from "node:assert/strict";
import { evaluateGate } from "./validate-gate.ts";
import { GATE_JOBS, expectedJobs } from "./job-contract.ts";
import type { Classification, LegacyFlags } from "./classify-changes.ts";

const NO_LEGACY: LegacyFlags = { ui: false, core: false, android: false, vpn: false, ios: false, windows: false };

function classification(legacy: Partial<LegacyFlags> = {}, full = false): Classification {
  const merged: LegacyFlags = { ...NO_LEGACY, ...legacy };
  const impact: Record<string, boolean> = {
    basic: true,
    docs: false,
    ui: merged.ui,
    rust: merged.core,
    windows: merged.windows,
    macos: merged.windows,
    linux: merged.windows,
    android: merged.android || merged.vpn,
    android_product: merged.android || merged.vpn,
    ios: merged.ios || merged.core,
    ios_core: merged.core,
    go: merged.android,
    mihomo: merged.android,
    packaging: false,
    release_contract: false,
  };
  if (full) {
    for (const key of Object.keys(impact)) impact[key] = true;
  }
  return {
    schema: 1,
    event: "pull_request",
    base: "base",
    head: "head",
    docs_only: Object.keys(legacy).length === 0 && !full,
    full,
    scopes: [],
    impact,
    legacy: merged,
    stats: { files: 0, unknown: 0 },
  };
}

function results(overrides: Record<string, string> = {}): Record<string, { result: string }> {
  const base: Record<string, { result: string }> = {};
  for (const job of GATE_JOBS) base[job] = { result: "success" };
  for (const [job, result] of Object.entries(overrides)) base[job] = { result };
  return base;
}

test("all required jobs succeeding passes", () => {
  const verdict = evaluateGate({ event: "pull_request", classification: classification({ core: true }), results: results() });
  assert.equal(verdict.ok, true);
});

test("regression #260: a cancelled platform job blocks the merge", () => {
  // The old required checks (lint-test, build) succeeded, desktop-cross(macos)
  // was cancelled, and the PR still merged.
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification({ ui: true, core: true, windows: true }),
    results: results({ "desktop-cross": "cancelled", "mihomo-aar": "skipped", "mihomo-wrapper-build": "skipped" }),
  });
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.some((failure) => failure.includes("desktop-cross")));
});

test("regression #258: failed platform jobs block the merge", () => {
  // lint-test and build succeeded; ios-tauri, desktop-cross(ubuntu) and
  // android-tauri failed; the PR merged because none of them was required.
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification({ core: true, windows: true }),
    results: results({ "ios-tauri": "failure", "desktop-cross": "failure", "android-tauri": "failure" }),
  });
  assert.equal(verdict.ok, false);
  for (const job of ["ios-tauri", "desktop-cross", "android-tauri"]) {
    assert.ok(verdict.failures.some((failure) => failure.includes(job)), job);
  }
});

test("documentation-only changes pass with every platform job skipped", () => {
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification(),
    results: results({
      "lint-test": "skipped",
      build: "skipped",
      "ios-core": "skipped",
      "ios-tauri": "skipped",
      "desktop-cross": "skipped",
      "mihomo-aar": "skipped",
      "android-tauri": "skipped",
      "mihomo-wrapper-build": "skipped",
    }),
  });
  assert.equal(verdict.ok, true);
});

test("a required job that was skipped fails", () => {
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification({ core: true }),
    results: results({ "ios-core": "skipped" }),
  });
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.some((failure) => failure.includes("ios-core")));
});

test("a skipped downstream job fails when its dependency failed", () => {
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification({ ui: true }),
    results: results({ "lint-test": "failure", build: "skipped" }),
  });
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.some((failure) => failure.includes("lint-test")));
  assert.ok(verdict.failures.some((failure) => failure.includes("build")));
});

test("a non-required job that ran and was cancelled still fails", () => {
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification(),
    results: results({ "desktop-cross": "cancelled" }),
  });
  assert.equal(verdict.ok, false);
});

test("a non-required job that ran and failed still fails", () => {
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification(),
    results: results({ "mihomo-aar": "failure" }),
  });
  assert.equal(verdict.ok, false);
});

test("without impact analysis every job is required", () => {
  const skipped = evaluateGate({
    event: "pull_request",
    classification: null,
    results: results({ "desktop-cross": "skipped" }),
  });
  assert.equal(skipped.ok, false);

  const allRan = evaluateGate({ event: "pull_request", classification: null, results: results() });
  assert.equal(allRan.ok, true);
});

test("an unexpected job in the needs graph fails the contract", () => {
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification(),
    results: { ...results(), "surprise-job": { result: "success" } },
  });
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.some((failure) => failure.includes("surprise-job")));
});

test("a classification produced for another event fails", () => {
  const verdict = evaluateGate({ event: "merge_group", classification: classification(), results: results() });
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.some((failure) => failure.includes("event mismatch")));
});

test("the job contract only requires jobs that the classification needs", () => {
  const docs = expectedJobs(NO_LEGACY);
  assert.deepEqual(
    Object.entries(docs).filter(([, required]) => required).map(([job]) => job),
    ["changes", "root-hygiene"],
  );
  const core = expectedJobs({ ...NO_LEGACY, core: true });
  for (const job of ["lint-test", "ios-core", "ios-tauri", "desktop-cross", "android-tauri", "build"]) {
    assert.equal(core[job], true, job);
  }
  assert.equal(core["mihomo-aar"], false);
  const android = expectedJobs({ ...NO_LEGACY, android: true });
  assert.equal(android["mihomo-aar"], true);
  assert.equal(android["mihomo-wrapper-build"], true);
});
