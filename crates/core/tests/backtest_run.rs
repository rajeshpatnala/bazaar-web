//! F9E slice 14a (BZ-104 contract): `BacktestRunRecord` validation (AC-8, AC-9) and the
//! `BacktestRunRepo` port (AC-10). Written before the code: every constructor name below is
//! assumed and listed in the shared test list; adjust `base()` / `Fake` in ONE place if a name moves.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::str::FromStr;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, BacktestRunRepo, ChargesRange, CostBasis, FoldRow,
    InstrumentBasis, InstrumentRow, MAX_FOLDS, MAX_PARAMS_TEXT_LEN, Pooled, RunId, RunInterval,
    RunKind, RunRecordError, UniverseSource, Verdict,
};
use bazaar_core::clock::Clock;
use bazaar_core::evidence::UniverseBasis;
use bazaar_core::ports::RepoError;
use bazaar_core::testutil::FakeClock;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn clock() -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2026, 12, 8, 9, 30, 0).unwrap())
}

fn fold(i: u32, from: NaiveDate, to: NaiveDate) -> FoldRow {
    FoldRow {
        index: i,
        oos_from: from,
        oos_to: to,
        trades: 12,
        net_before_charges: dec("1500.50"),
        net_after_charges: dec("1210.25"),
    }
}

fn pooled() -> Pooled {
    Pooled {
        trades: 24, // the sum of the two base folds (SEC-264-1)
        net_before_charges: dec("6000.00"),
        net_after_charges: dec("4800.00"),
        profit_factor: Some(dec("1.45")),
        expectancy_r: Some(dec("0.21")),
        distinct_entry_dates: 10,
        skipped: 0,
        order_cap_skips: 0,
        worst_drawdown: None,
    }
}

/// A valid walk-forward input: all provenance present, 2 folds inside 2022-01-03..2026-12-04.
fn base() -> BacktestRunInput {
    BacktestRunInput {
        strategy_id: "orb".into(),
        strategy_version: 3,
        params_text: "k=1.5;n=20".into(),
        params_sha256: "a".repeat(64),
        kind: RunKind::WalkForward,
        interval: RunInterval::Day,
        data_from: d(2022, 1, 3),
        data_to: d(2026, 12, 4),
        universe: "nifty50".into(),
        universe_source: UniverseSource::ConfigNamed {
            name: "nifty50".into(),
        },
        universe_members: vec![101],
        universe_sha256: "d".repeat(64),
        universe_basis: UniverseBasis::CurrentMembers,
        instrument_rows: vec![InstrumentRow {
            token: 101,
            trades: 24,
            net_after_charges: dec("4800.00"),
            sum_r: Decimal::ZERO,
        }],
        cost_basis: CostBasis::Dated,
        instrument_basis: InstrumentBasis::AsOf,
        charges_config_sha256: "b".repeat(64),
        backtest_config_sha256: "c".repeat(64),
        charges: ChargesRange::Range {
            from: d(2026, 1, 5),
            to: d(2026, 11, 20),
        },
        trials: 6,
        folds: vec![
            fold(0, d(2024, 1, 1), d(2024, 6, 28)),
            fold(1, d(2024, 7, 1), d(2024, 12, 31)),
        ],
        pooled: pooled(),
        verdict: Verdict::Pass {
            basis: CostBasis::Dated,
        },
    }
}

/// Keep the single per-stock row equal to the pooled figures a test edited (the universe rules
/// are covered in `backtest_run_universe.rs`), then build.
fn build(mut i: BacktestRunInput) -> Result<BacktestRunRecord, RunRecordError> {
    i.instrument_rows[0].trades = i.pooled.trades;
    i.instrument_rows[0].net_after_charges = i.pooled.net_after_charges;
    i.pooled.distinct_entry_dates = i.pooled.distinct_entry_dates.min(i.pooled.trades);
    if i.pooled.trades > 0 {
        i.pooled.distinct_entry_dates = i.pooled.distinct_entry_dates.max(1);
    }
    // A plain run with trades carries its worst drawdown (rule covered in the universe tests).
    if i.kind == RunKind::Plain && i.pooled.trades > 0 && i.pooled.worst_drawdown.is_none() {
        i.pooled.worst_drawdown = Some(bazaar_core::backtest_run::WorstDrawdown {
            token: 101,
            max_drawdown: Decimal::ONE,
            max_drawdown_pct: Decimal::ONE,
        });
    }
    make_record(i, &clock())
}

/// Assert the refusal names exactly `field` (the rule that refused), not just any error.
fn refused_naming(input: BacktestRunInput, field: &str) {
    let err = build(input).expect_err("must be refused");
    assert_eq!(err.field(), field, "wrong rule refused: {err}");
}

// ---- AC-8 -------------------------------------------------------------------------------

#[test]
fn ac8_valid_record_holds_every_field_and_uses_the_callers_clock() {
    let r = make_record(base(), &clock()).unwrap();
    assert_eq!(r.strategy_id(), "orb");
    assert_eq!(r.strategy_version(), 3);
    assert_eq!(r.params_text(), "k=1.5;n=20");
    assert_eq!(r.params_sha256(), "a".repeat(64));
    assert_eq!(r.kind(), RunKind::WalkForward);
    assert_eq!(r.interval(), RunInterval::Day);
    assert_eq!(
        (r.data_from(), r.data_to()),
        (d(2022, 1, 3), d(2026, 12, 4))
    );
    assert_eq!(r.universe(), "nifty50");
    assert_eq!(r.cost_basis(), CostBasis::Dated);
    assert_eq!(r.instrument_basis(), InstrumentBasis::AsOf);
    assert_eq!(r.trials(), 6);
    assert_eq!(r.folds().len(), 2);
    assert_eq!(r.pooled().net_before_charges, dec("6000.00"));
    assert_eq!(r.pooled().net_after_charges, dec("4800.00"));
    assert!(matches!(r.verdict(), Verdict::Pass { .. }));
    // created_at is IST and equals the injected clock, never the wall clock.
    assert_eq!(r.created_at(), clock().now_ist());
    assert_eq!(r.created_at().timezone(), Kolkata);
}

#[test]
fn ac8_the_other_enum_values_are_accepted() {
    let mut i = base();
    i.kind = RunKind::Plain;
    i.folds = vec![];
    i.verdict = Verdict::NotAssessed;
    i.cost_basis = CostBasis::Approximate;
    i.instrument_basis = InstrumentBasis::Approximate;
    i.charges = ChargesRange::NoneLevied;
    i.pooled.trades = 0; // none levied means no trades (SEC-264-1)
    let r = build(i).unwrap();
    assert_eq!(r.cost_basis(), CostBasis::Approximate);
    assert_eq!(r.instrument_basis(), InstrumentBasis::Approximate);
    assert!(matches!(r.verdict(), Verdict::NotAssessed));
}

#[test]
fn ac8_fail_verdict_keeps_its_reasons() {
    let mut i = base();
    i.verdict = Verdict::Fail {
        reasons: vec!["folds 1 < 4".into(), "pf 0.9 < 1.2".into()],
    };
    let r = build(i).unwrap();
    match r.verdict() {
        Verdict::Fail { reasons } => assert_eq!(reasons.len(), 2),
        other => panic!("expected Fail, got {other:?}"),
    }
}

// ---- AC-9: one test per refusal; each asserts WHICH field ------------------------------------

#[test]
fn ac9_empty_strategy_id_names_strategy_id() {
    let mut i = base();
    i.strategy_id = String::new();
    refused_naming(i, "strategy_id");
}

#[test]
fn ac9_empty_params_text_names_params_text() {
    let mut i = base();
    i.params_text = String::new();
    refused_naming(i, "params_text");
}

#[test]
fn ac9_empty_params_hash_names_params_sha256() {
    let mut i = base();
    i.params_sha256 = String::new();
    refused_naming(i, "params_sha256");
}

#[test]
fn ac9_malformed_params_hash_names_params_sha256() {
    let mut i = base();
    i.params_sha256 = "xyz".into();
    refused_naming(i, "params_sha256");
}

#[test]
fn ac9_empty_universe_names_universe() {
    let mut i = base();
    i.universe = String::new();
    refused_naming(i, "universe");
}

#[test]
fn ac9_empty_charges_config_hash_names_charges_config_sha256() {
    let mut i = base();
    i.charges_config_sha256 = String::new();
    refused_naming(i, "charges_config_sha256");
}

#[test]
fn ac9_empty_backtest_config_hash_names_backtest_config_sha256() {
    let mut i = base();
    i.backtest_config_sha256 = String::new();
    refused_naming(i, "backtest_config_sha256");
}

#[test]
fn ac9_data_from_after_data_to_names_data_from() {
    let mut i = base();
    i.data_from = d(2026, 12, 5);
    i.data_to = d(2026, 12, 4);
    refused_naming(i, "data_from");
}

#[test]
fn ac9_one_day_range_is_allowed() {
    let mut i = base();
    i.data_from = d(2024, 1, 1);
    i.data_to = d(2024, 1, 1);
    i.folds = vec![fold(0, d(2024, 1, 1), d(2024, 1, 1))];
    i.pooled.trades = 12;
    assert!(build(i).is_ok());
}

#[test]
fn ac9_fold_starting_before_data_range_names_folds() {
    let mut i = base();
    i.folds = vec![fold(0, d(2021, 12, 31), d(2024, 6, 28))];
    refused_naming(i, "folds");
}

#[test]
fn ac9_fold_ending_after_data_range_names_folds() {
    let mut i = base();
    i.folds = vec![fold(0, d(2024, 1, 1), d(2026, 12, 5))];
    refused_naming(i, "folds");
}

#[test]
fn ac9_fold_with_from_after_to_names_folds() {
    let mut i = base();
    i.folds = vec![fold(0, d(2024, 6, 28), d(2024, 1, 1))];
    refused_naming(i, "folds");
}

#[test]
fn ac9_params_text_at_cap_is_ok_and_one_over_names_params_text() {
    let mut ok = base();
    ok.params_text = "x".repeat(MAX_PARAMS_TEXT_LEN);
    assert!(build(ok).is_ok());
    let mut over = base();
    over.params_text = "x".repeat(MAX_PARAMS_TEXT_LEN + 1);
    refused_naming(over, "params_text");
}

#[test]
fn ac9_folds_at_cap_is_ok_and_one_over_names_folds() {
    let many = |n: usize| -> Vec<FoldRow> {
        (0..n)
            .map(|k| {
                let from = d(2024, 1, 1) + chrono::Days::new(2 * k as u64); // disjoint windows
                fold(u32::try_from(k).unwrap(), from, from + chrono::Days::new(1))
            })
            .collect()
    };
    let mut ok = base();
    ok.folds = many(MAX_FOLDS);
    ok.pooled.trades = 12 * u32::try_from(MAX_FOLDS).unwrap();
    assert!(build(ok).is_ok());
    let mut over = base();
    over.folds = many(MAX_FOLDS + 1);
    refused_naming(over, "folds");
}

#[test]
fn ac9_pass_with_zero_folds_names_verdict() {
    let mut i = base();
    i.folds = vec![];
    i.pooled.trades = 0;
    i.verdict = Verdict::Pass {
        basis: CostBasis::Dated,
    };
    refused_naming(i, "verdict");
}

#[test]
fn pass_basis_must_match_cost_basis() {
    let mut i = base();
    i.verdict = Verdict::Pass {
        basis: CostBasis::Approximate,
    };
    refused_naming(i, "verdict");
    let mut i = base();
    i.cost_basis = CostBasis::Approximate;
    refused_naming(i, "verdict");
}

#[test]
fn ac9_fail_with_no_reasons_names_verdict() {
    let mut i = base();
    i.verdict = Verdict::Fail { reasons: vec![] };
    refused_naming(i, "verdict");
}

#[test]
fn ac9_zero_trials_names_trials() {
    let mut i = base();
    i.trials = 0;
    refused_naming(i, "trials");
}

#[test]
fn ac9_charges_range_reversed_names_charges() {
    let mut i = base();
    i.charges = ChargesRange::Range {
        from: d(2026, 11, 20),
        to: d(2026, 1, 5),
    };
    refused_naming(i, "charges");
}

#[test]
fn walk_forward_not_assessed_is_refused() {
    let mut i = base();
    i.verdict = Verdict::NotAssessed;
    let err = build(i).expect_err("must be refused");
    assert_eq!(err.field(), "verdict");
    assert!(
        err.to_string()
            .contains("a walk-forward run is always Pass or Fail"),
        "{err}"
    );
}

#[test]
fn ac9_plain_run_with_folds_names_folds() {
    let mut i = base();
    i.kind = RunKind::Plain;
    i.verdict = Verdict::NotAssessed;
    refused_naming(i, "folds");
}

#[test]
fn ac9_error_is_typed_and_displays_the_field() {
    let mut i = base();
    i.universe = String::new();
    let err: RunRecordError = build(i).unwrap_err();
    assert!(err.to_string().contains("universe"), "{err}");
}

// ---- AC-10: the port --------------------------------------------------------------------------

/// In-memory fake of the port: latest assessed = newest matching row that is not `NotAssessed`.
#[derive(Default)]
struct Fake(Mutex<Vec<BacktestRunRecord>>);

impl BacktestRunRepo for Fake {
    fn insert_run(
        &self,
        record: &BacktestRunRecord,
    ) -> impl Future<Output = Result<RunId, RepoError>> + Send {
        let mut g = self.0.lock().unwrap();
        g.push(record.clone());
        let id = RunId::from(i64::try_from(g.len()).unwrap());
        std::future::ready(Ok(id))
    }

    fn latest_assessed(
        &self,
        strategy_id: &str,
        strategy_version: u32,
        params_hash: &str,
    ) -> impl Future<Output = Result<Option<BacktestRunRecord>, RepoError>> + Send {
        let g = self.0.lock().unwrap();
        let hit = g
            .iter()
            .rev()
            .find(|r| {
                r.strategy_id() == strategy_id
                    && r.strategy_version() == strategy_version
                    && r.params_sha256() == params_hash
                    && !matches!(r.verdict(), Verdict::NotAssessed)
            })
            .cloned();
        std::future::ready(Ok(hit))
    }

    fn assessed_universes(
        &self,
        _strategy_id: &str,
        _strategy_version: u32,
    ) -> impl Future<Output = Result<Vec<String>, RepoError>> + Send {
        std::future::ready(Ok(Vec::new()))
    }
}

fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

#[test]
fn ac10_port_insert_then_latest_assessed_round_trips() {
    let repo = Fake::default();
    let rec = make_record(base(), &clock()).unwrap();
    let _id: RunId = block_on(repo.insert_run(&rec)).unwrap();
    let got = block_on(repo.latest_assessed("orb", 3, &"a".repeat(64))).unwrap();
    assert_eq!(got.expect("row").params_sha256(), "a".repeat(64));
}

#[test]
fn ac10_no_row_is_none_not_a_default_pass() {
    // "No row = no evidence": an empty repo answers Ok(None), never an invented record.
    let repo = Fake::default();
    assert!(
        block_on(repo.latest_assessed("orb", 3, &"a".repeat(64)))
            .unwrap()
            .is_none()
    );
}

#[test]
fn ac10_not_assessed_run_is_not_returned_as_assessed() {
    let repo = Fake::default();
    let mut i = base();
    i.kind = RunKind::Plain;
    i.folds = vec![];
    i.verdict = Verdict::NotAssessed;
    let rec = build(i).unwrap();
    block_on(repo.insert_run(&rec)).unwrap();
    assert!(
        block_on(repo.latest_assessed("orb", 3, &"a".repeat(64)))
            .unwrap()
            .is_none()
    );
}

#[test]
fn ac10_other_version_or_params_hash_is_no_evidence() {
    let repo = Fake::default();
    let rec = make_record(base(), &clock()).unwrap();
    block_on(repo.insert_run(&rec)).unwrap();
    assert!(
        block_on(repo.latest_assessed("orb", 4, &"a".repeat(64)))
            .unwrap()
            .is_none()
    );
    assert!(
        block_on(repo.latest_assessed("orb", 3, &"d".repeat(64)))
            .unwrap()
            .is_none()
    );
}

/// The port's rustdoc must state the rule (read the source: rustdoc text is not reachable at runtime).
#[test]
fn ac10_port_doc_says_no_row_means_no_evidence() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/backtest_run.rs"))
        .unwrap()
        .to_lowercase();
    assert!(src.contains("no row = no evidence"), "doc line missing");
}

// ---- developer additions (pre-pr review) ----------------------------------------------------

#[test]
fn label_and_reason_caps_name_their_field() {
    use bazaar_core::backtest_run::{MAX_LABEL_LEN, MAX_REASONS};
    let mut ok = base();
    ok.strategy_id = "x".repeat(MAX_LABEL_LEN);
    assert!(build(ok).is_ok());
    let mut i = base();
    i.strategy_id = "x".repeat(MAX_LABEL_LEN + 1);
    refused_naming(i, "strategy_id");
    let mut i = base();
    i.universe = "x".repeat(MAX_LABEL_LEN + 1);
    refused_naming(i, "universe");
    let mut i = base();
    i.verdict = Verdict::Fail {
        reasons: vec!["r".into(); MAX_REASONS + 1],
    };
    refused_naming(i, "verdict");
    let mut i = base();
    i.verdict = Verdict::Fail {
        reasons: vec!["ok".into(), " ".into()],
    };
    refused_naming(i, "verdict");
}

#[test]
fn plain_run_with_an_assessed_verdict_names_verdict() {
    let mut i = base();
    i.kind = RunKind::Plain;
    i.folds = vec![];
    i.verdict = Verdict::Fail {
        reasons: vec!["x".into()],
    };
    refused_naming(i, "verdict");
}

#[test]
fn duplicate_or_out_of_order_fold_index_names_folds() {
    for (a, b) in [(1, 1), (2, 1)] {
        let mut i = base();
        i.folds = vec![
            fold(a, d(2024, 1, 1), d(2024, 2, 1)),
            fold(b, d(2024, 3, 1), d(2024, 4, 1)),
        ];
        refused_naming(i, "folds");
    }
}

#[test]
fn from_stored_keeps_the_stored_time_and_validates_like_new() {
    let at = Kolkata.with_ymd_and_hms(2026, 1, 2, 10, 0, 0).unwrap();
    let r = BacktestRunRecord::from_stored(base(), at).unwrap();
    assert_eq!(r.created_at(), at);
    let mut bad = base();
    bad.universe = String::new();
    assert_eq!(
        BacktestRunRecord::from_stored(bad, at).unwrap_err().field(),
        "universe"
    );
}

#[test]
fn over_cap_params_text_is_not_echoed_in_the_error() {
    let mut i = base();
    i.params_text = "SECRETPARAMS".repeat(MAX_PARAMS_TEXT_LEN);
    let e = build(i).unwrap_err();
    assert!(!e.to_string().contains("SECRETPARAMS"));
    assert!(e.to_string().len() < 200);
}

// ---- fix round SEC-264-1..3 ------------------------------------------------------------------

#[test]
fn pass_with_negative_net_refused() {
    for net in ["-0.01", "0"] {
        let mut i = base();
        i.pooled.net_after_charges = dec(net);
        refused_naming(i, "verdict");
    }
    // A Fail may carry a negative net.
    let mut i = base();
    i.pooled.net_after_charges = dec("-5");
    i.verdict = Verdict::Fail {
        reasons: vec!["net < 0".into()],
    };
    assert!(build(i).is_ok());
}

#[test]
fn pooled_trades_must_equal_fold_sum() {
    let mut i = base();
    i.pooled.trades = 25; // folds sum to 24
    refused_naming(i, "pooled");
}

#[test]
fn none_levied_with_trades_refused() {
    let mut i = base();
    i.pooled.trades = 24;
    i.charges = ChargesRange::NoneLevied;
    refused_naming(i, "charges");
}

#[test]
fn approximate_bases_may_still_pass() {
    let mut i = base();
    i.pooled.trades = 24;
    i.cost_basis = CostBasis::Approximate;
    i.instrument_basis = InstrumentBasis::Approximate;
    i.verdict = Verdict::Pass {
        basis: CostBasis::Approximate,
    };
    assert!(build(i).is_ok());
}

#[test]
fn overlapping_folds_refused() {
    for (a_to, b_from) in [
        (d(2024, 6, 28), d(2024, 6, 28)),
        (d(2024, 6, 28), d(2024, 6, 1)),
    ] {
        let mut i = base();
        i.pooled.trades = 24;
        i.folds = vec![
            fold(0, d(2024, 1, 1), a_to),
            fold(1, b_from, d(2024, 12, 31)),
        ];
        refused_naming(i, "folds");
    }
}

#[test]
fn label_with_newline_refused() {
    let mut i = base();
    i.strategy_id = "orb\nx".into();
    refused_naming(i, "strategy_id");
    let mut i = base();
    i.universe = "nifty\t50".into();
    refused_naming(i, "universe");
    let mut i = base();
    i.params_text = "k=1\0".into();
    refused_naming(i, "params_text");
    let mut i = base();
    i.verdict = Verdict::Fail {
        reasons: vec!["a\r\nb".into()],
    };
    refused_naming(i, "verdict");
}

/// Security allow-list pin: `backtest_run.rs` may mention `Verdict::Pass` only at the two existing
/// reads (the "is it a pass" check and the basis read). A third site could mint a pass: fail loudly.
#[test]
fn verdict_pass_sites_in_backtest_run_are_pinned_to_the_two_reads() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/backtest_run.rs"))
        .unwrap();
    let prod = src.split("#[cfg(test)]").next().unwrap();
    // One entry per occurrence (not per line), so two uses on one line count twice.
    let sites: Vec<(usize, &str)> = prod
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim_start().starts_with("//"))
        .flat_map(|(n, l)| {
            std::iter::repeat_n((n + 1, l.trim()), l.matches("Verdict::Pass").count())
        })
        .collect();
    assert_eq!(
        sites.len(),
        2,
        "Verdict::Pass sites in backtest_run.rs changed (expected 2 reads): {sites:?}"
    );
    assert!(
        sites.iter().all(|(_, l)| {
            (l.matches("Verdict::Pass").count() == 1)
                && (l.contains("matches!(i.verdict, Verdict::Pass { .. })")
                    || l.starts_with("Verdict::Pass { basis } =>"))
        }),
        "a Verdict::Pass site is not one of the two known reads (no construction allowed): {sites:?}"
    );
}

/// 16b2 (AC-91): a walk-forward record is built only by `new_walk_forward`, a plain one by `new`.
/// Fixtures keep calling this one name; the constructor follows the input's kind.
fn make_record(
    i: bazaar_core::backtest_run::BacktestRunInput,
    clock: &dyn bazaar_core::clock::Clock,
) -> Result<bazaar_core::backtest_run::BacktestRunRecord, bazaar_core::backtest_run::RunRecordError>
{
    if i.kind == bazaar_core::backtest_run::RunKind::WalkForward {
        bazaar_core::backtest_run::BacktestRunRecord::new_walk_forward(i, clock)
    } else {
        bazaar_core::backtest_run::BacktestRunRecord::new(i, clock)
    }
}
