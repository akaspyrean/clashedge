import { test } from "node:test";
import assert from "node:assert/strict";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  loadReleaseAssetConfig,
  loadReleaseAssetTemplates,
  releaseAssetName,
  resolveAndroidAbi,
  type AndroidAbiConfig,
} from "../release/asset-name.ts";
import {
  checkReleaseAssets,
  findHardcodedReleaseAssetNames,
  findMissingWorkflowAssetKinds,
  validateAndroidAbis,
  validateReleaseAssetTemplates,
} from "./check-release-assets.ts";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

test("release asset names follow the shared templates", () => {
  const version = "0.1.7-beta.6";
  const cases: Array<[string, string | undefined, string]> = [
    ["windows-portable", undefined, `ClashEdge-desktop-${version}-win64.zip`],
    ["macos-dmg", undefined, `ClashEdge-desktop-${version}-macos.dmg`],
    ["linux-appimage", undefined, `ClashEdge-desktop-${version}-linux.AppImage`],
    ["linux-deb", undefined, `ClashEdge-desktop-${version}-linux.deb`],
    ["android-apk", "arm64-v8a", `ClashEdge-android-${version}-arm64-v8a.apk`],
    ["android-apk-unsigned", "armeabi-v7a", `ClashEdge-android-${version}-armeabi-v7a-unsigned.apk`],
    ["android-aab", "arm64-v8a", `ClashEdge-android-${version}-arm64-v8a.aab`],
    ["android-aab-unsigned", "armeabi-v7a", `ClashEdge-android-${version}-armeabi-v7a-unsigned.aab`],
    ["ios-simulator", undefined, `ClashEdge-ios-${version}-simulator.zip`],
    ["ios-project", undefined, `ClashEdge-ios-${version}-project.zip`],
  ];
  for (const [kind, abi, expected] of cases) {
    assert.equal(releaseAssetName(kind, { version, abi }), expected, kind);
  }
});

test("release asset name rejects unknown kinds and incomplete placeholders", () => {
  assert.throws(() => releaseAssetName("unknown", { version: "1.0.0" }), /unknown/);
  assert.throws(() => releaseAssetName("android-apk", { version: "1.0.0" }), /unresolved placeholder/);
  assert.throws(
    () => releaseAssetName("android-apk", { version: "1.0.0", abi: "x86_64" }),
    /unknown release asset abi/,
  );
  assert.throws(() => releaseAssetName("windows-portable", { version: "../1.0.0" }), /invalid release asset version/);
});

test("release asset templates cover every product asset and use bare file names", () => {
  const templates = loadReleaseAssetTemplates();
  assert.deepEqual(validateReleaseAssetTemplates(templates), []);

  const broken = { ...templates, "windows-portable": "ClashEdge-desktop-win64.zip" };
  assert.ok(validateReleaseAssetTemplates(broken).some((problem) => problem.message.includes("windows-portable")));
  const missing = { ...templates };
  delete missing["ios-project"];
  assert.ok(validateReleaseAssetTemplates(missing).some((problem) => problem.message.includes("missing")));
  const unknownPlaceholder = { ...templates, "windows-portable": "ClashEdge-desktop-{version}-{flavor}.zip" };
  assert.ok(
    validateReleaseAssetTemplates(unknownPlaceholder).some((problem) => problem.message.includes("unknown placeholder")),
  );
  const duplicateVersion = { ...templates, "windows-portable": "ClashEdge-desktop-{version}-{version}.zip" };
  assert.ok(
    validateReleaseAssetTemplates(duplicateVersion).some((problem) => problem.message.includes("exactly once")),
  );
  const brokenPair = { ...templates, "android-apk-unsigned": "ClashEdge-android-{version}-{abi}.apk" };
  assert.ok(
    validateReleaseAssetTemplates(brokenPair).some((problem) => problem.message.includes("with -unsigned")),
  );
});

test("release asset config declares the supported Android ABIs and Gradle prefixes", () => {
  const config = loadReleaseAssetConfig();
  assert.deepEqual(config.androidAbis, [
    { abi: "arm64-v8a", gradleArtifactPrefix: "app-arm64-" },
    { abi: "armeabi-v7a", gradleArtifactPrefix: "app-arm-" },
  ]);
  assert.deepEqual(validateAndroidAbis(config.androidAbis), []);
  assert.equal(resolveAndroidAbi("app-arm64-release-unsigned.apk"), "arm64-v8a");
  assert.equal(resolveAndroidAbi("/tmp/out/app-arm-release-unsigned.aab"), "armeabi-v7a");
  assert.throws(() => resolveAndroidAbi("app-x86_64-release-unsigned.apk"), /unrecognized Android artifact/);

  const abi = (name: string, gradleArtifactPrefix: string): AndroidAbiConfig => ({
    abi: name,
    gradleArtifactPrefix,
  });
  assert.ok(validateAndroidAbis([]).some((problem) => problem.message.includes("at least one")));
  assert.ok(
    validateAndroidAbis([abi("arm64-v8a", "app-arm64-"), abi("arm64-v8a", "app-arm64-")]).some((problem) =>
      problem.message.includes("duplicate Android ABI"),
    ),
  );
  assert.ok(validateAndroidAbis([abi("../arm64", "app-arm64-")]).some((problem) => problem.message.includes("invalid")));
  assert.ok(
    validateAndroidAbis([abi("arm64-v8a-unsigned", "app-arm64-")]).some((problem) =>
      problem.message.includes("-unsigned"),
    ),
  );
  assert.ok(
    validateAndroidAbis([abi("arm64-v8a", "app-arm64-"), abi("armeabi-v7a", "app-arm64-v8a-")]).some((problem) =>
      problem.message.includes("must not overlap"),
    ),
  );
  assert.ok(
    validateAndroidAbis([abi("arm64-v8a", "../app-arm64-")]).some((problem) =>
      problem.message.includes("invalid Gradle artifact prefix"),
    ),
  );
});

test("release workflows never hardcode product asset names", () => {
  assert.deepEqual(findHardcodedReleaseAssetNames([{ file: "workflow.yml", content: "# ClashEdge-desktop-1.0.0-win64.zip" }]), []);
  const problems = findHardcodedReleaseAssetNames([
    { file: "workflow.yml", content: 'cp x "release/ClashEdge-desktop-${version}-win64.zip"' },
  ]);
  assert.equal(problems.length, 1);
  assert.equal(problems[0].line, 1);
});

test("every release asset kind is referenced by the release workflow", () => {
  assert.deepEqual(findMissingWorkflowAssetKinds("android-apk android-apk-unsigned", ["android-apk", "android-apk-unsigned"]), []);
  assert.deepEqual(findMissingWorkflowAssetKinds("android-apk-unsigned", ["android-apk", "android-apk-unsigned"]), []);
  assert.deepEqual(findMissingWorkflowAssetKinds("# ios-project\nios-simulator", ["ios-simulator", "ios-project"]), [
    "ios-project",
  ]);
});

test("repository release asset contract passes", () => {
  assert.deepEqual(checkReleaseAssets(repoRoot), []);
});
