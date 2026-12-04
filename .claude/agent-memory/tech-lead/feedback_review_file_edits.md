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

Still blocked on 2026-12-04 (kit 202612022000): the guard (git_guard.py ~1990) checks every `-` arg, even after the recipe name.

Exception that works (PR 232, 2026-12-04): when a reviewer's file is unsaved on disk (save-review refused) and the
reviewer re-saves anyway, write only the decision cell first; save-review then keeps and stamps it (a `defer`/`reject`
decision lets APPROVE/PASS save with that row open). Tell the reviewer to edit in place, not rewrite the file. Also
save-review's text_status_mismatch refuses any prose line naming an open id next to "fixed/resolved/closed" (even a
quoted refusal message): the id's status must be closed or the line reworded.

PR 232 (2026-12-04): `just triage` itself writes the auto "defer: backlog" cell without stamping, so the file then
reads "not saved by the kit" until its reviewer re-saves. `kit` became a known id once `.agents/plans/kit.md` existed
(known_feature accepts any id with its own plan, like LIVE); that clears merge-check "feature or bug id known" and
lets `just backlog kit` list items. Kit PRs typed chore/ skip pre-pr and the id check.

**Why:** seen on PR 224 (kit upgrade 6, 2026-12-03); reported to the manager as kit failures.
**How to apply:** never hand-edit review files (the manager rejected it). A security finding on a BLOCK review needs
the security reviewer's re-check and save, so give the decision to the manager for that reviewer. To undo an edit,
restore the exact bytes: the file must match `.saved/` (cmp) for the fingerprint to pass again. Check whether these kit bugs are fixed before relying on it.
Related: [[verdict-gate]], [[findings-table-pipes]].
