---
name: split-oversized-branch
description: How an over-cap live-path branch was split into PRs (F10 5a, 2026-12-18); background test runs break if the worktree switches branch
metadata:
  type: project
---

Seen 2026-12-18 (F10 slice 5a): the earlier branch was 885 counted (tester file not counted). Split: part 1 = config key + labels + types + ledger port, new branch `feat/F10-slice10-s5a1-...` from `just new-branch`, files taken with `git checkout <full-branch> -- <paths>`, plus a feature-record section (pre-pr refuses without a docs/features change). pre-pr on the unknown slice id "5a1" judged every other AC "cannot tell" and PASSED at 260 counted (PR 393).

**Why:** the build queue is one slot for all agents (waits of 30+ min), so every heavy run is costly.

**How to apply:** never switch branch in the worktree while a background cargo/nextest run is queued (it builds whatever is checked out); kill your own run first. Put the record section in the first part's commit. Related: [[fix-round-size-budget]], [[pre-pr-wrong-plan]].
