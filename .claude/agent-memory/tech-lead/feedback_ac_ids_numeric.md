---
name: ac-ids-numeric
description: new acceptance criteria need plain numeric ids (AC-87), never letter suffixes (AC-56c); kit checklist regex is \bAC-\d+\b
metadata:
  type: feedback
---

When adding an acceptance criterion, take the next free number (`rg -o "^- AC-[0-9]+"` on the plan), never a letter suffix.

**Why:** 2026-12-11 F9E slice 15a4a: checklist answers naming `AC-56c` failed slice-ready ("names no acceptance criterion") because kit `AC_ID_RX = \bAC-\d+\b` has no word boundary before the letter. Older ids like AC-56b only pass when another numeric id sits in the same answer.
**How to apply:** new ACs and slice splits get numeric ids. `just decide` also refuses any non-bare decision text ("fix now" only, ids space-separated).
