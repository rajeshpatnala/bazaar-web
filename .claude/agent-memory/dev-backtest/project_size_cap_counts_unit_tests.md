---
name: size-cap-counts-unit-tests
description: pre-pr's 300-line cap on money/live paths counts the developer's own unit tests (only tester files are excluded); budget for them up front
metadata:
  type: project
---

`just pre-pr` counts developer unit tests (e.g. `src/**/tests.rs`) toward the 300-line first-push cap on money/live paths (crates/cli/src/commands/* counts as one). Only the tester's agreed test files are excluded. In F9E-evidence 15b0 (2026-12-12), ~250 production lines plus ~115 unit-test lines came to 363, which is FIX FIRST.

**Why:** the cap is the owner's rule (300 on first push, 375 after a review), and the manager said "stop at 300 and tell me".

**How to apply:** estimate prod plus unit-test lines before building. If an agreed tester test needs extra production code (as the NoBars symbol probe did), flag the size early. Never push over the cap; hand back `checkpoint` with the commit committed locally and the split options.
