---
name: fix-round-size-budget
description: pre-pr size counts the whole branch vs origin/develop (.rs added+deleted, docs excluded); measure the budget before writing fix-round tests
metadata:
  type: project
---

Seen 2026-12-10 (PR 295 fix round): the branch was already at 269 counted lines; a 300 cap left 31 lines, and a required "Verify by" test alone needed ~28 (a `SimFill` literal is 11 lines under rustfmt's default struct_lit_width).

**Why:** pre-pr refuses over the cap with FIX FIRST, so a fix round can be unpushable even after the tech lead's "drop the optional test" fallback.

**How to apply:** at the start of a fix round run `git diff --numstat origin/develop...HEAD` (plain form, worktree guard rejects `$(just base)` inside git args), sum the non-doc lines, compare to the cap; if the required tests cannot fit, return needs-decision with the figures instead of pushing. Related: [[pre-pr-char-cap]], [[pre-pr-wrong-plan]].
