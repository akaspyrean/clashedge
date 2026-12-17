#!/usr/bin/env node
// Post-merge evidence reuse (validation layer 1).
//
// A push to main may skip re-validation only when the merged tree is
// byte-identical to a pull-request head whose `validate-merge` check already
// succeeded. Anything unprovable falls back to normal validation.
//
// Runs only on push events, inside the `changes` job. Never fails the job:
// any error yields reuse=false.

import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

export interface EvidenceFacts {
  prMerged: boolean;
  prBaseRef: string | null;
  mergedTreeSha: string | null;
  prHeadTreeSha: string | null;
  checkAppSlug: string | null;
  validateMergeConclusion: string | null;
}

export interface EvidenceDecision {
  reuse: boolean;
  reason: string;
}

// Pure so the decision rules are testable without GitHub.
export function canReuseValidation(facts: EvidenceFacts): EvidenceDecision {
  if (!facts.prMerged) return { reuse: false, reason: "the pull request is not merged" };
  if (facts.prBaseRef !== "main") {
    return { reuse: false, reason: `the pull request targeted '${facts.prBaseRef ?? "unknown"}', not main` };
  }
  if (!facts.mergedTreeSha) return { reuse: false, reason: "merged tree SHA unavailable" };
  if (!facts.prHeadTreeSha) return { reuse: false, reason: "PR head tree SHA unavailable" };
  if (facts.mergedTreeSha !== facts.prHeadTreeSha) {
    return { reuse: false, reason: "the merged tree differs from the validated PR head" };
  }
  if (facts.checkAppSlug !== "github-actions") {
    return { reuse: false, reason: "validate-merge was not produced by GitHub Actions" };
  }
  if (facts.validateMergeConclusion !== "success") {
    return { reuse: false, reason: `validate-merge concluded '${facts.validateMergeConclusion ?? "missing"}'` };
  }
  return {
    reuse: true,
    reason: "the merged tree is identical to a PR head whose validate-merge check succeeded",
  };
}

function gh(...args: string[]): string {
  return execFileSync("gh", args, { encoding: "utf8", maxBuffer: 20 * 1024 * 1024 }).trim();
}

function main(): void {
  let decision: EvidenceDecision = { reuse: false, reason: "not evaluated" };
  try {
    const eventPath = process.env.GITHUB_EVENT_PATH;
    const repo = process.env.GITHUB_REPOSITORY;
    if (!eventPath || !repo) throw new Error("GITHUB_EVENT_PATH / GITHUB_REPOSITORY are missing");
    const event = JSON.parse(readFileSync(eventPath, "utf8")) as {
      head_commit?: { message?: string };
      after?: string;
    };
    const message = event.head_commit?.message ?? "";
    const after = event.after ?? "";
    const match = message.match(/\(#(\d+)\)/);
    if (!match || !after) {
      decision = { reuse: false, reason: "no merged pull request found in the commit message" };
    } else {
      const prNumber = match[1];
      const pr = JSON.parse(gh("api", `repos/${repo}/pulls/${prNumber}`)) as {
        merged: boolean;
        base: { ref: string };
        head: { sha: string };
      };
      const mergedTreeSha = gh("api", `repos/${repo}/commits/${after}`, "--jq", ".commit.tree.sha") || null;
      const prHeadTreeSha = gh("api", `repos/${repo}/commits/${pr.head.sha}`, "--jq", ".commit.tree.sha") || null;
      const checkRuns = JSON.parse(
        gh("api", "--method", "GET", `repos/${repo}/commits/${pr.head.sha}/check-runs`, "-f", "per_page=100"),
      ) as { check_runs: Array<{ name: string; conclusion: string | null; app: { slug: string | null } }> };
      const gate = checkRuns.check_runs.find((check) => check.name === "validate-merge");
      decision = canReuseValidation({
        prMerged: pr.merged === true,
        prBaseRef: pr.base?.ref ?? null,
        mergedTreeSha,
        prHeadTreeSha,
        checkAppSlug: gate?.app?.slug ?? null,
        validateMergeConclusion: gate?.conclusion ?? null,
      });
    }
  } catch (error) {
    decision = { reuse: false, reason: `evidence check failed: ${String(error)}` };
  }
  console.log(`reuse=${decision.reuse}: ${decision.reason}`);
  if (process.env.GITHUB_OUTPUT) {
    appendFileSync(process.env.GITHUB_OUTPUT, `reuse=${decision.reuse}\nreason=${decision.reason}\n`);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
