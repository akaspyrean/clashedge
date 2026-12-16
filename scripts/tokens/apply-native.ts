/**
 * Apply the generated design tokens to the native mobile projects.
 *
 * `tauri ios init` / `tauri android init` create the native projects
 * (gitignored), so their launch visuals are patched in CI from the single
 * token source instead of being hand-maintained per platform. Input is the
 * generated `design/generated/native-tokens.json`; this script never reads the
 * raw tokens.json and never invents a colour.
 *
 * Usage:
 *   node scripts/tokens/apply-native.ts --platform ios     --project-dir gen/apple
 *   node scripts/tokens/apply-native.ts --platform android --project-dir gen/android
 */
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

interface NativeTheme {
  "page-background": string;
  [key: string]: string;
}
interface NativeTokens {
  light: NativeTheme;
  dark: NativeTheme;
}

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

function fail(message: string): never {
  console.error(`apply-native: ${message}`);
  process.exit(1);
}

function arg(flag: string): string | undefined {
  const index = process.argv.indexOf(flag);
  return index >= 0 ? process.argv[index + 1] : undefined;
}

function loadTokens(path: string): NativeTokens {
  let tokens: NativeTokens;
  try {
    tokens = JSON.parse(readFileSync(path, "utf8")) as NativeTokens;
  } catch (error) {
    fail(`cannot read generated tokens ${path}: ${String(error)}`);
  }
  for (const theme of ["light", "dark"] as const) {
    if (!tokens[theme] || !tokens[theme]["page-background"]) {
      fail(`${path} is missing ${theme}.page-background`);
    }
  }
  return tokens;
}

function srgbComponents(hexColor: string): Record<string, string> {
  const match = /^#([0-9A-Fa-f]{6})$/.exec(hexColor.trim());
  if (!match) fail(`expected #RRGGBB, got '${hexColor}'`);
  const digits = match![1];
  return {
    red: `0x${digits.slice(0, 2).toUpperCase()}`,
    green: `0x${digits.slice(2, 4).toUpperCase()}`,
    blue: `0x${digits.slice(4, 6).toUpperCase()}`,
    alpha: "1.000",
  };
}

function writeLf(path: string, content: string): void {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, content.replace(/\r\n/g, "\n"), "utf8");
}

// ---- iOS -------------------------------------------------------------------

function patchIos(projectDir: string, tokens: NativeTokens): void {
  const storyboard = join(projectDir, "LaunchScreen.storyboard");
  const text = readFileSync(storyboard, "utf8");
  const named = text.replace(
    /<color key="backgroundColor"[^>]*\/>/,
    '<color key="backgroundColor" name="LaunchBackground"/>',
  );
  if (named === text) {
    fail(`${storyboard}: expected exactly one background color, found 0`);
  }
  // The system color resource is unused once the named color is referenced.
  const patched = named.replace(/\s*<resources>[\s\S]*?<\/resources>/, "");
  writeLf(storyboard, patched);

  const colorset = join(projectDir, "Assets.xcassets", "LaunchBackground.colorset");
  const contents = {
    colors: [
      {
        color: {
          "color-space": "srgb",
          components: srgbComponents(tokens.light["page-background"]),
        },
        idiom: "universal",
      },
      {
        appearances: [{ appearance: "luminosity", value: "dark" }],
        color: {
          "color-space": "srgb",
          components: srgbComponents(tokens.dark["page-background"]),
        },
        idiom: "universal",
      },
    ],
    info: { author: "xcode", version: 1 },
  };
  writeLf(join(colorset, "Contents.json"), `${JSON.stringify(contents, null, 2)}\n`);
  console.log(
    `apply-native: iOS launch background -> ${tokens.light["page-background"]} / ${tokens.dark["page-background"]}`,
  );
}

// ---- Android ---------------------------------------------------------------

function upsertColor(xml: string, name: string, value: string): string {
  const pattern = new RegExp(`(<color name="${name}">)[^<]*(</color>)`);
  if (pattern.test(xml)) {
    return xml.replace(pattern, `$1${value}$2`);
  }
  return xml.replace(
    "</resources>",
    `    <color name="${name}">${value}</color>\n</resources>`,
  );
}

function ensureThemeItem(xml: string, item: string): string {
  const name = /<item name="([^"]+)"/.exec(item)?.[1];
  if (!name) fail(`cannot read the item name from ${item}`);
  const pattern = new RegExp(`<item name="${name}">[^<]*</item>`);
  if (pattern.test(xml)) {
    return xml.replace(pattern, item);
  }
  if (!xml.includes("</style>")) fail("themes.xml has no </style> to insert into");
  return xml.replace("</style>", `    ${item}\n    </style>`);
}

function patchAndroid(projectDir: string, tokens: NativeTokens): void {
  const res = join(projectDir, "app", "src", "main", "res");
  const colors = join(res, "values", "colors.xml");
  writeLf(
    colors,
    upsertColor(readFileSync(colors, "utf8"), "ce_launch_background", tokens.light["page-background"]),
  );

  const night = join(res, "values-night", "colors.xml");
  let nightText = '<?xml version="1.0" encoding="utf-8"?>\n<resources>\n</resources>\n';
  try {
    nightText = readFileSync(night, "utf8");
  } catch {
    // First run: the values-night directory is created by writeLf.
  }
  writeLf(
    night,
    upsertColor(nightText, "ce_launch_background", tokens.dark["page-background"]),
  );

  const themes = join(res, "values", "themes.xml");
  let themeText = readFileSync(themes, "utf8");
  themeText = ensureThemeItem(
    themeText,
    '<item name="android:windowBackground">@color/ce_launch_background</item>',
  );
  themeText = ensureThemeItem(
    themeText,
    '<item name="android:windowSplashScreenBackground">@color/ce_launch_background</item>',
  );
  writeLf(themes, themeText);
  console.log(
    `apply-native: Android launch background -> ${tokens.light["page-background"]} / ${tokens.dark["page-background"]}`,
  );
}

const platform = arg("--platform");
const projectDir = arg("--project-dir");
if (platform !== "ios" && platform !== "android") {
  fail("--platform must be ios or android");
}
if (!projectDir) fail("--project-dir is required");
const tokens = loadTokens(
  arg("--tokens") ?? resolve(root, "design", "generated", "native-tokens.json"),
);
if (platform === "ios") {
  patchIos(projectDir, tokens);
} else {
  patchAndroid(projectDir, tokens);
}
