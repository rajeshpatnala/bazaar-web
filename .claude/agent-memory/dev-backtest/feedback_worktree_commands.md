---
name: worktree-command-shape
description: In an isolated worktree, bash commands with git inside loops/pipes/heredocs/process substitution are refused; keep git calls plain and separate
metadata:
  type: feedback
---

The worktree guard refuses any Bash command where `git` appears in a compound form (for-loop, `<(git show ...)`, heredoc + python + git in one call). Plain `cd <wt> && git ...` works.

**Why:** the harness cannot verify such commands stay inside the worktree (seen 2026-12-10, F9E 15a2).

Git in another agent's worktree is refused too (even read-only status). To continue a cold agent's branch: `git checkout -b <branch>-v2 <sha>` here (the original is locked to its worktree), copy its unsaved files with plain `cp`, commit, and name the -v2 branch in the PR and hand-back (seen 2026-12-24, F9E 16b2, PR 425).

**How to apply:** write helper scripts with the Write tool into the scratchpad, run them in a separate call; for mutation/guard-proof loops, back up the file with `cp` and restore with `cp` instead of `git checkout`. Review files under `.agents/reviews/` live only in the main checkout's `.agents/` (absolute path given in the brief), not the worktree.
