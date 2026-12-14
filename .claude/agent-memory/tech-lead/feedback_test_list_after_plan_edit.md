---
name: test-list-after-plan-edit
description: test-list file sits outside the plan, but its signers come from the slice row's scope paths and live column; open it only after any pending row/AC edit
metadata:
  type: feedback
---

`just test-list` writes `.agents/handoffs/<plan>-s<n>-tests.md` (no plan edit, no OK voided), but `test_list_signers` reads the slice row (scope paths -> domain reviewers, live-path column -> live reviewer) at sign time. `slice-checklist` without `--write` is a dry show.

**Why:** a test list opened before a row/AC edit gets signed by the wrong reviewers against ACs that do not exist yet (seen with LIVE slice 0 during RES-1, 2026-12-10).

2026-12-11 (10b4): flipping a row's live column to yes while the list was open but unsigned added risk-guardian to the signers at once; slice-ready stayed ready under both ids (no HELD). Safe while nobody has signed.

**How to apply:** draft checklist answers in a handoff; open the test list only after the plan edit and the owner's re-OK. Related: [[plan-ok-hash]].
