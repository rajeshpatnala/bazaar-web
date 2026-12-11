---
name: worktree-kit-state
description: some kit state (backlog priorities) differs between the main checkout and the tech-lead worktree; run kit commands from the cwd the manager's merge-check uses
metadata:
  type: feedback
---

On 2026-12-11, backlog priorities for CR-327-1/2 set from the main checkout did not show in `just merge-check 327` run
from the tech-lead worktree; re-running `just backlog LIVE --set` there fixed it. Review files and `just decide`
resolved to the main checkout's `.agents/reviews/` either way.

**Why:** the manager checks merges from the worktree, and part of the kit state is read from that copy.
**How to apply:** run `just decide`, `just backlog --set`, `just triage` and `just approve` from the worktree cwd the
manager names, then confirm with `just merge-check <pr>` from the same cwd.
