---
name: no-tests-trailer-skips-gate
description: a No-Tests trailer on the HEAD commit makes just dev-gate skip the test step for the whole uncommitted change
metadata:
  type: project
---

`just dev-gate` reads the `No-Tests:` trailer of the HEAD commit and skips tests ("tests: skipped by No-Tests trailer") even when the working tree holds untested production changes.

Seen 2026-12-16 (PR 373 fix round 2): a test-file move committed with `No-Tests:` made the next gate skip tests.

**Why:** a gate PASS with tests skipped proves nothing about the fix.

**How to apply:** never put `No-Tests:` on a test-only commit (tests are the change); if the gate prints "skipped by No-Tests trailer", recommit without it before trusting the PASS. Also: `in a worktree branch, just pre-pr` needs `--feature F<n>` and measures the whole PR against the 300 first-push cap; report instead of splitting a reviewed PR. Related: [[fix-round-in-worktree]].
