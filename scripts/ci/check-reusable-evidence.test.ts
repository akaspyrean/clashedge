import { test } from "node:test";
import assert from "node:assert/strict";
import { canReuseValidation } from "./check-reusable-evidence.ts";
import type { EvidenceFacts } from "./check-reusable-evidence.ts";

const VALID: EvidenceFacts = {
  prMerged: true,
  prBaseRef: "main",
  mergedTreeSha: "tree-1",
  prHeadTreeSha: "tree-1",
  checkAppSlug: "github-actions",
  validateMergeConclusion: "success",
};

const check = (overrides: Partial<EvidenceFacts>) => canReuseValidation({ ...VALID, ...overrides });

test("an identical tree with a successful gate is reusable", () => {
  assert.equal(check({}).reuse, true);
});

test("a different merged tree is never reusable", () => {
  assert.equal(check({ mergedTreeSha: "tree-2" }).reuse, false);
});

test("a failed, cancelled or missing gate is never reusable", () => {
  for (const conclusion of ["failure", "cancelled", "skipped", null]) {
    assert.equal(check({ validateMergeConclusion: conclusion }).reuse, false, String(conclusion));
  }
});

test("a check from another app is not trusted", () => {
  assert.equal(check({ checkAppSlug: "evil-app" }).reuse, false);
  assert.equal(check({ checkAppSlug: null }).reuse, false);
});

test("an unmerged or non-main pull request is never reusable", () => {
  assert.equal(check({ prMerged: false }).reuse, false);
  assert.equal(check({ prBaseRef: "release" }).reuse, false);
});

test("missing tree data falls back to full validation", () => {
  assert.equal(check({ mergedTreeSha: null }).reuse, false);
  assert.equal(check({ prHeadTreeSha: null }).reuse, false);
});
