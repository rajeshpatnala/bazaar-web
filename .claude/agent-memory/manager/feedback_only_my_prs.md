---
name: only-my-prs
description: Owner: manager tracks and works only PRs this session creates (F9E evidence slices); ignore other sessions' PRs
metadata:
  type: feedback
---

Track and act only on the PRs this session creates (the F9E evidence slices: 13a PR 265, 14a PR 264, and later F9E slices). Do not review, fix, ship or ask the owner about other sessions' PRs (e.g. 262 kill-count, 263 kit, 261, 259).

**Why:** owner said twice on 2026-12-07 "this is very important"; other sessions own those PRs.
**How to apply:** when `just next` lists other PRs, skip them. Keep a "my PRs" list in `.agents/board.md`.
