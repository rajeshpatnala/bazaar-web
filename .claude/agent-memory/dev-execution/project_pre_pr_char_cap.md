---
name: pre-pr-char-cap
description: just pre-pr has a character cap on the diff (12 lines of context) besides the 400 counted-line cap
metadata:
  type: project
---

`just pre-pr` refuses when the `-U12` diff exceeds `envelope_max_diff_chars` (60000 in team.md), even with counted lines under 400. Tests count in full here, and docs records with long bullet lines are expensive because of the context lines.

The tester's signed files are excluded from the counted-line cap but NOT from the character cap (seen 2026-12-20, slice 5a3b: 82k with the 617-line tester file, 58.6k without). A manager "size exception" cannot be applied: pre-pr has no exception flag, it refuses before the check runs.

**Why:** F10 slice 10 2b (2026-12-01) was 399 or fewer counted but 69k characters, and stopped at pre-pr.

**How to apply:** early in a test-heavy slice, measure with `git diff -U12 <base>...HEAD | wc -c` (Cargo.lock excluded) and tell the manager before finishing; never trim context, tests or settings to get under it.
