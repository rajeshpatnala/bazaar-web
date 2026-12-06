# F9E: backtest evidence for G01

Status: building (slice 14a: contract). Plan: `.agents/plans/F9E-evidence.md`. ADR 0004. Not investment advice: a backtest is evidence, not a promise.

Summary: stored, provenance-carrying backtest runs and verdicts that feed G01 (paper may use approximate charges, live never). Owner area: `crates/backtest`, `crates/core/src/backtest_run.rs`, `crates/store` (backtest runs), `crates/cli` backtest, `crates/risk` G01, `crates/server/src/evidence.rs`.

## Decisions
- ADR 0004; policy decisions P1-P5 in the plan.
- Slice 14a: `BacktestRunRecord::new` is the only way to build a record (private fields, no `Default`); it refuses a missing or inconsistent field naming it. The params SHA-256 is supplied by the caller and checked for shape only (core has no hash dependency and the agreed tests use a dummy hash); the run assembler (15a) computes it. `BacktestRunRepo` has `insert_run` and `latest_assessed` only; no row = no evidence.

- Fix round (PR 264): a `Pass` needs positive pooled net after charges; walk-forward pooled trades equal the fold sum; `NoneLevied` needs zero trades; fold windows are disjoint and ordered; labels and params text refuse control characters. Approximate bases may still `Pass` (plan P1/P3; paper-only is enforced at G01, 17a). Slice 14b: the adapter validates lookup hash and strategy id and tests hash == SHA-256 of text.

## Known limits
Charges before 2026-11-20 are today's rates (approximate); daily bars only.

## Deferred
- 15-minute candidate view (defer: F17).
