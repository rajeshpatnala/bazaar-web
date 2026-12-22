---
name: size-cap-counts-dev-tests
description: just pre-pr counted lines include the developer's own unit-test files (only the tester's files are excluded); estimate before writing
metadata:
  type: feedback
---
`just pre-pr` counts developer test files (e.g. a new `tests/partial.rs`) toward the 300-line money-path cap; only the tester's files are excluded. Slice 15b0 (2026-12-13) was briefed at ~200 and came out at 415 counted.

**Why:** the cap is enforced at pre-pr and a FIX FIRST blocks the PR; over-cap work has to be split after the fact.
Test lines count at half only when the path matches a test glob (`tests/`, or a `tests.rs` file); an inline `#[cfg(test)] mod tests { ... }` inside a src file counts in full, so put unit tests in `<module>/tests.rs`. Slice 15a (2026-12-15) briefed ~265, came out 465 counted.
Adding a private field to a struct that tests build as literals (RunOutput, GateEnv) forces churn in every fixture file: in slice 15c1 (2026-12-22) that was about 200 of the 401 counted lines. Land a constructor-only fixture refactor first as its own small PR.

**How to apply:** before coding, estimate src + own tests; keep dev tests compact, avoid optional hardening (e.g. extra clap-error handling) in a tight slice, and run `just pre-pr` early to see the figure. See [[worktree-commands]].
