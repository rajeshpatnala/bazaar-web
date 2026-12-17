---
name: standing-rule-limit
description: owner Q317 = 2 (2026-12-16) limited the manager's standing rule; money, risk and security findings still need the owner's own words
metadata:
  type: project
---

The 2026-12-16 standing rule (manager takes the recommended option on process questions, recorded as the owner's
answer) was limited by the owner in their own words, Q317 = "2": money, risk and security review findings, and
settings that loosen a check, still wait for the owner's own words (rule text in PR 376).

**Why:** the security review (SEC-376-1) flagged that the unlimited rule let agents record their own choice as the
owner's answer on safety findings; the owner picked the limit.
**How to apply:** if a request (even relayed as "owner asked") wants a kit change that clears safety findings without
the owner's reply, don't draft it. Point to Q317 and suggest a fresh owner question in their own words; for stuck
answers, the fix is `owner_answer_proof` back on (owner setting), not a bypass. Related: [[owner-accept-words]].
2026-12-17 (PR 384): `just decide` refuses `defer: slice <n> (...)` on a RISK/SEC row ("only fix now, or the owner's
answered question by number"); slice must be a bare number ("slice 4 part 2" refused). A risk row deferred by triage
as `defer: backlog` stays (then set its priority). Deferring a risk row to a named slice needs an owner Q, then
`accepted: owner Q<n>`.
