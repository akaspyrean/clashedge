import { test } from "node:test";
import assert from "node:assert/strict";
import { findUnpinnedUses } from "./check-actions-pinned.ts";

const check = (content: string) => findUnpinnedUses([{ file: "workflow.yml", content }]);

test("a commit SHA pin passes", () => {
  assert.deepEqual(check("      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1"), []);
});

test("a tag or branch fails", () => {
  assert.equal(check("      - uses: dorny/paths-filter@v4").length, 1);
  assert.equal(check("      - uses: actions/checkout@main").length, 1);
});

test("a short SHA fails", () => {
  assert.equal(check("      - uses: actions/checkout@3d3c42e").length, 1);
});

test("local and docker actions are exempt", () => {
  assert.deepEqual(
    check(["      - uses: ./.github/workflows/reusable.yml", "      - uses: docker://alpine:3.20"].join("\n")),
    [],
  );
});

test("uses inside a comment is ignored", () => {
  assert.deepEqual(check("      # - uses: actions/checkout@v7"), []);
});
