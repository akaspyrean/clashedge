import { test } from "node:test";
import assert from "node:assert/strict";
import { classify, legacyForPath, parseNameStatusZ, resolveRange, scopesForPath } from "./classify-changes.ts";
import type { ChangedFile, LegacyFlags } from "./classify-changes.ts";

const changed = (path: string, status = "M"): ChangedFile => ({ status, paths: [path] });

const classifyPaths = (paths: string[], forcedFull = false) =>
  classify({ event: "pull_request", base: "base", head: "head", files: paths.map((path) => changed(path)), forcedFull });

const NO_LEGACY: LegacyFlags = { ui: false, core: false, android: false, vpn: false, ios: false, windows: false };

test("documentation-only change runs no code checks", () => {
  const result = classifyPaths(["docs/ci.md", "README.md", ".github/ISSUE_TEMPLATE/bug_report.yml"]);
  assert.equal(result.docs_only, true);
  assert.equal(result.full, false);
  assert.deepEqual(result.legacy, NO_LEGACY);
});

test("a markdown file next to platform code is not documentation-only", () => {
  const result = classifyPaths(["apps/client/ios/README.md"]);
  assert.equal(result.docs_only, false);
  assert.equal(result.legacy.ios, true);
});

test("brand asset change is classified as UI work, not as every platform", () => {
  const result = classifyPaths(["design/tokens.json"]);
  assert.equal(result.legacy.ui, true);
  assert.equal(result.impact.ui, true);
  assert.deepEqual(scopesForPath("design/tokens.json").sort(), ["brand", "generated", "ui"]);
});

test("frontend change triggers the UI checks", () => {
  const result = classifyPaths(["shared/ui/src/views/Home.vue"]);
  assert.equal(result.legacy.ui, true);
  assert.equal(result.impact.ui, true);
  assert.equal(result.docs_only, false);
});

test("public Rust core affects every Rust platform", () => {
  const result = classifyPaths(["crates/clashedge-core/src/lib.rs"]);
  assert.equal(result.legacy.core, true);
  assert.equal(result.impact.rust, true);
  assert.equal(result.impact.ios_core, true);
  // A core-only change cross-checks the iOS target on Linux; the full macOS
  // app build is reserved for iOS/shell/VPN/Mihomo and dependency changes.
  assert.equal(result.impact.ios_build, false);
  assert.equal(result.impact.android, true);
  assert.equal(result.impact.windows, true);
});

test("launcher change is Windows work even though the old windows filter missed it", () => {
  const result = classifyPaths(["crates/clashedge-launcher/src/lib.rs"]);
  assert.equal(result.legacy.core, true);
  assert.equal(result.legacy.windows, false);
  assert.equal(result.impact.windows, true);
});

test("mihomo wrapper change requires the real Android product build", () => {
  const result = classifyPaths(["packaging/android/mihomo-wrapper/wrapper.go"]);
  assert.equal(result.legacy.android, true);
  assert.equal(result.legacy.windows, true);
  assert.equal(result.legacy.core, false);
  assert.equal(result.impact.android_product, true);
  assert.equal(result.impact.go, true);
  assert.equal(result.impact.mihomo, true);
});

test("iOS app change is iOS work, not desktop UI work", () => {
  const result = classifyPaths(["apps/client/ios/PacketTunnel/PacketTunnel.swift"]);
  assert.equal(result.legacy.ios, true);
  assert.equal(result.legacy.ui, false);
  assert.equal(result.impact.ios_build, true);
});

test("lockfile changes fan out to their consumers", () => {
  const cargo = classifyPaths(["Cargo.lock"]);
  assert.equal(cargo.legacy.core, true);
  assert.equal(cargo.impact.rust, true);
  assert.equal(cargo.impact.ios_core, true);
  assert.equal(cargo.impact.ios_build, true);
  assert.equal(cargo.impact.android, true);

  const pnpm = classifyPaths(["pnpm-lock.yaml"]);
  assert.equal(pnpm.legacy.ui, true);
  assert.equal(pnpm.impact.ui, true);
});

test("a change to this workflow itself forces full validation", () => {
  const result = classifyPaths([".github/workflows/auto-validate-clashedge.yml"]);
  assert.equal(result.full, true);
  assert.equal(result.impact.ui, true);
  assert.equal(result.impact.ios_build, true);
  assert.equal(result.impact.android, true);
  assert.equal(result.impact.packaging, true);
});

test("an unknown path forces full validation instead of being ignored", () => {
  const result = classifyPaths(["mystery/new-format.bin"]);
  assert.equal(result.full, true);
  assert.equal(result.stats.unknown, 1);
  assert.equal(result.impact.rust, true);
  assert.equal(result.impact.ui, true);
});

test("mixed documentation and code is not documentation-only", () => {
  const result = classifyPaths(["docs/ci.md", "crates/clashedge-core/src/lib.rs"]);
  assert.equal(result.docs_only, false);
});

test("verified post-merge evidence skips every job", () => {
  const result = classify({
    event: "push",
    base: "base",
    head: "head",
    files: [changed("crates/clashedge-core/src/lib.rs")],
    assumeValidated: true,
  });
  assert.equal(result.reused, true);
  assert.equal(result.full, false);
  assert.equal(result.impact.rust, false);
  assert.equal(result.impact.ios_build, false);
  assert.equal(result.impact.packaging, false);
});

test("a rename unions the old and new paths", () => {
  const result = classify({
    event: "pull_request",
    base: "base",
    head: "head",
    files: [{ status: "R100", paths: ["packaging/android/old.kt", "docs/old.md"] }],
  });
  assert.equal(result.docs_only, false);
  assert.equal(result.legacy.android, true);
  assert.equal(result.impact.android_product, true);
  assert.deepEqual(result.scopes.includes("docs"), true);
});

test("packaging and scripts are split per platform, never one bucket", () => {
  const windows = scopesForPath("packaging/windows/portable/App/x.yaml");
  assert.deepEqual(windows, ["windows-package"]);
  const android = scopesForPath("packaging/android/x.kt");
  assert.deepEqual(android, ["android"]);
  const ios = scopesForPath("packaging/ios/build.sh");
  assert.deepEqual(ios, ["ios"]);
  const scriptWindows = scopesForPath("scripts/windows/stage-dev-sidecar.ts");
  assert.deepEqual(scriptWindows, ["windows-package"]);
  const scriptIos = scopesForPath("scripts/ios/inject_packet_tunnel.py");
  assert.deepEqual(scriptIos, ["ios"]);
});

test("release asset naming changes trigger the release contract checks", () => {
  for (const path of ["packaging/release-assets.json", "scripts/release/asset-name.ts"]) {
    const result = classifyPaths([path]);
    assert.equal(result.full, false, path);
    assert.equal(result.stats.unknown, 0, path);
    assert.equal(result.impact.rust, true, path);
    assert.equal(result.impact.release_contract, true, path);
    assert.equal(result.impact.packaging, true, path);
    assert.equal(result.impact.ui, false, path);
  }
});

test("release asset gate changes trigger the release contract checks", () => {
  for (const path of ["scripts/ci/check-release-assets.ts", "scripts/ci/release-assets.test.ts"]) {
    const result = classifyPaths([path]);
    assert.equal(result.full, true, path);
    assert.equal(result.stats.unknown, 0, path);
    assert.ok(result.scopes.includes("release-assets"), path);
    assert.equal(result.impact.ci, true, path);
    assert.equal(result.impact.release_contract, true, path);
  }
});

test("legacy flags reproduce the previous dorny/paths-filter semantics", () => {
  const table: Array<[string, LegacyFlags]> = [
    ["README.md", NO_LEGACY],
    ["apps/client/package.json", { ...NO_LEGACY, ui: true, windows: true }],
    ["apps/client/ios/App.swift", { ...NO_LEGACY, ios: true, windows: true }],
    ["packaging/ios/x.sh", { ...NO_LEGACY, ios: true, windows: true }],
    ["scripts/ios/x.py", { ...NO_LEGACY, ui: true, ios: true }],
    ["crates/tauri-plugin-vpn/src/lib.rs", { ...NO_LEGACY, core: true, vpn: true }],
    ["Cargo.toml", { ...NO_LEGACY, core: true }],
    [".github/workflows/x.yml", { ...NO_LEGACY, ui: true }],
    ["design/tokens.json", { ...NO_LEGACY, ui: true }],
    ["packaging/android/x", { ...NO_LEGACY, android: true, windows: true }],
  ];
  for (const [path, expected] of table) {
    assert.deepEqual(legacyForPath(path), expected, path);
  }
});

test("parseNameStatusZ handles modify, rename, copy and delete records", () => {
  const output = "M\0src/a.ts\0R100\0old/b.ts\0new/b.ts\0C75\0from/c.ts\0to/c.ts\0D\0gone.md\0";
  assert.deepEqual(parseNameStatusZ(output), [
    { status: "M", paths: ["src/a.ts"] },
    { status: "R100", paths: ["old/b.ts", "new/b.ts"] },
    { status: "C75", paths: ["from/c.ts", "to/c.ts"] },
    { status: "D", paths: ["gone.md"] },
  ]);
});

test("resolveRange selects the right diff for every event", () => {
  const pr = resolveRange("pull_request", { pull_request: { base: { sha: "base" }, head: { sha: "head" } } });
  assert.deepEqual(pr, { base: "base", head: "head", mode: "three-dot", full: false });

  const push = resolveRange("push", { before: "1111", after: "2222" });
  assert.deepEqual(push, { base: "1111", head: "2222", mode: "two-dot", full: false });

  const firstPush = resolveRange("push", { before: "0000000", after: "2222" });
  assert.equal(firstPush.full, true);

  const mergeGroup = resolveRange("merge_group", { merge_group: { base_sha: "base", head_sha: "head" } });
  assert.deepEqual(mergeGroup, { base: "base", head: "head", mode: "two-dot", full: false });

  assert.equal(resolveRange("schedule", {}).full, true);
  assert.equal(resolveRange("workflow_dispatch", {}).full, true);
});
