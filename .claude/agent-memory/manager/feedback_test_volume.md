---
name: test-volume-shared-fixtures
description: Owner (2026-12-24) wants test volume tightened: shared fixtures, no copied helpers, extra reviewer tests only for money/safety/look-ahead
metadata:
  type: feedback
---

Tests were ~11x production code on PR 425 (2644 vs 239 lines), mostly copied fixtures and wording/layout checks.

**Why:** owner noticed 60 lines of code carrying 600-700 lines of tests; cost and review time.
**How to apply:** every tester/developer brief says: reuse crates/cli/tests/backtest_support (no copied helpers); reviewers add tests only for money, safety, look-ahead; wording/layout checks go to backlog. Cleanup of backtest_seal.rs and backtest_seal_basis.rs into backtest_support is owner-approved AFTER PR 425 merges.
