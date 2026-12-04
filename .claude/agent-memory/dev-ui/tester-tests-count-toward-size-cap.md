---
name: tester-tests-count-toward-size-cap
description: The 500 counted-line cap includes the tester's merged tests at half; budget for them before take-tests and split early
metadata:
  type: project
---

`just pre-pr` counts production lines in full and test lines at half, including the tester's tests merged by `just take-tests`.
On LIVE slice 45e, about 100 production lines plus my tests (~210 counted) became 555 once the tester's ~690 test lines arrived.

**Why:** the plan's estimate (~250) did not include the tester's tests, and the cap is only checked at `just pre-pr`.

**How to apply:** if my own counted size is above about 200 and a tester works in parallel, tell the manager the likely split
when asked to take tests; keep commits per acceptance criterion so a split is easy. Never trim tests to fit.
