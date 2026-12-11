---
name: merge-first-clean-worktrees
description: Owner wants open PRs merged as top priority and worktrees removed as soon as their PR merges
metadata:
  type: feedback
---

A raised PR is the top priority: get it reviewed, fixed and merged before starting new work. As soon as it merges, clean up its worktree. Exception: a PR that depends on other changes can wait for them (owner, same day).

**Why:** the owner asked for this directly (2026-12-10).

**How to apply:** at each decision point handle open PRs first (reviews, fix rounds, ship). After every `just ship`, check the merged branch's worktree is gone and sweep leftovers. Remove only the worktree; branches are never deleted ([[feedback_keep_merged_branches]]).
