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
The 300 cap applies to the whole PR only because of `crates/cli/src/backtest*` (safety globs); `crates/backtest` alone gets the 500 cap. Slice 16b2a (2026-12-23) came out at 382 with ~100 from cli wiring: commit backtest-crate work and cli wiring separately so the split is a commit boundary. A split can't be opened alone while the tester's branch (all its files) must be an ancestor; that is a manager decision.
A first-push owner size exception (Q358, 382 lines) is not known to pre-pr: the fix-round cap stays 300+75=375, so a PR already over 375 fails pre-pr in every fix round (PR 422, 2026-12-23: 383 -> 419). Hand back needs-decision unpushed; the manager decides.

**How to apply:** before coding, estimate src + own tests; keep dev tests compact, avoid optional hardening (e.g. extra clap-error handling) in a tight slice, and run `just pre-pr` early to see the figure. See [[worktree-commands]].
