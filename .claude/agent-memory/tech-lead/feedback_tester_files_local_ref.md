---
name: tester-files-local-ref
description: pre-pr leaves tester test files out of the developer cap only via the LOCAL refs/heads test/<plan>-s<n>-acceptance ref; a diverged or stale local tester ref hides new tester files
metadata:
  type: feedback
---

pre-pr (kit.py `tester_files` -> `tests_branch`) reads only local `refs/heads/test/...` and counts as the tester's
whatever that ref changed since its merge-base with develop. There's no registering step and no re-signing. Moving
dev-written acceptance tests to the tester branch is the kit-native way to bring a slice under the cap (PR 390).

**Why:** 2026-12-18, PR 390: the tester pushed 787dccf1 on top of origin 04d3501a. The local ref sat at bb679f79, a tester
commit that was never pushed, and the two had diverged. pre-pr kept counting the new files (still 414/375) even
though the developer had merged them.
**How to apply:** when a tester hands over a file, check that `refs/heads/test/...` == origin and is a descendant of
every tester commit already in the feature branch. If it's off, the tester merges both tips and pushes; then the
developer runs take-tests and pre-pr. See [[split-arithmetic]].
