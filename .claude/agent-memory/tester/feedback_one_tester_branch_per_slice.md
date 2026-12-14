---
name: one-tester-branch-per-slice
description: A second test/ branch for the same slice makes `just test-list sign` refuse; fix-round tests belong on the existing acceptance branch
metadata:
  type: feedback
---

The kit allows one `test/<plan>-s<n>-*` branch per slice. On 2026-12-11 (slice 9a2, PR 332 fix round) a brief asked for `test/LIVE-s9a2-fix-tests` while `test/LIVE-and-base-webapp-s9a2-acceptance` existed; sign failed with "two tester branches ... keep one".

**Why:** the kit picks the tests commit by branch name, and branches are never deleted (owner rule).

**How to apply:** before creating a fix-round tests branch, check `git branch --list 'test/*s<n>*'`; if one exists, tell the caller up front that the commits must go on it.
