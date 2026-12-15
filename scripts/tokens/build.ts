// scripts/tokens/build.ts - zero-dependency design token generator.
// Reads design/tokens.json and writes shared/ui/src/styles/tokens.css
// (:root = global + light, html[data-theme="dark"] = dark).
// Run from apps/windows: `npm run tokens`. Output is deterministic (LF, stable
// order), so CI can verify it with `--check`.
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

type TokenGroup = Record<string, string>;
interface Tokens {
  global: TokenGroup;
  light: TokenGroup;
  dark: TokenGroup;
}

const root: string = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const tokens: Tokens = JSON.parse(readFileSync(resolve(root, "design", "tokens.json"), "utf8")) as Tokens;
const cssOut: string = resolve(root, "shared", "ui", "src", "styles", "tokens.css");

for (const group of ["global", "light", "dark"] as const) {
  if (!tokens[group] || typeof tokens[group] !== "object") {
    throw new Error(`design/tokens.json: missing group "${group}"`);
  }
}
const lightKeys: string[] = Object.keys(tokens.light);
const darkKeys: string[] = Object.keys(tokens.dark);
const missing: string[] = lightKeys
  .filter((key) => !(key in tokens.dark))
  .concat(darkKeys.filter((key) => !(key in tokens.light)));
if (missing.length > 0) {
  throw new Error(`design/tokens.json: light/dark key mismatch: ${missing.join(", ")}`);
}

const decls = (obj: TokenGroup, indent = "  "): string =>
  Object.entries(obj)
    .map(([key, value]) => `${indent}--ce-${key}: ${value};`)
    .join("\n");

const css = `/* AUTO-GENERATED - do not edit.
 * Source: design/tokens.json  ·  Generator: scripts/tokens/build.ts  ·  Run: npm run tokens */

:root {
  color-scheme: light;
${decls(tokens.global)}

${decls(tokens.light)}
}

html[data-theme="dark"] {
  color-scheme: dark;
${decls(tokens.dark)}
}
`;

// --check: regenerate in memory and compare with the committed output, so CI
// fails on hand-edited generated files without depending on git diff.
const check: boolean = process.argv.includes("--check");
if (check) {
  let existing = "";
  try {
    existing = readFileSync(cssOut, "utf8");
  } catch {
    // missing counts as stale
  }
  if (existing.replace(/\r\n/g, "\n") !== css.replace(/\r\n/g, "\n")) {
    console.error(`tokens: OUT OF DATE ${cssOut} (run npm run tokens)`);
    process.exit(1);
  }
  console.log(`tokens: up to date ${cssOut}`);
} else {
  mkdirSync(dirname(cssOut), { recursive: true });
  writeFileSync(cssOut, css, "utf8");
  console.log(`tokens: wrote ${cssOut}`);
}
