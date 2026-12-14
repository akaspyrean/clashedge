// scripts/product/build.mjs — single-source product groups generator.
// Reads shared/product.json proxy_groups and writes apps/windows/src/constants/product-groups.ts
// Run from apps/windows: `npm run product`. Output is deterministic (LF, stable order),
// so CI can verify it with `git diff --exit-code`.

import { existsSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const productJson = JSON.parse(readFileSync(resolve(root, "shared/product.json"), "utf8"));
const outPath = resolve(root, "shared/ui/src/constants/product-groups.ts");

const groups = productJson.proxy_groups;

// Frontend semantic IDs keep "proxy" instead of "ladder" (UI legacy),
// but all DISPLAY NAMES come from product.json.
const SEMANTIC_MAP = {
  global: "global",
  ladder: "proxy",  // display name maps to semantic ID "proxy"
  ai: "ai",
  media: "media",
  manual: "manual",
  auto: "auto",
};

const nameToId = {};
const idToName = {};
for (const [key, displayName] of Object.entries(groups)) {
  const semanticId = SEMANTIC_MAP[key];
  if (!semanticId) continue;
  nameToId[displayName] = semanticId;
  idToName[semanticId] = displayName;
}

// Rule panel canonical order (semantic IDs).
const RULE_PANEL_ORDER = ["proxy", "ai", "media", "auto", "manual"];

const header = [
  "// AUTO-GENERATED — do not edit.",
  "// Source: shared/product.json  ·  Generator: scripts/product/build.mjs  ·  Run: npm run product (apps/windows)",
  "",
  "export type SemanticGroupId =",
  '  | "manual"',
  '  | "auto"',
  '  | "ai"',
  '  | "media"',
  '  | "proxy"',
  '  | "global";',
  "",
].join("\n");

const nameToIdBlock = "export const GROUP_NAME_TO_ID: Readonly<Record<string, SemanticGroupId>> = " +
  JSON.stringify(nameToId, null, 2) + ";";

const idToNameBlock = "export const GROUP_ID_TO_NAME: Readonly<Record<SemanticGroupId, string>> = " +
  JSON.stringify(idToName, null, 2) + ";";

const orderBlock = "export const GROUP_ORDER: readonly SemanticGroupId[] = " +
  JSON.stringify(RULE_PANEL_ORDER) + " as const;";

const ts = header + nameToIdBlock + "\n\n" + idToNameBlock + "\n\n" + orderBlock + "\n";

mkdirSync(dirname(outPath), { recursive: true });
writeFileSync(outPath, ts, "utf8");
console.log("product-groups: wrote " + outPath);
// --- Android drift guard ---------------------------------------------------
// RuntimeConfigGenerator.kt 手写组名常量必须与 shared/product.json 一致
// （D4-4 契约的 Android 侧校验）。漂移即失败，防止两端策略组名分叉。
const ktPath = resolve(
  root,
  "apps/android/app/src/main/java/com/clashedge/android/config/RuntimeConfigGenerator.kt",
);
// R02 moved runtime-config synthesis into the shared Rust core, so the Kotlin
// generator (and its hand-written group constants) no longer exists. The drift
// guard only applies to shells that still own those constants; when the file is
// gone the single source is shared/product.json and there is nothing to compare.
if (!existsSync(ktPath)) {
  console.log("product-groups: Android constants live in the shared Rust core; skip Kotlin drift guard");
  process.exit(0);
}
const kt = readFileSync(ktPath, "utf8");

const ktConst = (name) => {
  const m = kt.match(new RegExp(`const\\s+val\\s+${name}\\s*=\\s*"([^"]+)"`));
  if (!m) {
    console.error(`product-groups: Android constant ${name} not found in RuntimeConfigGenerator.kt`);
    process.exit(1);
  }
  return m[1];
};

const expected = {
  GROUP_LADDER: groups.ladder,
  GROUP_AI: groups.ai,
  GROUP_MEDIA: groups.media,
  GROUP_MANUAL: groups.manual,
  GROUP_AUTO: groups.auto,
};

let drifted = false;
for (const [name, value] of Object.entries(expected)) {
  const actual = ktConst(name);
  if (actual !== value) {
    console.error(
      `product-groups drift: ${name} is "${actual}" in Android but "${value}" in shared/product.json`,
    );
    drifted = true;
  }
}
if (drifted) {
  console.error("Fix RuntimeConfigGenerator.kt constants to match shared/product.json (the single source).");
  process.exit(1);
}
console.log("product-groups: Android constants match shared/product.json");
