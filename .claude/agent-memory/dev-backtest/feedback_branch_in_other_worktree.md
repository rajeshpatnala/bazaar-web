---
name: branch-in-other-worktree
description: When the brief says "use your earlier branch" but it is checked out in another (idle) worktree, create a suffixed branch instead
metadata:
  type: feedback
---

If `git worktree list` shows the named branch checked out in another agent's worktree, do not use
`--ignore-other-worktrees` (it leaves that worktree looking reverted); create `<name>-b` with
`just new-branch` from the same base and say so in the handoff.

**Why:** F9E 15a (2026-12-12): feat/F9E-evidence-s15a-wf-records was held by worktree agent-a0f53b1d...;
git -C into it is refused by the isolation guard.
**How to apply:** check `git worktree list | rg <branch>` before switching; also check tester tests compile
against current develop (struct literals drift, e.g. `RunOutput.order_cap_skips`).
