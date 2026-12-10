---
name: stacked-pr-waits
description: an early-start (--after) branch cannot open its PR before the base PR merges; pre-pr refuses with FIX FIRST until `just catch-up`
metadata:
  type: project
---

`just new-branch <b> --after <base>` prints "Don't open the PR before that", and `just pre-pr` (even `--dry-run`) on that branch refuses with FIX FIRST until the base has merged and `just catch-up` has run. Seen 2026-12-11 (PR 320 split into `feat/LIVE-s9a1-held-symbols`): the coordinator asked for a stacked PR, but the owner rule forbids opening one over FIX FIRST.

**Why:** the owner rule is "the PR is not opened with FIX FIRST open"; the kit guards it for early starts.

**How to apply:** when asked for a stacked PR, build, gate, commit and push the branch, then hand back `checkpoint` saying the PR opens after the base merges (catch-up, gate, pre-pr, then `gh pr create`). Related: [[pre-pr-wrong-plan]], [[fix-round-size-budget]].
