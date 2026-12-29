#!/usr/bin/env node
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { loadReleaseAssetConfig, type AndroidAbiConfig } from "../release/asset-name.ts";

const RELEASE_WORKFLOW = ".github/workflows/manual-release-clashedge.yml";
const CONFIG_FILE = "packaging/release-assets.json";
const REQUIRED_KINDS = [
  "windows-portable",
  "macos-dmg",
  "linux-appimage",
  "linux-deb",
  "android-apk",
  "android-apk-unsigned",
  "android-aab",
  "android-aab-unsigned",
  "ios-simulator",
  "ios-project",
];
const ABI_KINDS = new Set([
  "android-apk",
  "android-apk-unsigned",
  "android-aab",
  "android-aab-unsigned",
]);
const KIND_NAME = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
const SAFE_TOKEN = /^[A-Za-z0-9._+-]+$/;
const TEMPLATE_NAME = /^ClashEdge-[a-z]+-\{version\}-(?:[A-Za-z0-9.+_-]|\{abi\})+\.[A-Za-z0-9]+$/;
const HARDCODED_ASSET = /\bClashEdge-(?:desktop|android|ios|portable)-/;
const SIGNED_UNSIGNED_PAIRS: Array<[string, string]> = [
  ["android-apk", "android-apk-unsigned"],
  ["android-aab", "android-aab-unsigned"],
];
const SIGNED_IMPLIED_BY_UNSIGNED = new Map(SIGNED_UNSIGNED_PAIRS);

export interface ReleaseAssetProblem {
  file: string;
  line?: number;
  message: string;
}

export function findHardcodedReleaseAssetNames(
  files: Array<{ file: string; content: string }>,
): ReleaseAssetProblem[] {
  const problems: ReleaseAssetProblem[] = [];
  for (const { file, content } of files) {
    content.split(/\r?\n/).forEach((line, index) => {
      if (line.trimStart().startsWith("#")) return;
      if (HARDCODED_ASSET.test(line)) {
        problems.push({
          file,
          line: index + 1,
          message: "hardcoded release asset name; use scripts/release/asset-name.ts",
        });
      }
    });
  }
  return problems;
}

export function findMissingWorkflowAssetKinds(
  workflow: string,
  kinds: string[] = REQUIRED_KINDS,
): string[] {
  const active = workflow
    .split(/\r?\n/)
    .filter((line) => !line.trimStart().startsWith("#"))
    .join("\n");
  const tokens = new Set(active.match(/[A-Za-z][A-Za-z0-9-]*/g) ?? []);
  return kinds.filter((kind) => {
    if (tokens.has(kind)) return false;
    const implied = SIGNED_IMPLIED_BY_UNSIGNED.get(kind);
    return implied === undefined || !tokens.has(implied);
  });
}

export function validateReleaseAssetTemplates(
  templates: Record<string, string>,
  file = CONFIG_FILE,
): ReleaseAssetProblem[] {
  const problems: ReleaseAssetProblem[] = [];
  for (const kind of REQUIRED_KINDS) {
    if (!(kind in templates)) {
      problems.push({ file, message: `missing release asset kind: ${kind}` });
    }
  }
  for (const [kind, template] of Object.entries(templates)) {
    if (!KIND_NAME.test(kind)) {
      problems.push({ file, message: `invalid release asset kind name: ${kind}` });
    }
    if (!TEMPLATE_NAME.test(template)) {
      problems.push({
        file,
        message: `${kind}: template must match ClashEdge-<type>-{version}-<platform>.<ext>: ${template}`,
      });
    }
    if (template.split("{version}").length - 1 !== 1) {
      problems.push({ file, message: `${kind}: template must contain {version} exactly once` });
    }
    const abiCount = template.split("{abi}").length - 1;
    if (ABI_KINDS.has(kind) && abiCount !== 1) {
      problems.push({ file, message: `${kind}: template must contain {abi} exactly once` });
    }
    if (!ABI_KINDS.has(kind) && abiCount !== 0) {
      problems.push({ file, message: `${kind}: template must not contain {abi}` });
    }
    const residue = template.replaceAll("{version}", "").replaceAll("{abi}", "");
    if (/[{}]/.test(residue)) {
      problems.push({ file, message: `${kind}: template contains an unknown placeholder` });
    }
    if (/[\\/\s]/.test(template)) {
      problems.push({ file, message: `${kind}: template must be a bare file name` });
    }
  }
  for (const [signedKind, unsignedKind] of SIGNED_UNSIGNED_PAIRS) {
    const signed = templates[signedKind];
    const unsigned = templates[unsignedKind];
    if (signed === undefined || unsigned === undefined) continue;
    const expectedUnsigned = signed.replace(/(\.[A-Za-z0-9]+)$/, "-unsigned$1");
    if (unsigned !== expectedUnsigned) {
      problems.push({
        file,
        message: `${unsignedKind}: must equal ${signedKind} with -unsigned before the extension`,
      });
    }
  }
  return problems;
}

export function validateAndroidAbis(
  abis: AndroidAbiConfig[],
  file = CONFIG_FILE,
): ReleaseAssetProblem[] {
  const problems: ReleaseAssetProblem[] = [];
  if (abis.length === 0) {
    problems.push({ file, message: "androidAbis must list at least one Android ABI" });
  }
  const seenAbis = new Set<string>();
  const seenPrefixes = new Set<string>();
  for (const { abi, gradleArtifactPrefix } of abis) {
    if (!SAFE_TOKEN.test(abi)) {
      problems.push({ file, message: `invalid Android ABI token: ${JSON.stringify(abi)}` });
    }
    if (abi.endsWith("-unsigned")) {
      problems.push({ file, message: `Android ABI must not end with -unsigned: ${abi}` });
    }
    if (seenAbis.has(abi)) {
      problems.push({ file, message: `duplicate Android ABI: ${abi}` });
    }
    seenAbis.add(abi);
    if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(gradleArtifactPrefix)) {
      problems.push({
        file,
        message: `invalid Gradle artifact prefix for ${abi}: ${JSON.stringify(gradleArtifactPrefix)}`,
      });
    }
    if (seenPrefixes.has(gradleArtifactPrefix)) {
      problems.push({ file, message: `duplicate Gradle artifact prefix: ${gradleArtifactPrefix}` });
    }
    seenPrefixes.add(gradleArtifactPrefix);
  }
  for (let left = 0; left < abis.length; left += 1) {
    for (let right = left + 1; right < abis.length; right += 1) {
      const a = abis[left].gradleArtifactPrefix;
      const b = abis[right].gradleArtifactPrefix;
      if (a !== b && (a.startsWith(b) || b.startsWith(a))) {
        problems.push({
          file,
          message: `Gradle artifact prefixes must not overlap: ${a} / ${b}`,
        });
      }
    }
  }
  return problems;
}

function collectWorkflowFiles(root: string): Array<{ file: string; content: string }> {
  const dir = join(root, ".github", "workflows");
  return readdirSync(dir)
    .filter((name) => name.endsWith(".yml") || name.endsWith(".yaml"))
    .sort()
    .map((name) => ({
      file: `.github/workflows/${name}`,
      content: readFileSync(join(dir, name), "utf8"),
    }));
}

export function checkReleaseAssets(root: string): ReleaseAssetProblem[] {
  const config = loadReleaseAssetConfig(join(root, CONFIG_FILE));
  const workflows = collectWorkflowFiles(root);
  const problems = validateReleaseAssetTemplates(config.templates, CONFIG_FILE);
  problems.push(...validateAndroidAbis(config.androidAbis, CONFIG_FILE));
  problems.push(...findHardcodedReleaseAssetNames(workflows));

  const release = workflows.find(({ file }) => file === RELEASE_WORKFLOW);
  if (!release) {
    problems.push({ file: RELEASE_WORKFLOW, message: "release workflow is missing" });
    return problems;
  }
  if (!release.content.includes("scripts/release/asset-name.ts")) {
    problems.push({
      file: RELEASE_WORKFLOW,
      message: "release workflow must derive asset names through scripts/release/asset-name.ts",
    });
  }
  for (const kind of findMissingWorkflowAssetKinds(release.content)) {
    problems.push({
      file: RELEASE_WORKFLOW,
      message: `release workflow does not reference asset kind: ${kind}`,
    });
  }
  return problems;
}

function main(): void {
  const root = resolve(fileURLToPath(new URL("../..", import.meta.url)));
  try {
    const problems = checkReleaseAssets(root);
    if (problems.length > 0) {
      for (const problem of problems) {
        const location = problem.line
          ? `file=${problem.file},line=${problem.line}`
          : `file=${problem.file}`;
        console.error(`::error ${location}::${problem.message}`);
      }
      process.exitCode = 1;
    } else {
      console.log("release asset naming contract: OK");
    }
  } catch (error) {
    console.error(`::error::${(error as Error).message}`);
    process.exitCode = 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
