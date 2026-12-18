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
Related: [[findings-table-pipes]], [[review-file-edits]]. Editing decision cells by script: an empty last cell shifts split columns; check the status cell survived.
Root cause found 2026-12-17 (PR 387, kit `review_approves`): with approve_with_minors = pass, code-review WITH MINORS
passes once every row has a decision, but security.md WITH MINORS fails while ANY SEC row is not fixed (safety rows are
never set aside; a deferral does not count). Plain `PASS` checks only open blockers. So: SEC nits are either fixed or the
security reviewer re-saves with `Verdict: PASS`. Any `just decide` withdraws an earlier approval: approve last.
Still exact on 2026-12-17 (PR 378): security PASS WITH MINORS and risk APPROVE WITH MINORS fail with "open: none" even though owner rule 2026-12-06 says with-minors passes; deferral wording was already right, only reviewer re-saves fix it.
