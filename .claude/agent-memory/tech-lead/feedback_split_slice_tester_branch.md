---
name: split-slice-tester-branch
description: One slice = one local test/ branch; a second test/ branch for the same slice (e.g. -split) makes test-list refuse "two tester branches ... keep one"
metadata:
  type: feedback
---

The kit (`tester_branch_for` in .claude/kit/kit.py) scans local `refs/heads/test/*` and refuses when two map to one
slice id, even at the same commit. No kit option skips one. Keep the name the test list header names
(`test/<plan>-s<n>-acceptance`); move the other out of the `test/` prefix with `git branch -m` (commit kept; owner
forbids deleting branches, so never `-d`). Every commit or Must-test list change on the branch voids sign-offs.
When a slice is split, move the other slices' tests into a "## Moved to other slices" section of the list (LIVE 10b, 2026-12-15).

**Why:** LIVE 10b list could not be signed 2026-12-15 (acceptance and acceptance-split both at 240b761).
**How to apply:** at a split, tell the tester to trim/revert on the one branch, never open a second test/ branch.
