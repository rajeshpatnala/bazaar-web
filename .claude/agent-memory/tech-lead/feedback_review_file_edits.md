---
name: review-file-edits
description: hand edits to review files break the kit fingerprint; save-review is reviewer-only; `just backlog --set` is blocked by the guard and `kit` is not a known feature
metadata:
  type: feedback
---

Editing a decision cell in `.agents/reviews/<F>/<ref>/*.md` by hand changes its sha, so merge-check adds "reviews saved by
the kit: changed by hand" and `just approve` refuses until the reviewer re-saves (`just save-review` is blocked for the
tech lead). `just verify-fixes` refuses security findings. `just backlog <F> --set ...` is blocked by the queue guard
(`--set` read as a just flag) and `backlog` ignores feature id `kit` (no plan, so not a known feature).

No kit command writes a tech-lead decision cell (kit 202612022000): on PRs 225/227 (2026-12-04) I recorded decisions in
`just approve <pr> --feature BZ --note "..."` instead. Caveat: `just triage <F> --ref pr-N` deletes the approval while a
row still "needs tech lead", and a wrong "fix now (auto)" on a security row keeps merge-check blocked until its reviewer re-saves.

Still no decision-cell writer on 2026-12-06 (PR 241, kit 202612022000; triage only writes auto cells): pre-approval
decisions go to the manager as text for the fix brief.
Still blocked on 2026-12-05 (PR 239, `just backlog LIVE --set TS-239-1 high`) (first seen kit 202612022000): the guard (git_guard.py ~1990) checks every `-` arg, even after the recipe name.

No kit command lets the tech lead write a decision cell: this is a kit gap. Do not edit reviewer files (no hand-written
cell for a reviewer to stamp later; that was done on PR 232, SEC-232-4 and CR-232-4, and the manager rejected it in
PR 237 review CR-237-1). Report the gap to the manager, who decides through a kit command or an owner question.
Also save-review's text_status_mismatch refuses any prose line naming an open id next to "fixed/resolved/closed" (even a
quoted refusal message): the id's status must be closed or the line reworded.

PR 232 (2026-12-04): `just triage` itself writes the auto "defer: backlog" cell without stamping, so the file then
reads "not saved by the kit" until its reviewer re-saves. `kit` became a known id once `.agents/plans/kit.md` existed
(known_feature accepts any id with its own plan, like LIVE); that clears merge-check "feature or bug id known" and
lets `just backlog kit` list items. Kit PRs typed chore/ skip pre-pr and the id check. Never create a plan file or pick
a branch type to get past a check: the type follows the change's content; report a missing id to the manager.

**Why:** seen on PR 224 (kit upgrade 6, 2026-12-03); reported to the manager as kit failures.
**How to apply:** never hand-edit review files (the manager rejected it). A security finding on a BLOCK review needs
the security reviewer's re-check and save, so give the decision to the manager for that reviewer. To undo an edit,
restore the exact bytes: the file must match `.saved/` (cmp) for the fingerprint to pass again. Check whether these kit bugs are fixed before relying on it.
Related: [[verdict-gate]], [[findings-table-pipes]].
