import { copyFileSync, mkdirSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot: string = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const staging: string = join(repoRoot, "build", "assets", "staging");
const sidecar: string = join(repoRoot, "apps", "windows", "src-tauri", "target", "debug", "sidecar");

const files: Array<[string, string]> = [
  [join(staging, "mihomo", "clash-edge-core.exe"), join(sidecar, "clash-edge-core.exe")],
  [join(staging, "wintun", "wintun.dll"), join(sidecar, "wintun.dll")],
];

let copied = 0;
for (const [src, dst] of files) {
  try {
    const s = statSync(src);
    try {
      if (statSync(dst).size === s.size) continue;
    } catch {
    }
    mkdirSync(sidecar, { recursive: true });
    copyFileSync(src, dst);
    copied += 1;
  } catch (error) {
    console.warn(`[stage-dev-sidecar] skip ${src}: ${(error as Error).message}`);
  }
}
if (copied > 0) console.log(`[stage-dev-sidecar] staged ${copied} file(s) -> ${sidecar}`);
