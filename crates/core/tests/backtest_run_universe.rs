//! F9E slice 14c (tests first): universe, per-instrument rows and skip counts on
//! `BacktestRunRecord` (AC-60, AC-61, AC-88). Every new name is assumed and listed in the shared
//! test list; adjust `base()` / `plain()` in ONE place if a name moves. Refusals assert WHICH
//! field refused (`RunRecordError::field()`), never a catch-all.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::str::FromStr;

use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, ChargesRange, CostBasis, FoldRow, InstrumentBasis,
    InstrumentRow, MAX_LABEL_LEN, MAX_UNIVERSE_MEMBERS, Pooled, RunInterval, RunKind,
    UniverseSource, Verdict, WorstDrawdown,
};
use bazaar_core::evidence::UniverseBasis;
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

fn row(token: u64, trades: u32, net: &str, r: &str) -> InstrumentRow {
    InstrumentRow {
        token,
        trades,
        net_after_charges: dec(net),
        sum_r: dec(r),
    }
}

/// Three members, 24 trades, Rs 4800 after charges; one member (309) has no trades.
fn rows3() -> Vec<InstrumentRow> {
    vec![
        row(101, 10, "3000.00", "4.5"),
        row(205, 14, "1800.00", "2.1"),
        row(309, 0, "0", "0"),
    ]
}

fn pooled() -> Pooled {
    Pooled {
        trades: 24,
        net_before_charges: dec("6000.00"),
        net_after_charges: dec("4800.00"),
        profit_factor: Some(dec("1.45")),
        expectancy_r: Some(dec("0.21")),
        distinct_entry_dates: 20,
        skipped: 7,
        order_cap_skips: 3,
        worst_drawdown: None, // a walk-forward record stores none
    }
}

fn fold(i: u32, from: NaiveDate, to: NaiveDate, trades: u32) -> FoldRow {
    FoldRow {
        index: i,
        oos_from: from,
        oos_to: to,
        trades,
        net_before_charges: dec("3000.00"),
        net_after_charges: dec("2400.00"),
    }
}

/// A valid walk-forward input over the config-named universe "nifty50".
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
        universe_members: vec![101, 205, 309],
        universe_sha256: "d".repeat(64),
        universe_basis: UniverseBasis::CurrentMembers,
        instrument_rows: rows3(),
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
            fold(0, d(2024, 1, 1), d(2024, 6, 28), 12),
            fold(1, d(2024, 7, 1), d(2024, 12, 31), 12),
        ],
        pooled: pooled(),
        verdict: Verdict::Pass {
            basis: CostBasis::Dated,
        },
    }
}

/// A valid plain run: no folds, not assessed, worst single-stock drawdown present.
fn plain() -> BacktestRunInput {
    let mut i = base();
    i.kind = RunKind::Plain;
    i.folds = vec![];
    i.verdict = Verdict::NotAssessed;
    i.pooled.worst_drawdown = Some(WorstDrawdown {
        token: 205,
        max_drawdown: dec("900.00"),
        max_drawdown_pct: dec("4.5"),
    });
    i
}

fn refused_naming(input: BacktestRunInput, field: &str) {
    let err = make_record(input, &clock()).expect_err("must be refused");
    assert_eq!(err.field(), field, "wrong rule refused: {err}");
}

/// `n` ascending members; the first carries all 24 trades, the rest are zero rows.
fn many(n: u64) -> (Vec<u64>, Vec<InstrumentRow>) {
    let members: Vec<u64> = (1..=n).collect();
    let rows = members
        .iter()
        .map(|&t| {
            if t == 1 {
                row(t, 24, "4800.00", "6.6")
            } else {
                row(t, 0, "0", "0")
            }
        })
        .collect();
    (members, rows)
}

// ---- AC-60 ------------------------------------------------------------------------------

#[test]
fn ac60_valid_record_holds_universe_and_dates() {
    let r = make_record(base(), &clock()).unwrap();
    assert_eq!(
        r.universe_source(),
        &UniverseSource::ConfigNamed {
            name: "nifty50".into()
        }
    );
    assert_eq!(r.universe_members(), &[101, 205, 309]);
    assert_eq!(r.universe_sha256(), "d".repeat(64));
    assert_eq!(r.universe_basis(), UniverseBasis::CurrentMembers);
    assert_eq!(r.universe(), "nifty50");
    assert_eq!(r.pooled().distinct_entry_dates, 20);
}

#[test]
fn ac60_config_named_label_must_equal_the_name() {
    let mut i = base();
    i.universe = "nifty100".into();
    refused_naming(i, "universe");
}

#[test]
fn ac60_config_named_name_follows_the_label_text_rules() {
    for bad in [
        String::new(),
        "ni\nfty".into(),
        "x".repeat(MAX_LABEL_LEN + 1),
    ] {
        let mut i = base();
        i.universe = bad.clone();
        i.universe_source = UniverseSource::ConfigNamed { name: bad };
        refused_naming(i, "universe");
    }
}

#[test]
fn record_refuses_bad_universe() {
    // empty
    let mut i = base();
    i.universe_members = vec![];
    i.instrument_rows = vec![];
    refused_naming(i, "universe_members");
    // unsorted
    let mut i = base();
    i.universe_members = vec![205, 101, 309];
    refused_naming(i, "universe_members");
    // duplicated (a sorted list with a repeat: ascending alone is not enough)
    let mut i = base();
    i.universe_members = vec![101, 205, 205];
    refused_naming(i, "universe_members");
    // descending
    let mut i = base();
    i.universe_members = vec![309, 205, 101];
    refused_naming(i, "universe_members");
}

#[test]
fn record_refuses_over_cap_members_and_accepts_exactly_the_cap() {
    let cap = u64::try_from(MAX_UNIVERSE_MEMBERS).unwrap();
    let (members, rows) = many(cap);
    let mut ok = base();
    ok.universe_members = members;
    ok.instrument_rows = rows;
    make_record(ok, &clock()).expect("exactly the cap is accepted");

    let (members, rows) = many(cap + 1);
    let mut over = base();
    over.universe_members = members;
    over.instrument_rows = rows;
    refused_naming(over, "universe_members");
}

#[test]
fn record_refuses_bad_universe_hash_shape() {
    for bad in [
        String::new(),
        "d".repeat(63),
        "d".repeat(65),
        "D".repeat(64), // uppercase is not lowercase hex
        "g".repeat(64),
    ] {
        let mut i = base();
        i.universe_sha256 = bad;
        refused_naming(i, "universe_sha256");
    }
}

#[test]
fn adhoc_universe_cannot_pass() {
    let mut i = base();
    i.universe_source = UniverseSource::AdHoc;
    refused_naming(i, "universe_source");
}

#[test]
fn adhoc_universe_may_fail_or_be_a_plain_run() {
    let mut i = base();
    i.universe_source = UniverseSource::AdHoc;
    i.verdict = Verdict::Fail {
        reasons: vec!["net after charges is not positive: -1 < 0".into()],
    };
    make_record(i, &clock()).expect("AdHoc + Fail is allowed");

    let mut p = plain();
    p.universe_source = UniverseSource::AdHoc;
    make_record(p, &clock()).expect("AdHoc + plain is allowed");
}

#[test]
fn record_refuses_distinct_dates_above_trades() {
    let mut i = base();
    i.pooled.distinct_entry_dates = 25; // trades are 24
    refused_naming(i, "distinct_entry_dates");
    let mut i = base();
    i.pooled.distinct_entry_dates = 24; // equal is fine
    make_record(i, &clock()).expect("dates == trades is allowed");
}

#[test]
fn zero_distinct_dates_with_zero_trades_is_accepted_and_errors_never_echo_the_name() {
    let mut i = plain();
    i.pooled.trades = 0;
    i.pooled.net_before_charges = Decimal::ZERO;
    i.pooled.net_after_charges = Decimal::ZERO;
    i.pooled.distinct_entry_dates = 0;
    i.pooled.profit_factor = None;
    i.pooled.expectancy_r = None;
    i.pooled.worst_drawdown = None;
    i.instrument_rows = vec![
        row(101, 0, "0", "0"),
        row(205, 0, "0", "0"),
        row(309, 0, "0", "0"),
    ];
    i.charges = ChargesRange::NoneLevied;
    make_record(i, &clock()).expect("0 dates with 0 trades");

    let mut bad = base();
    bad.universe = "secret\nname".into();
    bad.universe_source = UniverseSource::ConfigNamed {
        name: "secret\nname".into(),
    };
    let err = make_record(bad, &clock()).unwrap_err();
    assert!(!err.to_string().contains("secret"), "name echoed: {err}");
}

#[test]
fn record_refuses_zero_distinct_dates_when_there_are_trades() {
    let mut i = base();
    i.pooled.distinct_entry_dates = 0;
    refused_naming(i, "distinct_entry_dates");
}

// ---- AC-61 ------------------------------------------------------------------------------

#[test]
fn ac61_member_without_trades_has_a_zero_row_and_rows_are_kept() {
    let r = make_record(base(), &clock()).unwrap();
    let rows = r.instrument_rows();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2], row(309, 0, "0", "0"));
    assert_eq!(rows[0].sum_r, dec("4.5"));
}

#[test]
fn instrument_rows_sum_to_pooled() {
    // trades one short
    let mut i = base();
    i.instrument_rows[0].trades = 9;
    refused_naming(i, "instrument_rows");
    // trades one over
    let mut i = base();
    i.instrument_rows[1].trades = 15;
    refused_naming(i, "instrument_rows");
    // net after charges off by one paisa
    let mut i = base();
    i.instrument_rows[0].net_after_charges = dec("3000.01");
    refused_naming(i, "instrument_rows");
    // trades still sum to 24, but the net does not
    let mut i = base();
    i.instrument_rows[0].trades = 11;
    i.instrument_rows[1].trades = 13;
    i.instrument_rows[1].net_after_charges = dec("1700.00");
    refused_naming(i, "instrument_rows");
}

#[test]
fn instrument_row_outside_universe_refused() {
    let mut i = base();
    i.instrument_rows[2] = row(999, 0, "0", "0"); // 999 is not a member; 309 now has no row
    refused_naming(i, "instrument_rows");
    // an extra row beyond the members, sums still equal
    let mut i = base();
    i.instrument_rows.push(row(777, 0, "0", "0"));
    refused_naming(i, "instrument_rows");
}

#[test]
fn instrument_member_without_a_row_refused() {
    let mut i = base();
    i.instrument_rows.pop(); // 309 (the zero row) is gone; sums still equal
    refused_naming(i, "instrument_rows");
}

#[test]
fn instrument_row_listed_twice_refused() {
    let mut i = base();
    i.instrument_rows[2] = row(205, 0, "0", "0"); // 205 twice, 309 missing
    refused_naming(i, "instrument_rows");
}

// ---- AC-88 ------------------------------------------------------------------------------

#[test]
fn ac88_record_keeps_skip_counts() {
    let r = make_record(base(), &clock()).unwrap();
    assert_eq!(r.pooled().skipped, 7);
    assert_eq!(r.pooled().order_cap_skips, 3);
}

#[test]
fn order_cap_skips_above_skipped_refused() {
    let mut i = base();
    i.pooled.order_cap_skips = 8; // skipped is 7
    refused_naming(i, "order_cap_skips");
    let mut i = base();
    i.pooled.order_cap_skips = 7; // equal is fine
    make_record(i, &clock()).expect("cap skips == skipped is allowed");
}

#[test]
fn plain_record_keeps_worst_single_stock_drawdown_with_its_token() {
    let r = make_record(plain(), &clock()).unwrap();
    let w = r
        .pooled()
        .worst_drawdown
        .as_ref()
        .expect("plain with trades");
    assert_eq!(w.token, 205);
    assert_eq!(w.max_drawdown, dec("900.00"));
    assert_eq!(w.max_drawdown_pct, dec("4.5"));
}

#[test]
fn drawdown_token_must_be_a_member() {
    let mut i = plain();
    i.pooled.worst_drawdown.as_mut().unwrap().token = 999;
    refused_naming(i, "worst_drawdown");
}

#[test]
fn drawdown_is_none_when_no_trades_and_none_for_walk_forward() {
    // a plain run with no trades holds no drawdown (a Some is refused)
    let mut i = plain();
    i.pooled.trades = 0;
    i.pooled.net_before_charges = Decimal::ZERO;
    i.pooled.net_after_charges = Decimal::ZERO;
    i.pooled.distinct_entry_dates = 0;
    i.pooled.profit_factor = None;
    i.pooled.expectancy_r = None;
    i.instrument_rows = vec![
        row(101, 0, "0", "0"),
        row(205, 0, "0", "0"),
        row(309, 0, "0", "0"),
    ];
    i.charges = ChargesRange::NoneLevied;
    refused_naming(i.clone(), "worst_drawdown");
    i.pooled.worst_drawdown = None;
    make_record(i, &clock()).expect("no trades, no drawdown");

    // a walk-forward record stores none
    let mut w = base();
    w.pooled.worst_drawdown = Some(WorstDrawdown {
        token: 101,
        max_drawdown: dec("100.00"),
        max_drawdown_pct: dec("1.0"),
    });
    refused_naming(w, "worst_drawdown");
}

#[test]
fn drawdown_must_not_be_negative() {
    let mut i = plain();
    i.pooled.worst_drawdown.as_mut().unwrap().max_drawdown = dec("-1");
    refused_naming(i, "worst_drawdown");
}

#[test]
fn plain_run_with_trades_needs_a_worst_drawdown() {
    let mut i = plain();
    assert!(i.pooled.trades > 0, "fixture");
    i.pooled.worst_drawdown = None;
    refused_naming(i, "worst_drawdown");
}

#[test]
fn plain_record_with_trades_requires_worst_drawdown() {
    // The read side holds the same rule: a stored row with trades and no drawdown is corrupt.
    let at = make_record(plain(), &clock())
        .unwrap()
        .created_at();
    let mut i = plain();
    i.pooled.worst_drawdown = None;
    let err = BacktestRunRecord::from_stored(i, at).expect_err("must be refused");
    assert_eq!(err.field(), "worst_drawdown");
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
