---
name: tester-signoff-gate
description: merge-check tester sign-off needs every tests-*.md at Verdict SIGN-OFF; deciding TS findings does not flip it; no kit command adds pre-pr remarks to the backlog
metadata:
  type: feedback
---

Tester sign-off in merge-check reads each `tests*.md` and needs `Verdict: SIGN-OFF` with no open blocker/major. Deciding (deferring) a TS finding does not change the verdict; triage also refuses to approve while a tests file says CHANGES NEEDED. Only the tester can re-save it (a re-check of deferrals, not a counted round).
`just test-list sign ... --as tester --no-new-tests` is the tester's statement: don't run it as tech lead on its behalf.
The backlog is built only from review findings marked `defer: backlog`; `just backlog` has only --set/--done, so pre-pr minor remarks can't be added by the kit: route them to a named slice in the plan or the next brief.

**Why:** PR 393 (2026-12-18) stalled on these after all decisions were in.
**How to apply:** when asked to clear tester sign-off, decide the TS findings, then tell the manager a tester re-check is needed. Related: [[verdict-gate]].
