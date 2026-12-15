---
name: size-cap-counts-dev-tests
description: just pre-pr counted lines include the developer's own unit-test files (only the tester's files are excluded); estimate before writing
metadata:
  type: feedback
---
`just pre-pr` counts developer test files (e.g. a new `tests/partial.rs`) toward the 300-line money-path cap; only the tester's files are excluded. Slice 15b0 (2026-12-13) was briefed at ~200 and came out at 415 counted.

**Why:** the cap is enforced at pre-pr and a FIX FIRST blocks the PR; over-cap work has to be split after the fact.
Test lines count at half only when the path matches a test glob (`tests/`, or a `tests.rs` file); an inline `#[cfg(test)] mod tests { ... }` inside a src file counts in full, so put unit tests in `<module>/tests.rs`. Slice 15a (2026-12-15) briefed ~265, came out 465 counted.

**How to apply:** before coding, estimate src + own tests; keep dev tests compact, avoid optional hardening (e.g. extra clap-error handling) in a tight slice, and run `just pre-pr` early to see the figure. When splitting, the part's slice id (from the branch `-s<id>`) needs its own plan row naming its ACs, or pre-pr judges it on the parent's whole list (FIX FIRST); the id must also not match an old tester branch `test/<plan>-s<id>-acceptance`. Ask the manager for the row before building the part. See [[worktree-commands]].
