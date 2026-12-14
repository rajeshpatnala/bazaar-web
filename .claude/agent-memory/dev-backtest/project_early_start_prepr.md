---
name: early-start-prepr-block
description: Branching from an unmerged tester branch (--after) makes just pre-pr and catch-up refuse until it merges; also the cli plain-open guard test
metadata:
  type: project
---

`just pre-pr` refuses (FIX FIRST) on a branch created with `--after test/...` until that tester branch has merged; `just catch-up` says "not merged yet". Don't work around it: finish, gate, commit locally, hand back as checkpoint asking the manager to merge the tests branch.

**Why:** seen on F9E 15b0 (2026-12-12); the kit enforces catch-up before any PR.
**How to apply:** budget for a second launch (catch-up + pre-pr + push). Also: `crates/cli/tests/compose.rs` flags any `SqliteStore::open_*` in cli/src except allowed variants — a new store open needs that guard updated and named for security review.
