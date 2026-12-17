import { test } from "node:test";
import assert from "node:assert/strict";
import { validatePrTitle } from "./check-pr-title.ts";

test("valid Conventional Commits pass", () => {
  for (const title of [
    "feat(ui): add the profile editor",
    "fix(android): keep the mihomo AAR in the product build",
    "build(deps): bump typescript from 5.9.3 to 6.0.3",
    "ci: pin third-party actions",
    "docs: document the merge gate",
    "refactor(core)!: drop the legacy bridge",
  ]) {
    assert.deepEqual(validatePrTitle(title), [], title);
  }
});

test("non-conventional titles fail", () => {
  for (const title of ["update stuff", "feat add thing", "feat:", "feat(ui):", "Merge branch 'main'", ""]) {
    assert.notDeepEqual(validatePrTitle(title), [], title);
  }
});

test("non-English subjects fail", () => {
  assert.notDeepEqual(validatePrTitle("docs: 更新文档"), []);
  assert.notDeepEqual(validatePrTitle("修复: something"), []);
});
