---
name: continue-other-worktree
description: Continuing a dead agent's local-only branch from your own isolated worktree; measure size before finishing
metadata:
  type: project
---

Seen 2026-12-17 (F10 slice 5a): the brief said "continue in worktree X"; isolation refuses git there, and the branch was local-only (not on origin) and checked out in X. What worked: in my own worktree `git merge --ff-only <branch tip>` (my worktree branch sat on develop), copy X's loose files with `cp`, checkpoint-commit, `git push origin HEAD:refs/heads/<pr-branch>`. `just pre-pr` reads the current branch name, so on the worktree branch it cannot find the tester's files (counts them in full); pass `--feature/--slice` and subtract the tester file by hand.

**Why:** the inherited branch was already ~886 counted lines (prod ~560) against the 300 live-path cap; the previous developer never measured. Also the build slot (heavy_builds_at_once = 1) gave "no build slot within 30 min" twice.

**How to apply:** on any inherited branch run `git diff --numstat origin/develop...HEAD` first; if over the cap, report needs-decision with figures before spending build time. Related: [[fix-round-size-budget]], [[pre-pr-wrong-plan]].
