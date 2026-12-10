---
name: size-cap-no-waiver
description: pre-pr hard-refuses a PR over max_slice_changed_lines; the kit has no tech-lead size waiver - only an owner-approved team.md change or a split
metadata:
  type: feedback
---

kit.py pre_pr (~1857): `counted > cap` prints FIX FIRST and merge-check then fails "pre-PR check passed". There is no
waiver, decision or approval that bypasses it; the cap comes only from team.md max_slice_changed_lines /
risky_slice_max_lines (both 520 on 2026-12-10). Team settings are the owner's.

**Why:** 2026-12-10 PR 280 (582 lines, finished): manager asked for a sanctioned waiver; none exists.
**How to apply:** draft one owner question (raise the cap once for this PR and restore it after merge, or split it),
check it with ask-check, and hand it to the manager. Also: `just decide` refuses even `reject:` on RG-/SEC- ids, not
only defers. See [[safety-defer-needs-owner]].
