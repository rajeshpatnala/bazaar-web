---
name: safety-defer-needs-owner
description: `just decide` refuses any defer on RISK-/SEC- findings (even minor/info): only "fix now" or "accepted: owner Q<n>"
metadata:
  type: feedback
---

2026-12-10 (PR 290): a CR-* id can count as security/safety too (CR-290-1, a secrets/Keychain doc note): both
`verify-fixes` ("its reviewer re-checks it") and `decide ... defer` refused it. Path: plan/scope fix, then the code
reviewer re-checks that one row (minor-only re-check, no round count), then triage approves.
2026-12-10 (PR 279): risk-guardian ids are now RG-* (not RISK-*); same refusal. Cheapest path for small safety minors:
one fix round in the same PR (kit-legal, no owner Q), then the safety reviewer re-checks.

`just decide` takes ids space-separated and the decision bare ("fix now", no detail after it; 2026-12-10 PR 295):
the fix detail goes in the reply to the manager for the fix brief.
PR 295: triage auto-decides even info SEC rows "fix now (auto)"; merge-check then waits for the security reviewer to
mark them fixed, and a risk row the reviewer marked "deferred" (decision fix now) still fails APPROVE WITH MINORS.
`just approve` succeeds regardless; run `just merge-check <pr>` after approving to list what is really left.
`just decide <pr> <ids> "defer: slice N (test)"` writes CR-/TS- ids but refuses RISK-* and SEC-* ids whatever their
severity ("security/safety: only fix now, or the owner's answered question by number"). Also the decision text must
be exactly `defer: slice <n> (<test name>)` - no trailing explanation.

**Why:** PR 271 (2026-12-09): manager asked to defer RISK-271-2/3/4 and SEC-271-2 (minor/info/question); kit refused.
**How to apply:** for a safety finding that belongs to a later slice, either make it a small "fix now" (e.g. the
reviewer's in-PR alternative) or draft an owner question (`.agents/q-*.txt`, ask-check, one line per option) for the
manager with `--findings <ids>`; never work around the kit. Plan-OK caveat: deferrals can't go into an owner-approved
plan without voiding the OK, so carry them in the findings and the feature record. See [[plan-ok-hash]].

Process-only safety nit ("no code change", e.g. RISK-331-1 size cap, 2026-12-11): the fix is `just checklist-learn
... --from <id>`; leave it "fix now" and have the risk-guardian re-check in the same pass as any other fix round.

Once the owner accepted (Q's stored findings include the id): the form that works and keeps the deferral tracked is
`defer: owner Q172 accepted; slice 27b3 (test_name)` - DECIDE_RX allows `defer: .*owner Q\d+.*`, it starts with
`defer` (deferred_open tracks it) and ends with `(test)` (test_landed regex needs it last). Worked 2026-12-09 PR 271;
merge-check then showed the risk row "open: none".
BUT (2026-12-09, PR 271 later): "open: none" is not a pass. With `Verdict: APPROVE WITH MINORS`, review_approves (kit.py
~5675) passes a risk.md only if every non-info, not-fixed row is severity minor/low/nit AND decided `defer: backlog ...
owner Qn` (owner-cleared). A `defer: slice N (test)` row or a `question`-severity row always fails it, whatever the
wording. Only the risk-guardian re-saving `Verdict: APPROVE` (or a kit fix) clears it; decision wording can't.
Also `just decide` refuses a file whose latest round was not kit-saved ("written or changed by hand").
