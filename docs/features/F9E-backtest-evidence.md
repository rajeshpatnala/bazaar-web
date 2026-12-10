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
- Slice 15a1 (PR 297): `bazaar_cli::backtest::assemble` reads, per symbol, the adjusted daily candles of `from..=to` and the snapshots in force on or inside the range; it writes nothing and has no caller before 15b1; the clock is not read. It refuses a non-daily interval, an inverted range, a bad universe, a non-cash exchange, a missing trading day (first date), a bar on a closed day (`NonTradingDayBar`, AC-80), an unadjusted or duplicate bar, a store error (source and symbol) and an unreadable `calendar.toml`. No widening: a bar before the first snapshot refuses with `NoInstrumentSnapshot`. No non-equity check until 15a2.
- Slice 15a2: dates before a symbol's first snapshot use its earliest one (P3 = Q139). When nothing is stored in or before the range, a second read (`to` to 9999-12-31, so the store's text dates compare) finds it and only the earliest row is kept. The assembler re-dates that row to `from` after `InstrumentHistory::new` has checked it on its stored date; `as_of` is unchanged. `Assembly::instrument_basis()` is `Approximate` when any symbol was widened (paper only (P3), enforced by slice 17a3 (AC-83)), and `Assembly::widened_from(symbol)` gives the real date. Every returned row must be the requested symbol and exchange (`SnapshotForOtherInstrument`, AC-81, also rows dropped later). Every row the run reads must be type EQ with a segment equal to the requested exchange code, compared verbatim (`NonEquity`, AC-57); F&O is never widened. Both checks run before any history is built.
- Slice 17a (PR 273) and 17a2 (AC-77): a backtest on approximate charges refuses to build its gate (`GatePolicy::new`) unless the gate config's mode, read from `config/risk.toml`, is paper; the error says "approximate costs count for paper only: the gate config's mode is <mode>" and no run starts. 17a2 adds the unit test `approximate_costs_need_a_paper_gate_config_and_say_so` (semi_auto and auto refused, paper builds and trades, Dated and Unknown build in every mode); no production change and no mode setter on `GateConfig`.
- LIVE slices 0a (PR 299) and 0a2 (RES-1): `bazaar_core::evidence::RunEvidence` holds one pooled run's figures plus one stock's own, checked by `RunEvidence::new`. `bazaar_scanner::EvidenceSource::run_evidence(strategy_id, instrument_token, as_of)` is the required port method (no default body): `Some` only for a member of the run's universe in the same segment (cash equity, daily), and every figure, walk-forward pass included, comes only from trades and folds closed before `as_of`. G01 reads only the pooled part. Not used yet: no caller and no real adapter (17b1); the existing fakes return `None`.

## Known limits
Charges before 2026-11-20 are today's rates (approximate); daily bars only.

## Deferred
- 15-minute candidate view (defer: F17).
- CR-264-1: defer: slice 15a (run_assembler_hashes_params_text)
- defer: slice 15a (later_non_equity_snapshot_refused)
- SEC-297-1: defer: slice 15b1 (check_request_refuses_bidi_and_overlong_symbol), owner Q229
- SEC-297-2: defer: slice 15a2 (read_history_refuses_rows_for_another_symbol), owner Q229
- CR-297-5: defer: next slice (nit; team.md nit_policy = defer)
- CR-297-6: defer: next slice (nit; team.md nit_policy = defer)
- SEC-273-2: defer: slice 17a part 2 (cost_basis_scan_trips_on_planted_field_assignment)
- CR-280-2: defer: slice 14b (reviewer suggested)
- 64-lowercase-hex rule written twice (core/src/backtest_run.rs:214 `is_sha256`, store/src/backtest_runs.rs:62 `is_hash`): one pub fn in core used by store, with a test (defer: backlog, normal, tech lead 2026-12-10).
