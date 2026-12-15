// scripts/product/build.ts - single-source product groups generator.
// Reads shared/product.json proxy_groups and writes
// shared/ui/src/constants/product-groups.ts.
// Run from apps/windows: `npm run product`. Output is deterministic (LF, stable
// order), so CI can verify it with `git diff --exit-code`.

import { existsSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

interface ProductJson {
  proxy_groups: Record<string, string>;
}

const root: string = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const productJson: ProductJson = JSON.parse(
  readFileSync(resolve(root, "shared/product.json"), "utf8"),
) as ProductJson;
const outPath: string = resolve(root, "shared/ui/src/constants/product-groups.ts");

const groups: Record<string, string> = productJson.proxy_groups;

// Frontend semantic IDs keep "proxy" instead of "ladder" (UI legacy),
// but all DISPLAY NAMES come from product.json.
const SEMANTIC_MAP: Record<string, string> = {
  global: "global",
  ladder: "proxy", // display name maps to semantic ID "proxy"
  ai: "ai",
  media: "media",
  manual: "manual",
  auto: "auto",
};

const nameToId: Record<string, string> = {};
const idToName: Record<string, string> = {};
for (const [key, displayName] of Object.entries(groups)) {
  const semanticId = SEMANTIC_MAP[key];
  if (!semanticId) continue;
  nameToId[displayName] = semanticId;
  idToName[semanticId] = displayName;
}

// Rule panel canonical order (semantic IDs).
const RULE_PANEL_ORDER: string[] = ["proxy", "ai", "media", "auto", "manual"];

const header: string = [
  "// AUTO-GENERATED - do not edit.",
  "// Source: shared/product.json  ·  Generator: scripts/product/build.ts  ·  Run: npm run product (apps/windows)",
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

const nameToIdBlock =
  "export const GROUP_NAME_TO_ID: Readonly<Record<string, SemanticGroupId>> = " +
  JSON.stringify(nameToId, null, 2) +
  ";";

const idToNameBlock =
  "export const GROUP_ID_TO_NAME: Readonly<Record<SemanticGroupId, string>> = " +
  JSON.stringify(idToName, null, 2) +
  ";";

const orderBlock =
  "export const GROUP_ORDER: readonly SemanticGroupId[] = " +
  JSON.stringify(RULE_PANEL_ORDER) +
  " as const;";

const ts: string = header + nameToIdBlock + "\n\n" + idToNameBlock + "\n\n" + orderBlock + "\n";

// --check: compare with the committed output instead of writing (CI drift gate).
const check: boolean = process.argv.includes("--check");
if (check) {
  let existing = "";
  try {
    existing = readFileSync(outPath, "utf8");
  } catch {
    // missing counts as stale
  }
  if (existing.replace(/\r\n/g, "\n") !== ts.replace(/\r\n/g, "\n")) {
    console.error(`product-groups: OUT OF DATE ${outPath} (run npm run product)`);
    process.exit(1);
  }
  console.log("product-groups: up to date " + outPath);
} else {
  mkdirSync(dirname(outPath), { recursive: true });
  writeFileSync(outPath, ts, "utf8");
  console.log("product-groups: wrote " + outPath);
}
