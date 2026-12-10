---
name: checklist-learn-voids-ok
description: checklist-learn appends to slice-learned.md; since 2026-12-06 owner-approved plans get only a non-blocking NOTE in slice-ready, unapproved plans still fail until re-written
metadata:
  type: feedback
---

`just checklist-learn` always appends an L<n> line to `.agents/checklists/slice-learned.md` (even with `--area`, which also adds it to that area's top 10). In `slice-ready`: if the plan has the owner's OK, missing new lines are a non-blocking NOTE to pass to the developer with the brief (kit fix 2026-12-06). If the plan has no OK yet, the slice checklist reports "lines missing" until `just slice-checklist --write` and the new lines are answered.

**Why:** first hit 2026-12-06 on LIVE PR 254 (back then any learned line forced a plan edit and voided the OK). Re-checked in kit.py on 2026-12-07.
**How to apply:** learning lines mid-feature is safe for approved plans; tell the manager to give the NOTE lines to the developer. For plans still awaiting an OK, answer the new lines before asking. See [[plan-ok-hash]].
