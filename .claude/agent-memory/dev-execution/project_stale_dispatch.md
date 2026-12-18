---
name: stale-dispatch
description: A slice can be dispatched after it already merged; check for an existing branch and PR before building
metadata:
  type: project
---

Seen 2026-12-18 (F10 slice 4c): dispatched to build 4c, but `feat/F10-slice10-s4c-pre-open-no-latch` was already merged as PR 389 (squash e3a55def in develop), with the agreed tests in `crates/server/tests/breaker_pre_open.rs`.

**Why:** the plan brief's status line still showed the older "code on branch" text; a rebuild would duplicate merged work.

**How to apply:** before `just new-branch`, run `git branch -a | grep <slice-id>` and `gh pr list --state all --head <branch>`; if the slice's PR is merged, hand back `blocked` naming the PR and squash commit, build nothing. Related: [[fix-round-in-worktree]].
