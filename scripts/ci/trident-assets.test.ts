import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const tokens = JSON.parse(readFileSync(resolve(root, "design/tokens.json"), "utf8"));
const master = readFileSync(resolve(root, "shared/ui/src/assets/clashedge-brand.svg"), "utf8");
const report = readFileSync(resolve(root, "docs/trident-contrast-report.md"), "utf8");

function relativeLuminance(hex: string): number {
  const channel = (offset: number) => {
    const value = parseInt(hex.slice(offset, offset + 2), 16) / 255;
    return value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5);
}

function contrastRatio(foreground: string, background: string): number {
  const a = relativeLuminance(foreground);
  const b = relativeLuminance(background);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

function pngSize(path: string): [number, number] {
  const bytes = readFileSync(path);
  assert.equal(bytes.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
  return [bytes.readUInt32BE(16), bytes.readUInt32BE(20)];
}

test("master SVG keeps a single geometry and fixed brand background without embedded bitmaps", () => {
  assert.equal((master.match(/<rect\b/g) ?? []).length, 1);
  assert.equal((master.match(/<path\b/g) ?? []).length, 1);
  assert.match(master, /<rect[^>]*fill="#2465F0"/);
  assert.match(master, /<path id="proxy-status-trident"/);
  assert.doesNotMatch(master, /<image\b|data:image|proxy-status-drop/);
  assert.equal(tokens.primitive.color.trident["brand-background"], "#2465F0");
});

test("five state previews and required multi-size assets exist with exact dimensions", () => {
  const states = tokens.primitive.color.trident.status;
  assert.deepEqual(Object.keys(states).sort(), ["direct", "error", "global", "rule", "stopped"]);
  for (const state of Object.keys(states)) {
    assert.equal(pngSize(resolve(root, `design/brand/trident-states/${state}.png`)).join("x"), "256x256");
  }
  for (const size of [16, 20, 24, 32, 48, 256, 512]) {
    assert.equal(pngSize(resolve(root, `design/brand/trident-sizes/${size}x${size}.png`)).join("x"), `${size}x${size}`);
  }
});

test("contrast report matches WCAG ratios for confirmed state colours", () => {
  const background = tokens.primitive.color.trident["brand-background"];
  const expected: Record<string, [string, number]> = {
    stopped: ["#D3D6DC", 3.44],
    rule: ["#A6FF50", 4.06],
    global: ["#FFF200", 4.28],
    direct: ["#FFFFFF", 5.01],
    error: ["#FFDFDF", 4.02],
  };
  for (const [state, [hex, ratio]] of Object.entries(expected)) {
    assert.equal(tokens.primitive.color.trident.status[state], hex);
    assert.equal(contrastRatio(hex, background).toFixed(2), ratio.toFixed(2));
    assert.ok(report.includes(`${hex}`.toUpperCase()) || report.includes(`${hex}`.slice(1)));
    assert.ok(report.includes(ratio.toFixed(2)));
  }
});
