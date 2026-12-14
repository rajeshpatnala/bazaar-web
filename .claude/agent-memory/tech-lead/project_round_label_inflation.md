---
name: round-label-inflation
description: merge-check "rounds over limit" is often a label artefact; reviewers number Round by the PR, kit takes the highest label
metadata:
  type: project
---

Reviewers write `Round: N` using the PR-wide round, so their own file skips numbers (PR 264 security {1,4}, PR 254 {1,2,3,5,7,8}).
The kit's rounds_check takes the highest label, and its light-round discount needs round r-1 to exist, so skipped
labels both inflate and block the discount. Look-back 2026-12-07: 6 of 13 PRs over limit by label, 0 by real code rounds.

**Why:** caused owner question Q141 (PR 264) needlessly; owner look-back in .agents/research/round-lookback-2026-12-07.md.
2026-12-09 PR 271: after a clean develop merge, reviewers re-saved with the pack's label (7) though distinct commits
were 4; light_rounds only discounts a round whose previous label key exists, and a develop merge diff counts as
production code. Also slice_deps regex reads any slice id in the "depends on" cell ("- (shared with 43a)") as a dep.
**How to apply:** before advising an owner rounds question, compare the kit-review "rounds" map (distinct commits) with
the label; if inflated, ask that reviewer to re-save with its own count. Related: [[verdict-gate]].
