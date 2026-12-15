---
name: worktree-cleanup-after-merge
description: Owner wants merged PRs' worktrees removed right after each merge, also in offline mode (2026-12-15)
metadata:
  type: feedback
---

Owner: "make sure to delete the worktrees of the merged PR" and "use this rule in the offline mode, keep deleting the worktrees, as soon as the PR is merged" (2026-12-15).

**Why:** old worktrees pile up (63 seen). Same idea as [[feedback-merge-first-clean-worktrees]].

**How to apply:** after every `just ship`, run `just worktree-clean` (it keeps worktrees in use or with unmerged work). Worktrees only, never branches ([[feedback-keep-merged-branches]]). Don't redirect its output to /tmp (write-scope hook blocks it); pipe through grep.
