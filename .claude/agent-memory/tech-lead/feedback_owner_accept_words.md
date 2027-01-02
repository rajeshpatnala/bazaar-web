---
name: owner-accept-words
description: a safety finding clears only if the owner's own words are exactly the option number or "accept the risk"; "okay approved 1" fails; a hand-edited decision cell also breaks the kit fingerprint
metadata:
  type: feedback
---

merge-check clears a safety finding (risk/quant) only when its decision starts `accepted`/`defer`/`reject`, names
`owner Q<n>`, the kit stored the finding id when asking, and `owner_cleared()` in .claude/kit/kit.py sees the owner's
own words (`Owner's words:` line of the Q file) as exactly the option number ("1", "option 1", "a") or "accept the
risk". On 2026-12-04 Q37 (RISK-231-1, PR 231) was answered "okay approved 1": the kit treats it as not picked, so
the row stayed open. No kit command writes the decision cell; a hand edit adds "reviews saved by the kit" FAIL until
the reviewer re-saves. I restored the exact bytes (cmp with `.saved/`).

2026-12-05 Q57 (SEC-240-1, PR 240): "I accept the risk" also fails: kit.py `owner_cleared` fullmatches
`accept (the |this |that )?risks?` after `_said_norm`, so a leading "I" breaks it (kit regex too strict; reported).

2026-12-16 (PR 373, Q307/Q308): with team.md `owner_answer_proof | off`, `just answered` closes without a `said` meta,
so no answer clears a safety finding; check the Q line for `said <sha>` first. Fixed by proof back on + new Q310.

**Why:** the kit deliberately ignores agent-written answers (AUD-A-7); I must not work around it.
**How to apply:** before editing a decision to `accepted: owner Q<n>`, check the Q file's owner words are a bare
option or "accept the risk"; if not, tell the manager to re-ask. After a valid answer, the edit still needs the
reviewer to re-save the file. Related: [[review-file-edits]], [[verdict-gate]].

2026-12-18 (PR 396, Q319): a question asked without `--findings <id>` stores no `findings`/`accept` meta, so no answer
ever clears a safety row ("set aside only on an answered owner question that names it"). Before relying on a Q, check
its line in .agents/owner-questions.md carries `findings <id>, accept <n>`. `just decide` with "accepted: owner Q<n>"
works without a reviewer re-save (kit-written), but merge-check still checks the Q meta.

2026-12-18 (PR 393): `just decide` refuses even my own `defer: slice N (test)` on a risk/security finding
("only fix now, or the owner's answered question by number"), even when the reviewer wrote "acceptable as defer".
So a safety deferral always needs an owner Q with `--findings <id>`; plan for it before the owner goes offline.
Test-only minors (TS-*) do defer fine; a fix round over the cap can move a tester's test commit to a tests-only
follow-up slice (tests count half).
2026-12-18 (PR 401, SEC-401-3 nit confirm-only): `just decide` also refuses `reject: already enforced` on a security row; triage then says "fix-now not confirmed" and writes no approval. Route: security reviewer re-checks and closes the row, or owner Q with --findings.

2026-12-20 (PR 406, SEC-406-1, Q340): the owner answered "1" to a chat summary whose numbering differed from the saved Q
(saved 1 = fix, chat 1 = re-rate); the kit stored said=sha("1") but the answer text "re-rate", and security flagged it.
Q files are kit-owned (nobody can edit). Route: a new kit question restating the choice (`--findings <id>`), not an agent note.
**How to apply:** tell the manager to relay options in the saved numbering only.
Outcome (Q341 "1" = wait, Q342 = fix now in a new change, slice 5a2r): a records-PR security fix-now (SEC-406-1) closes only by
the fix line landing on the PR branch (manager's `just records-pr`) + security re-check; triage writes no approval before that.
2026-12-20 (PR 408): still true for risk minor and nit (RISK-408-1/3 "defer: slice 5a3 (...)" refused); triage then writes no approval. Route: owner Q --findings, or the fix round.
2026-12-20 (PR 411): a risk minor/nit deferral written by the risk-guardian itself in its saved file (RISK-411-3 defer: slice 5b, RISK-411-5 defer: backlog) counts as decided ("open: none"); only the WITH MINORS verdict still fails. A SEC info row marked "fix now (auto)" that belongs to a later slice still needs an owner Q --findings (decide refuses the defer).
2026-12-21 (PR 414, Q352 words "accept Q352, rebuild the branch for Q351"): fails owner_cleared, but RISK-414-5 is a
nit so merge-check showed "open: none" anyway; `just decide` + `just approve` worked; only the WITH MINORS verdict remained.
2026-12-23 (PR 419, Q355 "1" asked WITHOUT --findings): `just decide` wrote "accepted: owner Q355; defer: ..." for RISK-419-1/2 fine, but merge-check still says "set aside only on an answered owner question that names it". Check the Q line for `findings` meta BEFORE relying on it. `just decide` DID accept my own `defer: slice N (test)` on a quant major (QUAN-419-1) and a code minor; only risk rows are refused.
2026-12-24 (PR 432, Q361 "1", findings meta): `just decide` "accepted: owner Q361; defer: slice 5a3d (test)" on 3 RISK + 1 SEC rows worked with no reviewer re-save; it withdraws the triage approval (re-run `just approve`) and moves `defer: backlog` rows off the backlog, which cleared the "backlog prioritised" FAIL.
2026-12-21 (PR 412, Q348 "1", findings meta present): `just decide 412 RISK-412-1 "accepted: owner Q348; defer: slice 5a3b2 (test)"` worked; triage "nothing undecided" but approve still refused until risk-guardian re-saves Verdict: APPROVE.
Then save-review refused APPROVE under AUD-E-12: the "Verify by" test check runs on every CLOSED status (accepted risk / deferred too). Supported route: the reviewer keeps status `open`, the tech-lead decision reads `accepted: owner Qn; defer: slice N (test)` (CLEARED prefix, so unresolved_rows skips it), and the verdict is APPROVE. Precedent: PR 411 RISK-411-3. Also check the target slice against later decisions.md moves (P23 went to slice 5a3d).
