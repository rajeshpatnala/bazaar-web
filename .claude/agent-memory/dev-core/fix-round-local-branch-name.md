---
name: fix-round-local-branch-name
description: When a PR branch is locked in another worktree, name the local fix branch with the same feature and slice id or pre-pr refuses on size
metadata:
  type: project
---

If the PR branch is checked out elsewhere, make the local branch `<type>/<id>-s<n>-<slug>-r1` and push with `git push origin HEAD:<pr branch>`.

**Why:** `just pre-pr` finds the tester's branch from the slice id in the local branch name. A name without it (`fix-round/pr315`) counted the tester's files too (615 vs 297, cap 300) and refused.

**How to apply:** any fix round started from a fresh worktree.
