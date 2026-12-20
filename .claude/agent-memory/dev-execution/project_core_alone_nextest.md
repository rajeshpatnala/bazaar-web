---
name: core-alone-nextest
description: `just cargo nextest run -p bazaar-core` alone fails to compile (tests/backtest_run_universe.rs needs testutil); add -p bazaar-paper etc.
metadata:
  type: project
---
Seen 2026-12-19 (F10 5a1t): `-p bazaar-core` alone (and `-p bazaar-execution -p bazaar-core`) gives E0432 `bazaar_core::testutil` in `crates/core/tests/backtest_run_universe.rs`. Running with `-p bazaar-paper -p bazaar-execution -p bazaar-core -p bazaar-server` compiles, because feature unification switches `testutil` on.

**Why:** the core integration test depends on a feature that only another crate's dev-dependency enables.
**How to apply:** for a core unit test or a guard-proof mutation, include bazaar-paper (or another crate that enables testutil) in the -p list; this is not a bug in your change.
