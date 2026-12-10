---
name: verdict-gate
description: merge-check needs reviewer verdict exactly APPROVE/PASS (kit 202612022000+); "APPROVE WITH MINORS" now fails; tech-lead defer/reject does not clear a non-approving verdict
metadata:
  type: feedback
---

Deferring or rejecting every finding clears open blockers and lets `just approve` pass, but merge-check still fails
"code review approved" / "security review passed" while the verdict line says REQUEST CHANGES or BLOCK. Only the
reviewer can change its verdict (re-check round on the same commit); the tech lead never edits it.

Kit update 2026-12-03 (202612022000) changed merge-check and save-review from `startswith("APPROVE")` to exact
`== "APPROVE"`, but the findings template and code-review skill still offer "APPROVE WITH MINORS". Reviews saved before
(e.g. PR 222) now read "FAIL code review approved (verdict APPROVE WITH MINORS; open: none)". Reported as a kit bug on
2026-12-04; fix is either a kit change (owner approves) or the reviewer re-saving with `Verdict: APPROVE`.

**Why:** seen on PR 214 (2026-11-29) and PR 222 (2026-12-04).
**How to apply:** when deferring everything on a REQUEST CHANGES/BLOCK review, tell the manager up front that a
reviewer re-check is needed for the verdict; use full reviewers (not the one-call recheck) on `.claude/**` PRs. Check
whether the template/skill now match the kit before blaming a reviewer for "WITH MINORS".
2026-12-07 (PR 258): kit 2026-12-06 added approve_with_minors=pass (save-review accepts it, approving_verdict() honours it)
but merge-check review_checks (kit.py ~6689 code `v == "APPROVE"`, ~6710 domain `v in ok_words`) never calls
approving_verdict(), so WITH MINORS still fails there. Kit fix needed; workaround = reviewer re-saves `Verdict: APPROVE`.
2026-12-07 (PR 262) refined: code/security now go through review_approves (WITH MINORS ok). But (a) risk.md WITH MINORS
fails whenever any non-info row is not fixed, because review_approves treats every risk.md row as safety (is_safety by
file stem) - deferred rows, even owner-accepted, block; only exact `Verdict: APPROVE` passes. (b) tester sign-off
(kit.py ~6742) still compares `== "SIGN-OFF"`, so SIGN-OFF WITH MINORS always fails. Both need reviewer re-save or kit fix.
2026-12-09 (PR 271): risk.md WITH MINORS passes only if every non-info unfixed row is minor/low/nit AND decided
`defer: backlog ... owner Qn` (review_approves ~5700). A `defer: slice N (test)` row, or any `question`-severity row,
can never pass that path, even owner-accepted: the risk-guardian must re-save `Verdict: APPROVE`. Also: `just decide`
on a PR that already has approval.md deletes it - check before re-deciding.
2026-12-10 (PR 279): security.md PASS WITH MINORS with any unfixed non-info SEC row never passes, even `defer: backlog
(owner Qn)` (review_approves ~5700 excludes security/SEC- from the owner path); a risk row with status "accepted risk"
+ decision "fix now" also fails. Only the reviewer re-saving the exact pass word clears these.
Related: [[findings-table-pipes]], [[review-file-edits]]. Editing decision cells by script: an empty last cell shifts split columns; check the status cell survived.
