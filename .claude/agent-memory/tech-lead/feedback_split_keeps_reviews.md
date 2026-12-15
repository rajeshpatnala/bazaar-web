---
name: split-keeps-reviews
description: To split an approved over-cap PR without re-review, land byte-identical hunks first in new PRs; the approved branch then only clean-merges develop, which keeps every review fresh
metadata:
  type: feedback
---

The kit keeps a review fresh when the only commits after its `Commit:` are clean merges of the base branch
(kit.py `own_changes_since` + `clean_merge`). Any commit of the branch's own (even deleting files) makes it stale.
Carry-forward never covers risk, quant, security or cli paths, and `verify-fixes` refuses SEC.

**Why:** PR 357 (2026-12-15) was approved but over the cap. Trimming it would have voided 5 reviews. Moving
identical hunks (`git diff develop...<reviewed> -- paths | git apply --index`, never `git checkout <sha> -- path`)
into new small PRs that merge first lets the approved PR keep all of them (handoff s11b0b-split-decision-2026-12-15.md).
**How to apply:** in a split, keep the approved branch as the last part and leave its tester branch and test list
alone. Keep feature-record hunks out of the new PRs, because adjacent lines conflict. Review the new PRs with
`just envelope` (identity check against the reviewed sha). See [[split-arithmetic]].
