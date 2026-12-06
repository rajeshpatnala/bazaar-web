---
name: checklist-learn-voids-ok
description: checklist-learn always appends to slice-learned.md, which makes slice-ready fail for already-written slice checklists; fixing needs a plan edit (voids owner plan OK)
metadata:
  type: feedback
---

`just checklist-learn` does not touch the plan, but it always appends an L<n> line to `.agents/checklists/slice-learned.md` (even with `--area`). `slice-ready` then reports "lines missing" for every slice checklist already written in any plan, and the only fix is `just slice-checklist --write`, which is a plan edit and voids the owner's plan OK.

**Why:** found 2026-12-06 on LIVE PR 254 when asked to learn lines while the plan OK had to stay intact.
**How to apply:** before running checklist-learn mid-feature, run `just slice-ready` for the pending slices, and tell the manager the knock-on. Run it when a re-OK is coming anyway, or after the remaining slices are dispatched. See [[plan-ok-hash]].
