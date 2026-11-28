---
name: kit-edits-stay-on-develop
description: Owner dropped copying local kit edits (PR 199, 200) back to the kit source; warn only before a future kit install
metadata:
  type: project
---

On 2026-11-28 the owner dropped the task of copying the local kit edits into the kit source: if the kit changes are already on `develop`, that is enough ("you can leave it").

**Why:** the project works with them as they are.

**How to apply:** don't reopen this as an owner action. Only if a kit install or upgrade is about to happen, say first that it may replace the local edits of PR 199 (review-fix changes in kit files) and PR 200 (human-only rules for `history-checkpoint` and `paper-session`), and compare after installing.
