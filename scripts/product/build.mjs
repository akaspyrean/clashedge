// scripts/product/build.mjs — single-source product groups generator.
// Reads shared/product.json proxy_groups and writes apps/windows/src/constants/product-groups.ts
// Run from apps/windows: `npm run product`. Output is deterministic (LF, stable order),
// so CI can verify it with `git diff --exit-code`.

import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const productJson = JSON.parse(readFileSync(resolve(root, "shared/product.json"), "utf8"));
const outPath = resolve(root, "apps/windows/src/constants/product-groups.ts");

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