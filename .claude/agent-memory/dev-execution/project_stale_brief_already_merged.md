---
name: stale-brief-already-merged
description: A "finish and open the PR" brief may name a branch whose PR already merged; check gh pr view on the head branch before any work
metadata:
  type: project
---

Seen 2026-12-16 (F10 slice 3b): brief said "finish cap-executor at 0ddffd7c and open its PR"; the local ref was 6 behind origin, and PR 373 (head 6903938c, fix rounds included) had already been squash-merged into develop. `just handover` also refused because the old worktree had only an uncommitted agent MEMORY.md.

**Why:** the manager's brief can lag the remote by a whole fix round and merge; redoing the work would duplicate a merged PR.

**How to apply:** first run `git fetch`, `git branch -a -v --list '*<slug>*'` and `gh pr list --state all --head <branch>`; if merged, verify the owner answers in the brief are reflected on develop and report done/no-op instead of building. Related: [[pre-pr-branch-held]], [[fix-round-in-worktree]].
