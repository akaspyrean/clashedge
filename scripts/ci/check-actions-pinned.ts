#!/usr/bin/env node
// Governance check: every third-party GitHub Action must be pinned to an
// immutable commit SHA. Tags and branches can be moved; a SHA cannot.

import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

export interface UnpinnedUse {
  file: string;
  line: number;
  value: string;
}

export function findUnpinnedUses(files: Array<{ file: string; content: string }>): UnpinnedUse[] {
  const problems: UnpinnedUse[] = [];
  for (const { file, content } of files) {
    content.split(/\r?\n/).forEach((line, index) => {
      const match = line.match(/^\s*(?:-\s*)?uses:\s*([^\s#]+)/);
      if (!match) return;
      const value = match[1];
      // Local composite actions and docker references are not tag-pinned.
      if (value.startsWith("./") || value.startsWith("docker://")) return;
      if (!/@[0-9a-f]{40}$/.test(value)) {
        problems.push({ file, line: index + 1, value });
      }
    });
  }
  return problems;
}

export function collectWorkflowFiles(root: string): Array<{ file: string; content: string }> {
  const dir = join(root, ".github", "workflows");
  return readdirSync(dir)
    .filter((name) => name.endsWith(".yml") || name.endsWith(".yaml"))
    .sort()
    .map((name) => ({ file: join(dir, name), content: readFileSync(join(dir, name), "utf8") }));
}

function main(): void {
  const problems = findUnpinnedUses(collectWorkflowFiles(process.cwd()));
  if (problems.length > 0) {
    for (const problem of problems) {
      console.error(`::error file=${problem.file},line=${problem.line}::action is not pinned to a commit SHA: ${problem.value}`);
    }
    process.exitCode = 1;
  } else {
    console.log("all third-party actions are pinned to commit SHAs");
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
