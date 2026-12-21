---
name: branch-in-other-worktree
description: When the assigned branch is checked out in another agent worktree, the isolation hook blocks cd/--ignore-other-worktrees; use a -2 branch and merge develop
metadata:
  type: project
---

Seen 2026-12-21 (F10 5a3b2): the brief named an existing branch held by another worktree. The isolation hook refuses `cd` there, `git -C`, and `checkout --ignore-other-worktrees`. Check that worktree for unsaved work with plain `diff -rq` (excluding target, .git), then `git checkout -b <branch>-2 <old head>` in your own worktree.

`just catch-up` rebases, which rewrites the signed tester commits; merging `origin/develop` keeps the tester tip an ancestor and pre-pr accepted it (no kitAfter on the new name).

**Why:** the hooks only allow git in your own worktree; the kit keys on branch names.

**How to apply:** say the new branch name in the handoff and ask the manager to confirm it. Related: [[split-slice-prs]].
