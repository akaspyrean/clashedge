#!/usr/bin/env node
import { readFileSync } from "node:fs";
import { basename, dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export interface ReleaseAssetVars {
  version: string;
  abi?: string;
}

export interface AndroidAbiConfig {
  abi: string;
  gradleArtifactPrefix: string;
}

export interface ReleaseAssetConfig {
  androidAbis: AndroidAbiConfig[];
  templates: Record<string, string>;
}

const CONFIG_PATH = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "..",
  "..",
  "packaging",
  "release-assets.json",
);
const SAFE_TOKEN = /^[A-Za-z0-9._+-]+$/;

export function loadReleaseAssetConfig(path: string = CONFIG_PATH): ReleaseAssetConfig {
  const parsed: unknown = JSON.parse(readFileSync(path, "utf8"));
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error(`${path}: expected a JSON object`);
  }
  const { androidAbis, templates } = parsed as Record<string, unknown>;
  if (!Array.isArray(androidAbis)) {
    throw new Error(`${path}: androidAbis must be a list`);
  }
  const abis: AndroidAbiConfig[] = androidAbis.map((entry, index) => {
    if (entry === null || typeof entry !== "object" || Array.isArray(entry)) {
      throw new Error(`${path}: androidAbis[${index}] must be an object`);
    }
    const { abi, gradleArtifactPrefix } = entry as Record<string, unknown>;
    if (typeof abi !== "string" || typeof gradleArtifactPrefix !== "string") {
      throw new Error(`${path}: androidAbis[${index}] must have string abi and gradleArtifactPrefix`);
    }
    return { abi, gradleArtifactPrefix };
  });
  if (templates === null || typeof templates !== "object" || Array.isArray(templates)) {
    throw new Error(`${path}: templates must be a JSON object`);
  }
  const loaded: Record<string, string> = {};
  for (const [kind, value] of Object.entries(templates)) {
    if (typeof value !== "string") throw new Error(`${path}: template for ${kind} must be a string`);
    loaded[kind] = value;
  }
  return { androidAbis: abis, templates: loaded };
}

export function loadReleaseAssetTemplates(path: string = CONFIG_PATH): Record<string, string> {
  return loadReleaseAssetConfig(path).templates;
}

export function resolveAndroidAbi(
  artifact: string,
  config: ReleaseAssetConfig = loadReleaseAssetConfig(),
): string {
  const name = basename(artifact);
  const bySpecificity = [...config.androidAbis].sort(
    (left, right) => right.gradleArtifactPrefix.length - left.gradleArtifactPrefix.length,
  );
  const matched = bySpecificity.find((entry) => name.startsWith(entry.gradleArtifactPrefix));
  if (matched === undefined) {
    throw new Error(`unrecognized Android artifact name: ${artifact}`);
  }
  return matched.abi;
}

export function releaseAssetName(
  kind: string,
  vars: ReleaseAssetVars,
  config: ReleaseAssetConfig = loadReleaseAssetConfig(),
): string {
  if (!SAFE_TOKEN.test(vars.version)) {
    throw new Error(`invalid release asset version: ${JSON.stringify(vars.version)}`);
  }
  if (vars.abi !== undefined) {
    if (!SAFE_TOKEN.test(vars.abi)) {
      throw new Error(`invalid release asset abi: ${JSON.stringify(vars.abi)}`);
    }
    if (!config.androidAbis.some((entry) => entry.abi === vars.abi)) {
      throw new Error(`unknown release asset abi: ${JSON.stringify(vars.abi)}`);
    }
  }
  const template = config.templates[kind];
  if (template === undefined) throw new Error(`unknown release asset kind: ${kind}`);
  let name = template.replaceAll("{version}", vars.version);
  if (vars.abi !== undefined) name = name.replaceAll("{abi}", vars.abi);
  if (/[{}]/.test(name)) {
    throw new Error(`unresolved placeholder in release asset template for ${kind}: ${template}`);
  }
  return name;
}

function parseFlags(args: string[], allowed: string[]): Record<string, string> {
  const flags: Record<string, string> = {};
  for (let index = 0; index < args.length; index += 2) {
    const flag = args[index];
    const value = args[index + 1];
    if (!allowed.includes(flag)) throw new Error(`unknown option: ${flag}`);
    if (value === undefined) throw new Error(`missing value for ${flag}`);
    flags[flag.slice(2)] = value;
  }
  return flags;
}

function main(): void {
  try {
    const [kind, ...rest] = process.argv.slice(2);
    if (!kind) {
      throw new Error(
        "usage: asset-name.ts <kind> --version <version> [--abi <abi>]\n" +
          "       asset-name.ts android-abi --artifact <file>",
      );
    }
    if (kind === "android-abi") {
      const flags = parseFlags(rest, ["--artifact"]);
      if (!flags.artifact) throw new Error("missing required option --artifact");
      console.log(resolveAndroidAbi(flags.artifact));
      return;
    }
    const flags = parseFlags(rest, ["--version", "--abi"]);
    if (!flags.version) throw new Error("missing required option --version");
    console.log(releaseAssetName(kind, { version: flags.version, abi: flags.abi }));
  } catch (error) {
    console.error(`asset-name: ${(error as Error).message}`);
    process.exitCode = 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
