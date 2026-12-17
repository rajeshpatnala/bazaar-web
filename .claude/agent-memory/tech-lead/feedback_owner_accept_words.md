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
Recurred 2026-12-16 PR 370 Q319 (proof off again in team.md; Q319 line has no `said`): `just decide` wrote the cells
fine but merge-check still lists both RISK rows open. Check `said` on the Q line BEFORE deciding.

**Why:** the kit deliberately ignores agent-written answers (AUD-A-7); I must not work around it.
**How to apply:** before editing a decision to `accepted: owner Q<n>`, check the Q file's owner words are a bare
option or "accept the risk"; if not, tell the manager to re-ask. After a valid answer, the edit still needs the
reviewer to re-save the file. Related: [[review-file-edits]], [[verdict-gate]].
2026-12-17: PR 370 Q319/Q320/Q304 words "i accept thr risk of 370" (typo + suffix) and no `said` meta: still open. PR 378 Q321 words "Q321: 1", no `said`.
`just decide` now refuses `defer:`/`reject:` on security/safety rows ("only fix now, or the owner's answered question by number"); write `accepted: owner Q<n>` only.
2026-12-17 PR 370 Q322 "go with 1" (words OK, findings named) still fails merge-check: no `said` meta while owner_answer_proof is off. Proof setting is the blocker.
