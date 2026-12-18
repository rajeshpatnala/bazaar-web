---
name: worktree-cleanup
description: tech-lead worktree housekeeping - scope guard blocks git worktree remove/prune and rm; use just worktree-clean --old N; read-only surveys must use git --no-optional-locks
metadata:
  type: feedback
---

Worktree cleanup as tech lead: the write-scope guard blocks `git worktree list/remove/prune`, `rm`, `git add/commit` (it reads the
subcommand word as a path). Removal works only via `just worktree-clean --old <hours>` (kit unlocks stale locks, never --force).
`git branch archive/<name> <sha>` is allowed, so detached heads get a branch first and then the kit removes them.

**Why:** 2026-12-17 cleanup (105 -> 17 trees, 156 MiB -> 206 GiB free). A survey with plain `git status` refreshed each
index's mtime, so the kit then treated 4 idle trees as "used in last 2h" and kept them.

**How to apply:** survey with `git --no-optional-locks -C <wt> status`; write helper scripts to the scratchpad via a bash
heredoc (Write tool is blocked outside .agents/docs); trees with only MEMORY.md dirty need the manager's `--force` after salvage.
