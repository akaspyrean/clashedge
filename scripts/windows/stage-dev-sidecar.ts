// scripts/windows/stage-dev-sidecar.ts - stage the local mihomo core for `tauri dev`.
//
// `tauri dev` builds to target/debug and looks for the core in
// target/debug/sidecar/ (get_mihomo_path candidates 1/2). Cargo does not put it
// there and `cargo clean` removes it, so this script idempotently fills it from
// build/assets/staging (missing assets only warn, never block dev startup).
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
      if (statSync(dst).size === s.size) continue; // already in place (even while running)
    } catch {
      // destination missing: copy below
    }
    mkdirSync(sidecar, { recursive: true });
    copyFileSync(src, dst);
    copied += 1;
  } catch (error) {
    console.warn(`[stage-dev-sidecar] skip ${src}: ${(error as Error).message}`);
  }
}
if (copied > 0) console.log(`[stage-dev-sidecar] staged ${copied} file(s) -> ${sidecar}`);
