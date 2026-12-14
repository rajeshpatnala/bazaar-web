---
name: verdict-gate
description: merge-check verdict rules - WITH MINORS passes for code-review/security/tests (approve_with_minors=pass) but a risk.md WITH MINORS fails unless every unfixed row is backlog+owner Q; deferring doesn't change a verdict
metadata:
  type: feedback
---

Only the reviewer can change its verdict (re-check round, `just save-review`); the tech lead never edits it.

Kit `review_approves` (checked 2026-12-11, kit.py ~5785):
- Plain APPROVE/PASS passes when no open blocker remains (accepted: owner Qn counts as cleared).
- With team.md `approve_with_minors = pass`: "APPROVE WITH MINORS" (code-review), "PASS WITH MINORS" (security),
  "SIGN-OFF WITH MINORS" (tests) pass when the open rows are triaged minors/nits.
- A safety domain file (risk.md, no kind) "APPROVE WITH MINORS" passes ONLY if every not-fixed non-info row is a
  minor/nit decided `defer: backlog (owner Qn)` with the owner's accept answer. A major row "deferred"/accepted, or a
  minor with an empty decision, makes merge-check say "FAIL risk review ... (verdict APPROVE WITH MINORS; open: none)".
  Seen on PR 310 and 312 (2026-12-11).

PR 342 (2026-12-13): same FAIL with RISK rows `defer: slice 15b0 (test)` + `defer: backlog` (no owner Q). `decide`
refused RISK-342-3 but accepted QUAN-342-4 (quant ids are decidable). Cheapest clear: risk-guardian re-saves plain
`Verdict: APPROVE` (plain APPROVE passes with no open blocker, kit.py ~5796); else owner Q with --findings.
Owner Q270 ("1") then cleared it with no reviewer re-save: `just decide 342 RISK-342-2 "defer: backlog owner Q270
accepted; slice 15b0 (test)"` and `... RISK-342-3 RISK-342-4 "defer: backlog owner Q270 accepted"` (multi-id works),
`just approve`, then re-run `just backlog F9 --set <id> high` (a re-decide puts the rows back in the backlog without a priority) -> PASS.

**Why:** owner rule "approve with minors passes" is implemented per kind; safety minors can't be set aside without the owner.
**How to apply:** for a risk.md WITH MINORS failure: decide each undecided safety row `fix now` (owner prefers fixes
over questions, 2026-12-11) or record the owner's accepted Q; then ask risk-guardian for a re-check saving plain
`Verdict: APPROVE`. Related: [[findings-table-pipes]], [[review-file-edits]], [[owner-accept-words]].
