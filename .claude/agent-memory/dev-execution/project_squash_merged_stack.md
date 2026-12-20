---
name: squash-merged-stack
description: After a stacked parent PR is squash-merged, catch-up demands a rebase; the manager-approved path is a new branch from develop plus cherry-pick
metadata:
  type: project
---
When the parent of an early-start branch is squash-merged, `just catch-up` and `just pre-pr` refuse unless you run `git rebase --onto`. A merge of develop does not satisfy them (seen 2026-12-17, F10 slice 4 part 2).

**Why:** the manager forbids rebasing, and kit rule 7 says stop when a kit step fails. The manager then approved this route: a NEW branch (`<old>-a`) from origin/develop, with only the branch's own commits cherry-picked onto it. The old branch stays untouched.

**How to apply:** if it happens again, stop and ask. Once approved, cherry-pick onto a fresh branch. `just take-tests` then hits an add/add conflict, because the tester's files are already on develop with later fixes. Merge the test branch by hand, keep develop's version (`--ours`), and check the tree is unchanged. pre-pr still lists the file as "changed by the developer", so say in the record and the PR that it is byte-identical to develop.
