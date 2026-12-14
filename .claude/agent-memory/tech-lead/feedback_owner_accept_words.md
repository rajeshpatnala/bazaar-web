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

2026-12-10 (PR 272, Q173): owner words stored as "Q173: 1" (multi-answer form) also fail: `_picked` fullmatches after
`_said_norm`, and "q173: " is not in PICK_FILLER, so owner_cleared is False even with findings/accept meta correct.
`just decide 272 RISK-272-2 "defer: backlog owner Q173 accepted; slice 2e (test)"` is accepted (then `just backlog F10
--set <id> high`, re-approve), but risk.md WITH MINORS still fails. Clears only by a kit fix (strip the "Q<n>:" label;
owner OK) or the risk-guardian re-saving `Verdict: APPROVE`. Q175 ("Q175: 1") has the same problem.

2026-12-10 (PR 296, Q227): question closed with NO `Owner's words:` line (no `--quote`, no `said` meta) -> q_words
"" -> not cleared, even though owner-questions.md shows "answered" + accept 1. Manager must record the reply with
`just answered Q<n> --quote "<whole reply>"`. Also a security file with `Verdict: BLOCK` never passes
(review_approves): the security reviewer must re-save PASS after the owner-cleared defer.

**Why:** the kit deliberately ignores agent-written answers (AUD-A-7); I must not work around it.
**How to apply:** before editing a decision to `accepted: owner Q<n>`, check the Q file's owner words are a bare
option or "accept the risk"; if not, tell the manager to re-ask. After a valid answer, the edit still needs the
reviewer to re-save the file. Related: [[review-file-edits]], [[verdict-gate]].
