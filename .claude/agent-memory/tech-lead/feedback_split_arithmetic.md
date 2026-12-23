---
name: split-arithmetic
description: How pre-pr "counted lines" are computed (kit size_split) and the safety globs that force the 300 cap; do the sum before promising an N-PR split
metadata:
  type: feedback
---

Before you promise a split into N PRs, add up the whole change the way pre-pr counts it: counted = production lines
in full + test files and `fixtures/**` at half; lock files and docs count 0 (kit.py `size_split`). Inline
`#[cfg(test)] mod tests` in a src file counts in **full**. Shared test helpers are paid once, in the first PR that
adds them. Any `**/Cargo.toml` or `crates/cli/**` edit is a risk-guardian safety path, so the cap is 300 (375 only
after a review on that branch).

**Why:** on 2026-12-15 the owner asked to split PR 354 into two parts, but ~830 counted lines can't fit in 2 x 300.
Signed tests are never trimmed to fit, so the plan needed three parts plus a fourth as a fallback (handoff
LIVE-s11b0-split.md).
Also check that each part builds: on 2026-12-18 PR 396 (F9 14c) couldn't be split byte-identically at all, because
new required fields on core structs are built by struct literals in store, cli and the tests, so ~720 production lines
only compile together. Only `risk` is safety:true in stack.json, so a part without crates/cli/src (or other risk paths)
has the 400 cap. pre-pr also stops on envelope_max_diff_chars (120k) and on a feat slice with no docs/features change.
Tests-only splits (5a1t, 16b1t on 2026-12-18): PR A keeps production + shared helpers + a few tests (helpers are the
big cost: 334 of 1161 lines in 16b1); the follow-up restores the agreed file with `git checkout <keep-branch> -- <file>`
(not cherry-pick/merge, see [[helper-branches]]); ACs get "tests: defer: slice Nt (name)" so pre-pr doesn't fail them.
pre-pr includes the ACs named in the slice row/checklist, not just the ones tagged for the slice: retag the deferred ACs to the
tests-only slice and point row and checklist at one new split AC. A branch without `-s<slice>`
(feat/F9E-evidence-16b1-verdict) made pre-pr read the F9 plan instead of F9E-evidence; check `--dry-run` "(from <plan>)".
**How to apply:** when you plan or split a slice, write down per-part counted estimates and the leftover margin.
If the margin is under ~20 lines, define the fallback part in the same owner question.
