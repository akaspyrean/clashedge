#!/usr/bin/env node
// Merge gate (validation layer 4).
//
// Fails unless every job that the change classification requires succeeded.
// A skipped job is accepted only when the job contract says it was not
// required; a job skipped because a dependency failed is therefore a failure,
// not a pass. Missing, failed and cancelled jobs always fail.
//
// Inputs (environment):
//   GATE_EVENT          github.event_name
//   GATE_CLASSIFICATION JSON produced by scripts/ci/classify-changes.ts
//   GATE_RESULTS        ${{ toJSON(needs) }}

import { appendFileSync } from "node:fs";
import { GATE_JOBS, expectedJobs } from "./job-contract.ts";
import type { GateJob } from "./job-contract.ts";
import { isMain } from "./classify-changes.ts";
import type { Classification } from "./classify-changes.ts";

export interface JobResult {
  result?: string;
  outputs?: Record<string, string>;
}

export interface GateInput {
  event: string;
  classification: Classification | null;
  results: Record<string, JobResult>;
}

export interface GateRow {
  job: string;
  result: string;
  required: boolean;
  verdict: "pass" | "fail";
}

export interface GateVerdict {
  ok: boolean;
  rows: GateRow[];
  notes: string[];
  failures: string[];
}

export function evaluateGate(input: GateInput): GateVerdict {
  const required = expectedJobs(input.classification?.impact ?? null, input.event);
  const rows: GateRow[] = [];
  const notes: string[] = [];
  const failures: string[] = [];

  if (!input.classification) {
    notes.push("impact analysis unavailable: every job is treated as required");
  } else if (input.classification.full) {
    notes.push("impact analysis requested full validation");
  }
  if (input.classification && input.classification.event !== input.event) {
    failures.push(`event mismatch: classification was produced for '${input.classification.event}' but the gate runs for '${input.event}'`);
  }

  for (const job of GATE_JOBS) {
    const result = input.results[job]?.result ?? "missing";
    const isRequired = required[job];
    const pass = result === "success" || (!isRequired && result === "skipped");
    rows.push({ job, result, required: isRequired, verdict: pass ? "pass" : "fail" });
    if (!pass) {
      failures.push(
        result === "skipped"
          ? `${job}: skipped although the change classification requires it`
          : `${job}: ${result}${isRequired ? " (required)" : ""}`,
      );
    }
  }

  const known = new Set<string>(GATE_JOBS);
  for (const job of Object.keys(input.results)) {
    if (!known.has(job)) failures.push(`unexpected job in the needs graph: ${job} (update the gate contract)`);
  }

  return { ok: failures.length === 0, rows, notes, failures };
}

export function renderSummary(verdict: GateVerdict, input: GateInput): string {
  const lines = ["## Merge gate", "", `event: \`${input.event}\``, ""];
  lines.push("| job | result | required | verdict |", "|---|---|---|---|");
  for (const row of verdict.rows) {
    lines.push(`| ${row.job} | ${row.result} | ${row.required} | ${row.verdict === "pass" ? "✅" : "❌"} |`);
  }
  if (verdict.notes.length > 0) {
    lines.push("", "### Notes", ...verdict.notes.map((note) => `- ${note}`));
  }
  if (verdict.failures.length > 0) {
    lines.push("", "### Failures", ...verdict.failures.map((failure) => `- ${failure}`));
  }
  lines.push("", verdict.ok ? "**Gate passed.**" : "**Gate failed: this pull request must not be merged.**");
  return lines.join("\n") + "\n";
}

function parseJson<T>(raw: string | undefined): T | null {
  if (!raw) return null;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return null;
  }
}

function main(): void {
  const input: GateInput = {
    event: process.env.GATE_EVENT ?? "unknown",
    classification: parseJson<Classification>(process.env.GATE_CLASSIFICATION),
    results: parseJson<Record<string, JobResult>>(process.env.GATE_RESULTS) ?? {},
  };
  const verdict = evaluateGate(input);
  const summary = renderSummary(verdict, input);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
  console.log(summary);
  if (!verdict.ok) process.exitCode = 1;
}

if (isMain(import.meta.url)) main();
