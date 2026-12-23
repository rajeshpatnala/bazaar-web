---
name: scratchpad-shared
description: The session scratchpad is shared with other agents; generic backup names (backtest.rs.bak) get overwritten, so a cp-restore can install another agent's file
metadata:
  type: feedback
---

During a guard proof (PR 349 fix round, 2026-12-15) my `cp` backup `scratchpad/backtest.rs.bak` was overwritten by another agent's backup of a different `backtest.rs`; restoring it put the wrong file in place.

**Why:** all agents of a session share one scratchpad directory.
**How to apply:** commit before a guard proof and restore with `git checkout -- <file>` (plain, single command), or use a unique backup name (branch + finding id). Check `git status -s` after every restore. See [[worktree-command-shape]].
