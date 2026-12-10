---
name: early-check-side-branch
description: merge-check "started-early slice caught up" false alarm from a local side branch of the same slice (e.g. <branch>-fin) whose tip is an ancestor of the PR head
metadata:
  type: feedback
---

kit.py early_checks (~9645) flags ANY local/origin work branch whose tip is an ancestor of the PR head but not of the
base. A developer's local scratch branch of the same slice (PR 279: feat/LIVE-s27b1-replay-store-fin, local only,
created from the PR line, both commits already in the PR head) trips it. `just catch-up` cannot fix it (nothing was
stacked; it says "nothing to do").

**Why:** 2026-12-10 PR 279; kit false alarm.
**How to apply:** check `git merge-base --is-ancestor <other> <head>` and its reflog; if it is the same slice's work,
report a kit false alarm to the manager. Clearing it means moving or removing that local ref (owner rule: never delete
branches, so the manager/owner chooses, e.g. `git branch -f <other> <head sha>`); never run it yourself.
