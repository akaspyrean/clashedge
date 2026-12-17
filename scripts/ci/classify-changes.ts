#!/usr/bin/env node
// Change-impact classification for CI (validation layer 1).
//
// Reads the GitHub event payload (or explicit --base/--head), diffs the changed
// files with rename detection, and maps every path to an explicit set of
// scopes. A path that matches no rule is "unknown" and forces full validation:
// the classifier must never silently ignore a real change.
//
// Outputs written to GITHUB_OUTPUT:
//   ui/core/android/vpn/ios/windows - legacy flags, identical to the previous
//                                    dorny/paths-filter semantics (PR A keeps
//                                    the existing jobs running on them).
//   classification                 - compact JSON consumed by validate-merge.
// GITHUB_STEP_SUMMARY gets the impact table and per-path reasons.

import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

export interface ChangedFile {
  status: string;
  paths: string[];
}

export interface LegacyFlags {
  ui: boolean;
  core: boolean;
  android: boolean;
  vpn: boolean;
  ios: boolean;
  windows: boolean;
}

export interface Classification {
  schema: 1;
  event: string;
  base: string;
  head: string;
  docs_only: boolean;
  full: boolean;
  reused: boolean;
  scopes: string[];
  impact: Record<string, boolean>;
  legacy: LegacyFlags;
  stats: { files: number; unknown: number };
}

type PathPredicate = (path: string) => boolean;

interface ScopeRule {
  name: string;
  match: PathPredicate;
  scopes: string[];
}

const startsWith = (value: string): PathPredicate => (path) => path.startsWith(value);
const endsWith = (value: string): PathPredicate => (path) => path.endsWith(value);
const oneOf = (...values: string[]): PathPredicate => (path) => values.includes(path);
const matches = (pattern: RegExp): PathPredicate => (path) => pattern.test(path);

// Every rule is evaluated for every path and the scopes are unioned, so rule
// order never hides an impact. `packaging/**` and `scripts/**` are deliberately
// split: a wrapper change is not a desktop packaging change.
export const SCOPE_RULES: ScopeRule[] = [
  {
    name: "docs",
    match: (p) =>
      p.startsWith("docs/") ||
      p.startsWith(".github/ISSUE_TEMPLATE/") ||
      p.endsWith(".md") ||
      p === "LICENSE",
    scopes: ["docs"],
  },
  {
    name: "repo-basics",
    match: (p) => oneOf(".gitignore", ".gitattributes", ".npmrc", ".github/CODEOWNERS")(p) || p.includes("/.vscode/"),
    scopes: ["basic"],
  },
  {
    name: "brand-assets",
    match: (p) => p.startsWith("design/") || p.startsWith("apps/client/src-tauri/icons/") || p.startsWith("shared/ui/src/assets/"),
    scopes: ["brand"],
  },
  {
    name: "shared-ui",
    match: (p) =>
      p.startsWith("shared/ui/") ||
      p === "shared/product.json" ||
      oneOf("apps/client/package.json", "apps/client/tsconfig.json", "apps/client/vite.config.ts", "apps/client/vitest.config.ts")(p),
    scopes: ["ui"],
  },
  {
    name: "ui-generators",
    match: (p) => p.startsWith("scripts/tokens/") || p.startsWith("scripts/product/") || p.startsWith("design/"),
    scopes: ["ui", "generated"],
  },
  {
    name: "ui-dependencies",
    match: (p) => oneOf("package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml")(p) || p === "apps/client/package.json" || p === "shared/ui/package.json",
    scopes: ["ui", "ui-deps"],
  },
  {
    name: "rust-workspace",
    match: (p) => p === "Cargo.toml" || p.startsWith(".cargo/"),
    scopes: ["rust-workspace"],
  },
  {
    name: "rust-lockfile",
    match: (p) => p === "Cargo.lock",
    scopes: ["rust-deps"],
  },
  {
    name: "rust-core",
    match: (p) => p.startsWith("crates/clashedge-core/") || p.startsWith("tests/"),
    scopes: ["rust-core"],
  },
  {
    name: "rust-tools",
    match: startsWith("crates/clashedge-tools/"),
    scopes: ["rust-tools"],
  },
  {
    name: "rust-bench",
    match: startsWith("crates/clashedge-bench/"),
    scopes: ["rust-bench"],
  },
  {
    name: "rust-launcher",
    match: startsWith("crates/clashedge-launcher/"),
    scopes: ["launcher", "windows-package"],
  },
  {
    name: "vpn-plugin",
    match: startsWith("crates/tauri-plugin-vpn/"),
    scopes: ["vpn"],
  },
  {
    name: "vpn-android",
    match: startsWith("crates/tauri-plugin-vpn/android/"),
    scopes: ["android"],
  },
  {
    name: "vpn-ios",
    match: startsWith("crates/tauri-plugin-vpn/ios/"),
    scopes: ["ios"],
  },
  {
    name: "desktop-shell",
    match: (p) => p.startsWith("apps/client/src-tauri/") && !p.startsWith("apps/client/src-tauri/icons/"),
    scopes: ["shell"],
  },
  {
    name: "ios-app",
    match: (p) => p.startsWith("apps/client/ios/") || p.startsWith("scripts/ios/"),
    scopes: ["ios"],
  },
  {
    name: "client-frontend",
    match: (p) => p.startsWith("apps/client/") && !p.startsWith("apps/client/ios/") && !p.startsWith("apps/client/src-tauri/"),
    scopes: ["ui"],
  },
  {
    name: "windows-packaging",
    match: (p) => p.startsWith("packaging/windows/") || p.startsWith("scripts/windows/"),
    scopes: ["windows-package"],
  },
  {
    name: "android-packaging",
    match: startsWith("packaging/android/"),
    scopes: ["android"],
  },
  {
    name: "ios-packaging",
    match: startsWith("packaging/ios/"),
    scopes: ["ios"],
  },
  {
    name: "mihomo-go-wrappers",
    match: (p) =>
      p.startsWith("packaging/android/mihomo-wrapper/") ||
      p.startsWith("packaging/ios/mihomo-wrapper/") ||
      p === "packaging/ios/build-mihomo-xcframework.sh" ||
      p.endsWith("/go.mod") ||
      p.endsWith("/go.sum"),
    scopes: ["go-mihomo"],
  },
  {
    name: "mihomo-desktop-pin",
    match: (p) => p === "scripts/assets.lock.json",
    scopes: ["mihomo-desktop"],
  },
  {
    name: "ci-self",
    match: (p) => p === ".github/workflows/auto-validate-clashedge.yml" || p.startsWith("scripts/ci/"),
    scopes: ["ci-self"],
  },
  {
    name: "ci-aar",
    match: (p) => p === ".github/workflows/hybrid-build-mihomo-aar.yml",
    scopes: ["ci-aar"],
  },
  {
    name: "ci-release",
    match: (p) => p === ".github/workflows/manual-release-clashedge.yml",
    scopes: ["ci-release"],
  },
  {
    name: "ci-basic",
    match: (p) =>
      p === ".github/workflows/hybrid-update-mihomo-core.yml" ||
      p === ".github/workflows/dependabot-auto-merge.yml" ||
      p === ".github/dependabot.yml",
    scopes: ["ci-basic"],
  },
];

// Exact reproduction of the previous dorny/paths-filter patterns. PR A keeps
// every existing job on these flags so that the merge gate can be introduced
// without changing what runs; PR B replaces them with `impact`.
const LEGACY_UI: PathPredicate[] = [
  startsWith("shared/ui/"),
  startsWith(".github/workflows/"),
  oneOf("apps/client/vite.config.ts", "apps/client/package.json", "package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml"),
  startsWith("scripts/"),
  startsWith("design/"),
];
const LEGACY_CORE: PathPredicate[] = [
  startsWith("crates/clashedge-core/"),
  startsWith("crates/tauri-plugin-vpn/"),
  startsWith("crates/clashedge-launcher/"),
  startsWith("crates/clashedge-tools/"),
  startsWith("apps/client/src-tauri/"),
  oneOf("Cargo.toml", "Cargo.lock"),
];
const LEGACY_ANDROID: PathPredicate[] = [startsWith("packaging/android/")];
const LEGACY_VPN: PathPredicate[] = [startsWith("crates/tauri-plugin-vpn/"), oneOf(".github/workflows/hybrid-build-mihomo-aar.yml")];
const LEGACY_IOS: PathPredicate[] = [startsWith("apps/client/ios/"), startsWith("packaging/ios/"), startsWith("scripts/ios/")];
const LEGACY_WINDOWS: PathPredicate[] = [startsWith("apps/client/"), startsWith("packaging/")];

export const LEGACY_MATCHERS: Record<keyof LegacyFlags, PathPredicate[]> = {
  ui: LEGACY_UI,
  core: LEGACY_CORE,
  android: LEGACY_ANDROID,
  vpn: LEGACY_VPN,
  ios: LEGACY_IOS,
  windows: LEGACY_WINDOWS,
};

export function scopesForPath(path: string): string[] {
  const scopes = new Set<string>();
  for (const rule of SCOPE_RULES) {
    if (rule.match(path)) {
      for (const scope of rule.scopes) scopes.add(scope);
    }
  }
  return [...scopes];
}

export function legacyForPath(path: string): LegacyFlags {
  const flags: LegacyFlags = { ui: false, core: false, android: false, vpn: false, ios: false, windows: false };
  for (const key of Object.keys(LEGACY_MATCHERS) as Array<keyof LegacyFlags>) {
    flags[key] = LEGACY_MATCHERS[key].some((match) => match(path));
  }
  return flags;
}

function deriveImpact(scopes: Set<string>, full: boolean, assumeValidated = false): Record<string, boolean> {
  if (assumeValidated) {
    // The merged tree is identical to a PR head that already passed
    // validate-merge: nothing has to run again.
    return Object.fromEntries(
      ["basic", "docs", "ci", "ui", "rust", "windows", "windows_native", "macos", "linux", "android", "android_product", "ios_core", "ios_build", "go", "mihomo", "packaging", "release_contract"].map(
        (key) => [key, false],
      ),
    );
  }
  const any = (values: string[]): boolean => values.some((value) => scopes.has(value));
  const rust = any(["rust-core", "rust-tools", "rust-bench", "rust-workspace", "rust-deps", "shell", "launcher", "vpn"]);
  const desktop = any(["shell", "rust-core", "rust-tools", "rust-bench", "rust-workspace", "rust-deps", "vpn"]);
  const impact: Record<string, boolean> = {
    basic: true,
    docs: scopes.has("docs"),
    ci: any(["ci-self", "ci-aar", "ci-release", "ci-basic"]),
    ui: any(["ui", "brand", "generated", "ui-deps"]),
    rust,
    windows: desktop || any(["windows-package", "desktop-package", "launcher"]),
    windows_native: any(["shell", "launcher", "windows-package", "desktop-package"]),
    macos: desktop || scopes.has("desktop-package"),
    linux: desktop || scopes.has("desktop-package"),
    android: any(["android", "vpn", "shell", "rust-core", "rust-tools", "rust-bench", "rust-workspace", "rust-deps", "go-mihomo"]),
    android_product: any(["android", "vpn", "go-mihomo", "ci-aar", "mihomo-desktop", "rust-deps", "rust-workspace"]),
    ios_core: any(["rust-core", "vpn", "rust-workspace", "rust-deps"]),
    ios_build: any(["ios", "vpn", "shell", "go-mihomo", "mihomo-desktop", "ci-aar", "rust-deps", "rust-workspace"]),
    go: scopes.has("go-mihomo"),
    mihomo: any(["go-mihomo", "mihomo-desktop", "ci-aar", "ci-basic"]),
    packaging: any(["windows-package", "desktop-package", "ci-release", "release-contract"]),
    release_contract: any(["ci-release", "ci-basic", "mihomo-desktop"]) || scopes.has("rust-tools") || scopes.has("windows-package"),
  };
  if (full) {
    for (const key of Object.keys(impact)) impact[key] = true;
  }
  return impact;
}

export function classify(input: {
  event: string;
  base?: string;
  head?: string;
  files: ChangedFile[];
  forcedFull?: boolean;
  assumeValidated?: boolean;
}): Classification {
  const scopes = new Set<string>();
  const legacy: LegacyFlags = { ui: false, core: false, android: false, vpn: false, ios: false, windows: false };
  let unknown = 0;

  for (const file of input.files) {
    const fileScopes = new Set<string>();
    for (const path of file.paths) {
      const pathScopes = scopesForPath(path);
      if (pathScopes.length === 0) {
        unknown += 1;
        fileScopes.add("unknown");
      } else {
        for (const scope of pathScopes) fileScopes.add(scope);
      }
      const pathLegacy = legacyForPath(path);
      for (const key of Object.keys(legacy) as Array<keyof LegacyFlags>) {
        legacy[key] = legacy[key] || pathLegacy[key];
      }
    }
    for (const scope of fileScopes) scopes.add(scope);
  }

  const full = !input.assumeValidated && (Boolean(input.forcedFull) || unknown > 0 || scopes.has("ci-self"));
  const docsOnly =
    input.files.length > 0 &&
    !full &&
    !input.assumeValidated &&
    input.files.every((file) => file.paths.length > 0 && file.paths.every((path) => {
      const pathScopes = scopesForPath(path);
      return pathScopes.length > 0 && pathScopes.every((scope) => scope === "docs");
    }));

  return {
    schema: 1,
    event: input.event,
    base: input.base ?? "",
    head: input.head ?? "",
    docs_only: docsOnly,
    full,
    reused: Boolean(input.assumeValidated),
    scopes: [...scopes].sort(),
    impact: deriveImpact(scopes, full, Boolean(input.assumeValidated)),
    legacy,
    stats: { files: input.files.length, unknown },
  };
}

export function parseNameStatusZ(output: string): ChangedFile[] {
  const tokens = output.split("\0");
  const files: ChangedFile[] = [];
  let index = 0;
  while (index < tokens.length) {
    const status = tokens[index++];
    if (!status) continue;
    const kind = status[0];
    if (kind === "R" || kind === "C") {
      const from = tokens[index++];
      const to = tokens[index++];
      files.push({ status, paths: [from, to].filter((path) => Boolean(path)) });
    } else {
      const path = tokens[index++];
      if (path) files.push({ status, paths: [path] });
    }
  }
  return files;
}

export interface DiffRange {
  base: string;
  head: string;
  mode: "two-dot" | "three-dot";
  full: boolean;
}

const ZERO_SHA = /^0+$/;

export function resolveRange(
  event: string,
  payload: Record<string, unknown>,
  options: { base?: string; head?: string; full?: boolean } = {},
): DiffRange {
  const full = (): DiffRange => ({ base: options.base ?? "", head: options.head ?? "", mode: "two-dot", full: true });
  if (options.full) return full();
  if (options.base && options.head) {
    return { base: options.base, head: options.head, mode: event === "pull_request" ? "three-dot" : "two-dot", full: false };
  }
  if (event === "pull_request") {
    const pr = payload.pull_request as { base?: { sha?: string }; head?: { sha?: string } } | undefined;
    if (!pr?.base?.sha || !pr?.head?.sha) return full();
    return { base: pr.base.sha, head: pr.head.sha, mode: "three-dot", full: false };
  }
  if (event === "push") {
    const before = typeof payload.before === "string" ? payload.before : "";
    const after = typeof payload.after === "string" ? payload.after : "";
    if (!before || !after || ZERO_SHA.test(before)) return full();
    return { base: before, head: after, mode: "two-dot", full: false };
  }
  if (event === "merge_group") {
    const group = payload.merge_group as { base_sha?: string; head_sha?: string } | undefined;
    if (!group?.base_sha || !group?.head_sha) return full();
    return { base: group.base_sha, head: group.head_sha, mode: "two-dot", full: false };
  }
  // schedule / workflow_dispatch / anything unknown: validate everything.
  return full();
}

export function readChangedFiles(base: string, head: string, mode: "two-dot" | "three-dot"): ChangedFile[] {
  const spec = mode === "three-dot" ? `${base}...${head}` : `${base}..${head}`;
  const output = execFileSync(
    "git",
    ["-c", "core.quotePath=false", "diff", "--name-status", "-z", "-M", "-C", spec],
    { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  return parseNameStatusZ(output);
}

function parseArgs(argv: string[]): { event?: string; eventFile?: string; base?: string; head?: string; full?: boolean; assumeValidated?: boolean } {
  const options: { event?: string; eventFile?: string; base?: string; head?: string; full?: boolean; assumeValidated?: boolean } = {};
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--event") options.event = argv[++index];
    else if (arg === "--event-file") options.eventFile = argv[++index];
    else if (arg === "--base") options.base = argv[++index];
    else if (arg === "--head") options.head = argv[++index];
    else if (arg === "--full") options.full = true;
    else if (arg === "--assume-validated") options.assumeValidated = true;
    else throw new Error(`unknown argument: ${arg}`);
  }
  return options;
}

function readEventPayload(eventFile?: string): Record<string, unknown> {
  const file = eventFile ?? process.env.GITHUB_EVENT_PATH;
  if (!file) return {};
  return JSON.parse(readFileSync(file, "utf8")) as Record<string, unknown>;
}

export function writeOutputs(classification: Classification, outputPath = process.env.GITHUB_OUTPUT): void {
  const lines = Object.entries(classification.impact).map(([key, value]) => `${key}=${value}`);
  lines.push(`classification=${JSON.stringify(classification)}`);
  if (outputPath) appendFileSync(outputPath, lines.join("\n") + "\n");
  else console.log(lines.join("\n"));
}

export function writeSummary(
  classification: Classification,
  files: ChangedFile[],
  warnings: string[],
  summaryPath = process.env.GITHUB_STEP_SUMMARY,
): void {
  const lines = ["## Change impact", "", "| flag | value |", "|---|---|"];
  for (const [key, value] of Object.entries(classification.impact)) lines.push(`| ${key} | ${value} |`);
  lines.push(
    "",
    `- docs_only: ${classification.docs_only}`,
    `- full validation: ${classification.full}`,
    `- changed files: ${classification.stats.files}`,
    `- unknown paths: ${classification.stats.unknown}`,
  );
  if (warnings.length > 0) {
    lines.push("", "### Warnings", ...warnings.map((warning) => `- ${warning}`));
  }
  lines.push("", "<details><summary>Path classification</summary>", "");
  let shown = 0;
  for (const file of files) {
    for (const path of file.paths) {
      if (shown >= 200) break;
      const scopes = scopesForPath(path);
      lines.push(`- \`${path}\` → ${scopes.length > 0 ? scopes.join(", ") : "unknown (full validation)"}`);
      shown += 1;
    }
  }
  if (shown >= 200) lines.push("- … (truncated)");
  lines.push("", "</details>");
  const text = lines.join("\n") + "\n";
  if (summaryPath) appendFileSync(summaryPath, text);
  else console.log(text);
}

export function isMain(metaUrl: string): boolean {
  const entry = process.argv[1];
  return Boolean(entry) && metaUrl === pathToFileURL(entry).href;
}

function main(): void {
  const options = parseArgs(process.argv.slice(2));
  const event = options.event ?? process.env.GITHUB_EVENT_NAME ?? "unknown";
  const assumeValidated = Boolean(options.assumeValidated) || process.env.ASSUME_VALIDATED === "true";
  const warnings: string[] = [];
  let files: ChangedFile[] = [];
  let classification: Classification;
  try {
    const payload = readEventPayload(options.eventFile);
    const range = resolveRange(event, payload, options);
    let forcedFull = range.full;
    if (!forcedFull) {
      try {
        files = readChangedFiles(range.base, range.head, range.mode);
      } catch (error) {
        warnings.push(`git diff failed (${String(error)}); falling back to full validation`);
        forcedFull = true;
      }
    }
    classification = classify({ event, base: range.base, head: range.head, files, forcedFull, assumeValidated });
  } catch (error) {
    warnings.push(`impact analysis failed (${String(error)}); falling back to full validation`);
    classification = classify({ event, files: [], forcedFull: true });
  }
  writeOutputs(classification);
  writeSummary(classification, files, warnings);
  for (const warning of warnings) console.error(`warning: ${warning}`);
}

if (isMain(import.meta.url)) main();
