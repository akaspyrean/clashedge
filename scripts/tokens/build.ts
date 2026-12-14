// scripts/tokens/build.ts - zero-dependency design token generator.
// Reads design/tokens.json and writes:
//   shared/ui/src/styles/tokens.css        (:root = global + light, dark theme block)
//   apps/android/.../ui/theme/Tokens.kt    (colors + radii for Compose)
// Run from apps/windows: `npm run tokens`. Output is deterministic (LF, stable order),
// so CI can verify it with `git diff --exit-code`.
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
const ktOut: string = resolve(
  root,
  "apps/android/app/src/main/java/com/clashedge/android/ui/theme/Tokens.kt",
);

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

const camel = (key: string): string => key.replace(/-([a-z0-9])/g, (_, char: string) => char.toUpperCase());
const hexRe = /^#([0-9A-Fa-f]{6})$/;
const ktColors = (obj: TokenGroup): string =>
  Object.entries(obj)
    .filter(([, value]) => hexRe.test(value))
    .map(([key, value]) => `        override val ${camel(key)} = Color(0xFF${value.slice(1).toUpperCase()})`)
    .join("\n");
// Shared supertype for Light/Dark: without it, `if (dark) Dark else Light`
// degrades to Any in Kotlin and every member access fails to resolve.
const ktPalette = (obj: TokenGroup): string =>
  Object.entries(obj)
    .filter(([, value]) => hexRe.test(value))
    .map(([key]) => `        val ${camel(key)}: Color`)
    .join("\n");
const ktRadii: string = Object.entries(tokens.global)
  .filter(([key, value]) => key.startsWith("radius-") && /^\d+px$/.test(value))
  .map(([key, value]) => `    val ${camel(key)}: Dp = ${parseInt(value, 10)}.dp`)
  .join("\n");

const kt = `// AUTO-GENERATED - do not edit.
// Source: design/tokens.json  ·  Generator: scripts/tokens/build.ts  ·  Run: npm run tokens (apps/windows)
package com.clashedge.android.ui.theme

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

object CeTokens {
${ktRadii}

    interface Palette {
${ktPalette(tokens.light)}
    }

    object Light : Palette {
${ktColors(tokens.light)}
    }

    object Dark : Palette {
${ktColors(tokens.dark)}
    }
}
`;

// --check: regenerate in memory and compare with the committed output, so CI
// fails on hand-edited generated files without depending on git diff.
const check: boolean = process.argv.includes("--check");
let stale = false;
function emit(path: string, content: string): void {
  if (!check) {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, content, "utf8");
    console.log(`tokens: wrote ${path}`);
    return;
  }
  let existing = "";
  try {
    existing = readFileSync(path, "utf8");
  } catch {
    // missing counts as stale
  }
  if (existing.replace(/\r\n/g, "\n") !== content.replace(/\r\n/g, "\n")) {
    console.error(`tokens: OUT OF DATE ${path} (run npm run tokens)`);
    stale = true;
  } else {
    console.log(`tokens: up to date ${path}`);
  }
}
emit(cssOut, css);
emit(ktOut, kt);
if (stale) process.exit(1);
