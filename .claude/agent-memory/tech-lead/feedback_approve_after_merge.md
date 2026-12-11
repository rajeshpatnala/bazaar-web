---
name: approve-after-develop-merge
description: just approve refuses when any review file (incl. tests-*.md) is at an older commit, even if later commits are clean develop merges; prove with patch-id, then the stale reviewer re-saves
metadata:
  type: feedback
---

`just approve <pr>` checks every review file's `Commit:` against the head. A clean develop merge after the reviews still blocks it ("tests-execution.md doesn't cover <sha>").

**Why:** PR 265 on 2026-12-07: code, security and quant re-saved at 7aa5e4a, the tester's file stayed at ecf3dbd, and approve refused.
**How to apply:** compare `git diff $(git merge-base origin/develop <head>) <head> | git patch-id --stable` at both heads. If they match, ask the manager to have only the stale reviewer re-save at the head (no re-review), then approve. Counts as process churn in [[review-rounds-measure]].
