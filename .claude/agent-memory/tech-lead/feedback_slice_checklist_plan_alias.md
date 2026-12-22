---
name: slice-checklist-plan-alias
description: slice-checklist --write with the full LIVE-and-base-webapp id regenerates a different line set and wipes B-line answers; use LIVE, add extra P-rows by hand
metadata:
  type: feedback
---

`just slice-checklist LIVE-and-base-webapp --slice <n> --write` makes a different line set from `LIVE` (it drops the B-lines and adds P-RISK-327-1), so it wipes the B-line answers you already wrote.

**Why:** this happened on 2026-12-21 with slice 19a. The answers had to be written again.

**How to apply:** always run `--write` with `LIVE`. To fill in answers, add `| id | x | answer |` rows after the table, then run `--write` again, then add the extra P-row by hand. A split slice such as 5a3b2 needs its own row in the Slices table, or `slice-ready` says it is "not in the plan's Slices table". See [[plan-id-resolution]].
