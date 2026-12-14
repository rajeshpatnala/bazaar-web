---
name: split-slice-tester-branch
description: splitting one plan slice into two PRs without a plan edit - tester branch is matched by slice id; trim/restore by commits, every commit voids all sign-offs
metadata:
  type: feedback
---

The kit ties a dev branch to its tester branch by the slice id in the name (`tests_branch`: test/<plan>-s<n>-acceptance,
two test/ branches for one id = error). Sign-offs bind to the tester-branch tip AND the list hash (`test_list_state`),
so any test commit voids every signer. merge-check needs the tester tip to be an ancestor of the dev head.

**Why:** 2026-12-10 LIVE slice 4 (one plan row, split into two PRs by the 500-line owner rule): the signed tester
tip held tests for both halves, so part 1 could not build with them.
**How to apply:** without a plan edit (would void the owner's OK), the tester adds a commit removing the part-2 test
files on the same test/ branch (no force-move), signers re-sign, dev runs `just take-tests`; for part 2 the tester
`git revert`s that commit, signers re-sign again. Don't invent an s4b test branch with no plan row. pre-pr's AC check
is model-judged, so part 1 may show part-2 ACs unmet: fold the split rows into the next approved plan edit.
