// scripts/tokens/build.ts - zero-dependency design token generator.
//
// One source (design/tokens.json) and one generator for every visual artifact:
//   - shared/ui/src/styles/tokens.css        CSS variables for the shared UI
//   - shared/ui/src/styles/tokens.generated.ts  programmatic theme colors
//   - apps/windows/src-tauri/src/design_tokens.rs  native window / tray colors
//
// Three layers: primitive -> semantic (per theme) -> component. References use
// {path.to.token}; a semantic reference without a theme segment is resolved in
// the current theme ({semantic.bg-page} -> semantic.light.bg-page under light).
// Output is deterministic (stable order, LF), so CI verifies it with --check.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

type TokenGroup = Record<string, string>;
type Json = string | number | boolean | null | Json[] | { [key: string]: Json };
interface NativeGroups {
  light: TokenGroup;
  dark: TokenGroup;
}
interface Semantic {
  global: TokenGroup;
  light: TokenGroup;
  dark: TokenGroup;
  native: NativeGroups;
}
interface Tokens {
  primitive: Json;
  semantic: Semantic;
  component?: TokenGroup;
}
type Theme = "light" | "dark";

const root: string = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const tokens: Tokens = JSON.parse(
  readFileSync(resolve(root, "design", "tokens.json"), "utf8"),
) as Tokens;

const outputs = {
  css: resolve(root, "shared", "ui", "src", "styles", "tokens.css"),
  ts: resolve(root, "shared", "ui", "src", "styles", "tokens.generated.ts"),
  rust: resolve(root, "apps", "windows", "src-tauri", "src", "design_tokens.rs"),
  android: resolve(
    root,
    "crates",
    "tauri-plugin-vpn",
    "android",
    "src",
    "main",
    "res",
    "values",
    "ce_tokens.xml",
  ),
  nativeJson: resolve(root, "design", "generated", "native-tokens.json"),
};

// ---- flattening / lookup -------------------------------------------------

function flatten(value: Json, prefix: string[] = []): [string, string][] {
  if (value && typeof value === "object" && !Array.isArray(value)) {
    return Object.entries(value).flatMap(([key, child]) => flatten(child, [...prefix, key]));
  }
  if (Array.isArray(value)) {
    throw new Error(`design/tokens.json: arrays are not tokens (${prefix.join(".")})`);
  }
  return [[prefix.join("."), String(value)]];
}

const leaves = new Map<string, string>([
  ...flatten(tokens.primitive, ["primitive"]),
  ...flatten(tokens.semantic.global, ["semantic", "global"]),
  ...flatten(tokens.semantic.light, ["semantic", "light"]),
  ...flatten(tokens.semantic.dark, ["semantic", "dark"]),
  ...flatten(tokens.semantic.native.light, ["semantic", "native", "light"]),
  ...flatten(tokens.semantic.native.dark, ["semantic", "native", "dark"]),
  ...flatten(tokens.component ?? {}, ["component"]),
]);

// ---- reference resolution ------------------------------------------------

const REFERENCE = /\{([A-Za-z0-9_.-]+)\}/g;

/** Resolve one value, following references with cycle detection. */
function resolveToken(value: string, theme: Theme, stack: string[] = []): string {
  return value.replace(REFERENCE, (_match, reference: string) => {
    if (stack.includes(reference)) {
      throw new Error(`circular token reference: ${[...stack, reference].join(" -> ")}`);
    }
    let path = reference;
    // Theme-relative semantic reference: {semantic.bg-page} -> semantic.<theme>.bg-page
    if (
      path.startsWith("semantic.") &&
      !path.startsWith("semantic.global.") &&
      !path.startsWith("semantic.light.") &&
      !path.startsWith("semantic.dark.") &&
      !path.startsWith("semantic.native.")
    ) {
      path = `semantic.${theme}.${path.slice("semantic.".length)}`;
    }
    const raw = leaves.get(path);
    if (raw === undefined) {
      throw new Error(`unknown token reference {${reference}} (resolved to ${path})`);
    }
    return resolveToken(raw, theme, [...stack, reference]);
  });
}

const resolveGroup = (group: TokenGroup, theme: Theme): [string, string][] =>
  Object.entries(group).map(([key, value]) => [key, resolveToken(value, theme)]);

// ---- validation ----------------------------------------------------------

if (!tokens.primitive || !tokens.semantic?.global || !tokens.semantic.light || !tokens.semantic.dark) {
  throw new Error("design/tokens.json: missing primitive / semantic layers");
}
const lightKeys = Object.keys(tokens.semantic.light);
const darkKeys = Object.keys(tokens.semantic.dark);
const mismatched = lightKeys
  .filter((key) => !(key in tokens.semantic.dark))
  .concat(darkKeys.filter((key) => !(key in tokens.semantic.light)));
if (mismatched.length > 0) {
  throw new Error(`design/tokens.json: light/dark key mismatch: ${mismatched.join(", ")}`);
}

const globalEntries = resolveGroup(tokens.semantic.global, "light");
const lightEntries = resolveGroup(tokens.semantic.light, "light");
const darkEntries = resolveGroup(tokens.semantic.dark, "dark");

// ---- contrast guard (WCAG 2.2 AA for normal text) ------------------------

function channel(value: number): number {
  const s = value / 255;
  return s <= 0.04045 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
}

function luminance(hex: string): number {
  const [r, g, b] = rgba(hex);
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}

function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

const MIN_CONTRAST = 4.5;
for (const [theme, entries] of [
  ["light", lightEntries],
  ["dark", darkEntries],
] as const) {
  const color = (name: string): string => {
    const found = entries.find(([key]) => key === name);
    if (!found) throw new Error(`design/tokens.json: missing semantic token "${name}"`);
    return found[1];
  };
  for (const [fg, bg] of [
    ["on-accent", "accent-bg"],
    ["accent-fg", "bg-page"],
    ["accent-fg", "accent-soft"],
    ["text-primary", "bg-page"],
    ["text-secondary", "bg-surface"],
  ] as const) {
    const ratio = contrast(color(fg), color(bg));
    if (ratio < MIN_CONTRAST) {
      throw new Error(
        `design/tokens.json: ${theme} "${fg}" on "${bg}" has contrast ${ratio.toFixed(2)} < ${MIN_CONTRAST}`,
      );
    }
  }
}
const componentEntries = Object.entries(tokens.component ?? {}).map(([key, value]) => ({
  key,
  light: resolveToken(value, "light"),
  dark: resolveToken(value, "dark"),
}));

const cssLightKeys = new Set<string>();
for (const [key] of [...globalEntries, ...lightEntries]) {
  if (cssLightKeys.has(key)) throw new Error(`design/tokens.json: duplicate CSS token "${key}"`);
  cssLightKeys.add(key);
}
const cssDarkKeys = new Set<string>();
for (const [key] of [...globalEntries, ...darkEntries]) {
  if (cssDarkKeys.has(key)) throw new Error(`design/tokens.json: duplicate dark token "${key}"`);
  cssDarkKeys.add(key);
}
for (const entry of componentEntries) {
  if (cssLightKeys.has(entry.key) || cssDarkKeys.has(entry.key)) {
    throw new Error(`design/tokens.json: component token "${entry.key}" collides with a semantic token`);
  }
}

// ---- generators ----------------------------------------------------------

const HEADER = (comment: string) =>
  `${comment} AUTO-GENERATED - do not edit.\n${comment} Source: design/tokens.json  ·  Generator: scripts/tokens/build.ts  ·  Run: pnpm tokens\n`;

const declarations = (entries: [string, string][], indent = "  "): string =>
  entries.map(([key, value]) => `${indent}--ce-${key}: ${value};`).join("\n");

function generateCss(): string {
  const sharedComponents = componentEntries
    .filter((entry) => entry.light === entry.dark)
    .map((entry): [string, string] => [entry.key, entry.light]);
  const themedComponents = componentEntries.filter((entry) => entry.light !== entry.dark);

  return `/* AUTO-GENERATED - do not edit.
 * Source: design/tokens.json  ·  Generator: scripts/tokens/build.ts  ·  Run: pnpm tokens */

:root {
  color-scheme: light;
${declarations(globalEntries)}

${declarations(lightEntries)}
${declarations(sharedComponents)}
}

html[data-theme="dark"] {
  color-scheme: dark;
${declarations(darkEntries)}
${declarations(themedComponents.map((entry): [string, string] => [entry.key, entry.dark]))}
}
`;
}

function camel(key: string): string {
  return key.replace(/-([a-z0-9])/g, (_m, c: string) => c.toUpperCase());
}

function generateTs(): string {
  const pick = (entries: [string, string][], key: string): string => {
    const found = entries.find(([name]) => name === key);
    if (!found) throw new Error(`design/tokens.json: missing semantic token "${key}"`);
    return found[1];
  };
  return `${HEADER("//")}
/** Actual rendered colors for code that cannot read CSS variables. */
export const themeColors = {
  light: {
    pageBackground: ${JSON.stringify(pick(lightEntries, "bg-page"))},
    accentBackground: ${JSON.stringify(pick(lightEntries, "accent-bg"))},
  },
  dark: {
    pageBackground: ${JSON.stringify(pick(darkEntries, "bg-page"))},
    accentBackground: ${JSON.stringify(pick(darkEntries, "accent-bg"))},
  },
} as const;

export type ThemeName = keyof typeof themeColors;
`;
}

function rgba(hex: string): [number, number, number, number] {
  const match = /^#([0-9a-fA-F]{6})([0-9a-fA-F]{2})?$/.exec(hex.trim());
  if (!match) throw new Error(`native token "${hex}" must be #RRGGBB or #RRGGBBAA`);
  const digits = match[1];
  const alpha = match[2] ?? "FF";
  return [
    parseInt(digits.slice(0, 2), 16),
    parseInt(digits.slice(2, 4), 16),
    parseInt(digits.slice(4, 6), 16),
    parseInt(alpha, 16),
  ];
}

function rustConst(name: string, theme: Theme, hex: string): string {
  const [r, g, b, a] = rgba(hex);
  const tuple = `(0x${r.toString(16).toUpperCase().padStart(2, "0")}, 0x${g
    .toString(16)
    .toUpperCase()
    .padStart(2, "0")}, 0x${b.toString(16).toUpperCase().padStart(2, "0")}, 0x${a
    .toString(16)
    .toUpperCase()
    .padStart(2, "0")})`;
  return `/// ${theme} · ${hex}\npub const ${name}: (u8, u8, u8, u8) = ${tuple};\n`;
}

function generateRust(): string {
  const lines: string[] = [];
  for (const theme of ["light", "dark"] as const) {
    const group = tokens.semantic.native[theme];
    for (const [key, value] of Object.entries(group)) {
      const hex = resolveToken(value, theme);
      const name = `${key.replace(/-/g, "_").toUpperCase()}_${theme.toUpperCase()}`;
      lines.push(rustConst(name, theme, hex));
    }
  }
  return `${HEADER("//")}
// Native window and tray colors. CSS never consumes these; the shared UI
// reads the same values through tokens.css instead.
${lines.join("\n")}`;
}

function generateAndroid(): string {
  const accent = lightEntries.find(([key]) => key === "accent-bg");
  if (!accent) throw new Error('design/tokens.json: missing semantic token "accent-bg"');
  return `<?xml version="1.0" encoding="utf-8"?>
<!-- AUTO-GENERATED - do not edit.
     Source: design/tokens.json  ·  Generator: scripts/tokens/build.ts  ·  Run: pnpm tokens -->
<resources>
    <!-- Brand accent for the VPN foreground notification. -->
    <color name="ce_brand_accent">${accent[1]}</color>
</resources>
`;
}

function generateNativeJson(): string {
  const pick = (entries: [string, string][], key: string): string => {
    const found = entries.find(([name]) => name === key);
    if (!found) throw new Error(`design/tokens.json: missing semantic token "${key}"`);
    return found[1];
  };
  const theme = (entries: [string, string][]) => ({
    "page-background": pick(entries, "bg-page"),
    surface: pick(entries, "bg-surface"),
    "text-primary": pick(entries, "text-primary"),
    accent: pick(entries, "accent-bg"),
  });
  const doc = {
    $generated: "design/tokens.json via scripts/tokens/build.ts - do not edit",
    brand: pick(lightEntries, "accent-bg"),
    light: theme(lightEntries),
    dark: theme(darkEntries),
  };
  return `${JSON.stringify(doc, null, 2)}\n`;
}

const generated: { path: string; content: string }[] = [
  { path: outputs.css, content: generateCss() },
  { path: outputs.ts, content: generateTs() },
  { path: outputs.rust, content: generateRust() },
  { path: outputs.android, content: generateAndroid() },
  { path: outputs.nativeJson, content: generateNativeJson() },
];

// ---- write or check ------------------------------------------------------

const check: boolean = process.argv.includes("--check");
let stale = false;
for (const output of generated) {
  if (check) {
    let existing = "";
    try {
      existing = readFileSync(output.path, "utf8");
    } catch {
      // missing counts as stale
    }
    if (existing.replace(/\r\n/g, "\n") !== output.content) {
      console.error(`tokens: OUT OF DATE ${output.path} (run pnpm tokens)`);
      stale = true;
    }
  } else {
    mkdirSync(dirname(output.path), { recursive: true });
    writeFileSync(output.path, output.content, "utf8");
  }
}
if (check) {
  if (stale) process.exit(1);
  console.log("tokens: up to date");
} else {
  console.log(`tokens: wrote ${generated.length} files`);
}
