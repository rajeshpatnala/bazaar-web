---
name: stale-agreed-tests
description: Before building on "agreed" tests, compare their sign date with later tech-lead AC changes and the merged sibling slices; stale tests are a question, not a rewrite
metadata:
  type: feedback
---

Agreed test commits can predate later tech-lead decisions and the merged sibling slices that were split off the same
slice (seen F9E 15a, 2026-12-12: tests at 1e3250b97 signed 12-09 asserted walk-forward params_text "n=1.5;n=2", but AC-56b
of 12-10 made the record keep the strategy table's canonical text; `just take-tests` also conflicted with develop).

**Why:** tests may never be changed by the developer, so a test that contradicts a newer AC cannot be "fixed" quietly.

**How to apply:** first check the dates on the ACs the tests cover against the sign-offs; on a conflict, post a question in
the list (`just test-list add ... --section question`) with a concrete proposal, and hand back needs-decision before coding.
