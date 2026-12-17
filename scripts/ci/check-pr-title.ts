#!/usr/bin/env node
// PR titles are the merge commits on main: they must be English
// Conventional Commits. The subject is restricted to printable ASCII so a
// Chinese title cannot slip through.

import { pathToFileURL } from "node:url";

const TYPES = "build|chore|ci|docs|feat|fix|perf|refactor|revert|style|test";
const TITLE = new RegExp(`^(${TYPES})(\\([a-z0-9._/-]+\\))?!?: [\\x20-\\x7E]+$`);

export function validatePrTitle(title: string): string[] {
  if (title.trim() === "") return ["PR title is empty"];
  if (!TITLE.test(title)) {
    return [
      "PR title must be an English Conventional Commit, e.g. 'fix(android): keep the AAR in the product build'",
      `got: ${title}`,
    ];
  }
  return [];
}

function main(): void {
  const title = process.env.PR_TITLE ?? "";
  const errors = validatePrTitle(title);
  if (errors.length > 0) {
    for (const error of errors) console.error(`::error::${error}`);
    process.exitCode = 1;
  } else {
    console.log(`PR title ok: ${title}`);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
