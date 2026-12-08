# F9E: backtest evidence for G01

Status: building (slice 13b: as-of lot and tick in the engine). Plan: `.agents/plans/F9E-evidence.md`. ADR 0004. Not investment advice: a backtest is evidence, not a promise.

Summary: stored, provenance-carrying backtest runs and verdicts that feed G01 (paper may use approximate charges, live never). Owner area: `crates/backtest`, `crates/core/src/backtest_run.rs`, `crates/store` (backtest runs), `crates/cli` backtest, `crates/risk` G01, `crates/server/src/evidence.rs`.

## Decisions
- ADR 0004; policy decisions P1-P5 in the plan.
- Slice 14a: `BacktestRunRecord::new` is the only way to build a record (private fields, no `Default`); it refuses a missing or inconsistent field naming it. The params SHA-256 is supplied by the caller and checked for shape only (core has no hash dependency and the agreed tests use a dummy hash); the run assembler (15a) computes it. `BacktestRunRepo` has `insert_run` and `latest_assessed` only; no row = no evidence.

- Fix round (PR 264): a `Pass` needs positive pooled net after charges; walk-forward pooled trades equal the fold sum; `NoneLevied` needs zero trades; fold windows are disjoint and ordered; labels and params text refuse control characters. Approximate bases may still `Pass` (plan P1/P3; paper-only use is enforced at G01, slice 17a).
- For slice 14b (SEC-264-3, SEC-264-4): the adapter validates `latest_assessed` arguments (hash with the 64 lowercase hex rule, strategy id length) and has a test that stored `params_sha256` equals SHA-256 of `params_text`.
- Slice 13b: `RunSpec` takes an `InstrumentHistory`; each bar after the warm-up reads the row of its IST date. A signal is sized and gated with the decision bar's row; a quantity that is not whole lots on the fill bar is skipped (`RunOutput::lot_skips`), never resized. A resting stop keeps its level across a tick change, its fill rounds against the trader on the exit bar's tick, and a tighten never lowers it. Walk-forward does not pool `snapshot_dates` or `lot_skips`: the run assembler (15a) collects them from each run.
- Fix round (PR 268): the stop booked for risk and R is the level the order rests at (floored on the fill bar's tick), so both agree after a tick change. A signal whose `signal_bar_time` is not the decision bar's close is refused. `provenance::build` refuses a charged run with no snapshot dates.
- Slice 17a: G01 refuses an unknown cost basis, and an approximate one unless `mode.live` is known false and the risk mode is paper; neither refusal can be overridden, and exits are unaffected. The live scanner and server report the basis as unknown until slice 17b reads it, with the figures, from one stored run; until then no entry passes G01 on stored evidence. A backtest's basis follows its history policy (`LatestForAll` is approximate), so an approximate walk-forward needs a paper gate config. Under any other config G01 refuses every entry (fail closed); part 2 of this slice turns that into a start-up error.

## Known limits
Charges before 2026-11-20 are today's rates (approximate); daily bars only.

## Deferred
- 15-minute candidate view (defer: F17).
- CR-264-1: defer: slice 15a (run_assembler_hashes_params_text)
- defer: slice 15a (later_non_equity_snapshot_refused)
