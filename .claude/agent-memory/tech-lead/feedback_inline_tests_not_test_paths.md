---
name: inline-tests-not-test-paths
description: Kit counts only stack.json test_globs paths as tests; inline #[cfg(test)] tests and *_test.rs in src fail take-tests and save-review Verify-by; kit-native fix is a tests/ dir module
metadata:
  type: feedback
---

`.agents/stack.json` test_check.test_globs (path-only; overrides kit defaults) has `**/tests/**/*.rs` but no `*_test.*`
and nothing for inline `#[cfg(test)]` modules. Effects: `just take-tests` refuses a tester file `src/.../x_test.rs`;
`save-review` refuses "fixed" when the Verify-by test is an inline test in `src/foo.rs` (verify_by_missing scans only
test-glob files). Seen 2026-12-06 on LIVE slice 3 and PR 252 (RISK-252-2).

**Why:** kit test detection is by path; a test_globs change is the owner's (rule file), never mine.
**How to apply:** route = put the test in a `tests/` directory module: `mod late_conflict;` inside the inline
`mod tests {}` of `src/foo.rs` resolves to `src/foo/tests/late_conflict.rs` (matches the glob, `use super::*` still
works); for a top-level file use `#[cfg(test)] #[path = "foo/tests/x.rs"] mod x;`. Never hand-close the row (see
[[review-file-edits]]). Raise the systemic gap to the manager as an owner question.
