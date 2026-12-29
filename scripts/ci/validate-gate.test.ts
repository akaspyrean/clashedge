import { test } from "node:test";
import assert from "node:assert/strict";
import { evaluateGate } from "./validate-gate.ts";
import { GATE_JOBS, expectedJobs } from "./job-contract.ts";
import type { Classification } from "./classify-changes.ts";

function classification(impact: Record<string, boolean> = {}, full = false): Classification {
  const merged: Record<string, boolean> = {
    basic: true,
    docs: false,
    ci: false,
    ui: false,
    rust: false,
    windows: false,
    windows_native: false,
    macos: false,
    linux: false,
    android: false,
    android_product: false,
    ios_core: false,
    ios_build: false,
    go: false,
    mihomo: false,
    packaging: false,
    release_contract: false,
    ...impact,
  };
  if (full) {
    for (const key of Object.keys(merged)) merged[key] = true;
  }
  return {
    schema: 1,
    event: "pull_request",
    base: "base",
    head: "head",
    docs_only: Object.keys(impact).length === 0 && !full,
    full,
    scopes: [],
    impact: merged,
    legacy: { ui: false, core: false, android: false, vpn: false, ios: false, windows: false },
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
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification({ rust: true }),
    results: results(),
  });
  assert.equal(verdict.ok, true);
});

test("regression #260: a cancelled platform job blocks the merge", () => {
  // The old required checks (lint-test, build) succeeded, desktop-cross(macos)
  // was cancelled, and the PR still merged.
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification({ ui: true, rust: true, windows: true, macos: true, linux: true }),
    results: results({ "desktop-cross": "cancelled" }),
  });
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.some((failure) => failure.includes("desktop-cross")));
});

test("regression #258: failed platform jobs block the merge", () => {
  // lint-test and build succeeded; ios-tauri, desktop-cross(ubuntu) and the
  // Android job failed; the PR merged because none of them was required.
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification({ rust: true, windows: true, macos: true, linux: true, android: true }),
    results: results({ "ios-tauri": "failure", "desktop-cross": "failure", "android-compile": "failure" }),
  });
  assert.equal(verdict.ok, false);
  for (const job of ["ios-tauri", "desktop-cross", "android-compile"]) {
    assert.ok(verdict.failures.some((failure) => failure.includes(job)), job);
  }
});

test("documentation-only changes pass with every platform job skipped", () => {
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification(),
    results: results({
      "quality-ui": "skipped",
      "quality-rust": "skipped",
      "quality-windows": "skipped",
      "dependency-policy": "skipped",
      "ci-contract": "skipped",
      "ios-core": "skipped",
      "ios-tauri": "skipped",
      "desktop-cross": "skipped",
      "mihomo-aar": "skipped",
      "android-compile": "skipped",
      "android-product": "skipped",
    }),
  });
  assert.equal(verdict.ok, true);
});

test("a required job that was skipped fails", () => {
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification({ rust: true, ios_core: true }),
    results: results({ "ios-core": "skipped" }),
  });
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.some((failure) => failure.includes("ios-core")));
});

test("a skipped downstream job fails when its dependency failed", () => {
  const verdict = evaluateGate({
    event: "pull_request",
    classification: classification({ ui: true }),
    results: results({ "quality-ui": "failure", "quality-rust": "skipped" }),
  });
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.some((failure) => failure.includes("quality-ui")));
});

test("a non-required job that ran and was cancelled still fails", () => {
  const verdict = evaluateGate({ event: "pull_request", classification: classification(), results: results({ "desktop-cross": "cancelled" }) });
  assert.equal(verdict.ok, false);
});

test("a non-required job that ran and failed still fails", () => {
  const verdict = evaluateGate({ event: "pull_request", classification: classification(), results: results({ "mihomo-aar": "failure" }) });
  assert.equal(verdict.ok, false);
});

test("without impact analysis every job is required", () => {
  const skipped = evaluateGate({ event: "pull_request", classification: null, results: results({ "desktop-cross": "skipped" }) });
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
  const docs = expectedJobs(classification().impact, "pull_request");
  assert.deepEqual(
    Object.entries(docs).filter(([, required]) => required).map(([job]) => job),
    ["changes", "repo-basics"],
  );

  const core = expectedJobs(classification({ rust: true, ios_core: true, android: true, windows: true, macos: true, linux: true }).impact, "pull_request");
  for (const job of ["quality-rust", "quality-windows", "desktop-cross", "android-compile"]) {
    assert.equal(core[job], true, job);
  }
  assert.equal(core["android-product"], false);
  // ios-core is covered by the real iOS build only when that build runs.
  assert.equal(core["ios-core"], true);
  assert.equal(core["ios-tauri"], false);

  const deps = expectedJobs(classification({ rust: true, ios_core: true, ios_build: true, android_product: true }).impact, "pull_request");
  assert.equal(deps["ios-core"], false);
  assert.equal(deps["ios-tauri"], true);
  assert.equal(deps["mihomo-aar"], true);
  assert.equal(deps["android-compile"], false);
  assert.equal(deps["android-product"], true);

  const releaseContract = expectedJobs(classification({ release_contract: true }).impact, "pull_request");
  assert.equal(releaseContract["ci-contract"], true);
});
