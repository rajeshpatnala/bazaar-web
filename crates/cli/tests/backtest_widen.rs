//! F9E-evidence slice 15a2: earliest-snapshot widening (AC-18, AC-46) and the checks on every
//! snapshot row the run reads: cash equity only (AC-57), the asked instrument only (AC-81).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod backtest_support;

use backtest_support::*;
use bazaar_backtest::BacktestError;
use bazaar_cli::backtest::{AssembleError, Assembly, SourceKind, assemble};
use bazaar_core::backtest_run::InstrumentBasis;
use bazaar_core::instrument::{Exchange, InstrumentType};
use bazaar_core::ports::{InstrumentRepo, InstrumentSnapshot, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;

/// A date after the default range (and not after the fake clock's today).
fn after_to() -> NaiveDate {
    date(2027, 1, 4)
}

fn lot(a: &Assembly, symbol: &str, day: NaiveDate) -> u32 {
    a.history(symbol).unwrap().as_of(day).unwrap().lot_size
}

/// `as_of` is not loosened: the widened history still has nothing before the run's first day.
fn assert_nothing_before_from(a: &Assembly, symbol: &str) {
    let day = from().pred_opt().unwrap();
    let got = a.history(symbol).unwrap().as_of(day);
    assert!(
        matches!(&got, Err(BacktestError::NoInstrumentSnapshot { on, .. }) if *on == day),
        "{got:?}"
    );
}

// ---------------------------------------------------------------- AC-18: widening

#[tokio::test]
async fn ac18_bars_before_the_first_snapshot_use_it_and_are_approximate() {
    let days = World::one().days();
    // The first snapshot: the second bar, mid-range, the last day, after the whole range.
    for first in [days[1], days[3], to(), after_to()] {
        let mut w = World::one();
        w.rows("ABC", &[(first, "EQ", "0.10", 5)]);
        let a = w.ok(&request(&["ABC"])).await;
        assert_eq!(
            a.instrument_basis(),
            InstrumentBasis::Approximate,
            "{first}"
        );
        for day in [days[0], days[1], to()] {
            let i = a.history("ABC").unwrap().as_of(day).unwrap();
            assert_eq!((i.lot_size, i.tick_size), (5, d("0.10")), "{first} {day}");
        }
        assert_nothing_before_from(&a, "ABC");
        assert_eq!(a.widened_from("ABC"), Some(first));
        // Widening changes the history only, never the bars.
        let got: Vec<_> = a.bars("ABC").unwrap().iter().map(bar_date).collect();
        assert_eq!(got, days);
    }
}

#[tokio::test]
async fn ac18_a_snapshot_on_or_before_the_first_bar_is_as_of() {
    // On the first bar.
    let a = World::one().ok(&request(&["ABC"])).await;
    assert_eq!(a.instrument_basis(), InstrumentBasis::AsOf);
    assert_eq!(a.widened_from("ABC"), None);

    // Before `from`.
    let mut w = World::one();
    w.rows("ABC", &[(date(2026, 11, 2), "EQ", "0.05", 3)]);
    let a = w.ok(&request(&["ABC"])).await;
    assert_eq!(a.instrument_basis(), InstrumentBasis::AsOf);
    assert_eq!(lot(&a, "ABC", from()), 3);

    // `from` is a Saturday and the snapshot is dated the first bar: no bar precedes it.
    let w = World::one();
    let req = request_over(&["ABC"], date(2026, 11, 21), to());
    let a = w.ok(&req).await;
    assert_eq!(a.instrument_basis(), InstrumentBasis::AsOf);
}

#[tokio::test]
async fn ac18_one_widened_symbol_of_two_makes_the_run_approximate() {
    // The widened symbol first, then second: neither order may reset the label.
    for widened in ["ABC", "XYZ"] {
        let mut w = World::one();
        w.add("XYZ");
        let later = w.days()[3];
        w.rows(widened, &[(later, "EQ", "0.05", 5)]);
        let a = w.ok(&request(&["ABC", "XYZ"])).await;
        assert_eq!(
            a.instrument_basis(),
            InstrumentBasis::Approximate,
            "{widened}"
        );
        let other = if widened == "ABC" { "XYZ" } else { "ABC" };
        assert_eq!(lot(&a, widened, from()), 5);
        assert_eq!(lot(&a, other, from()), 1);
        assert_eq!(a.widened_from(widened), Some(later));
        assert_eq!(a.widened_from(other), None);
    }
}

#[tokio::test]
async fn ac18_the_earliest_of_two_later_snapshots_is_used() {
    let days = World::one().days();
    // Both inside the range, handed over newest first.
    let mut w = World::one();
    w.rows(
        "ABC",
        &[(days[8], "EQ", "0.05", 7), (days[3], "EQ", "0.05", 5)],
    );
    let a = w.ok(&request(&["ABC"])).await;
    assert_eq!(lot(&a, "ABC", days[0]), 5);
    assert_eq!(lot(&a, "ABC", days[8]), 7);
    assert_eq!(a.instrument_basis(), InstrumentBasis::Approximate);
    assert_eq!(a.widened_from("ABC"), Some(days[3]));

    // Both after `to`: only the earliest is read; the later one never reaches the run.
    let mut w = World::one();
    w.rows(
        "ABC",
        &[
            (date(2026, 12, 28), "EQ", "0.05", 3),
            (after_to(), "EQ", "0.05", 50),
        ],
    );
    let a = w.ok(&request(&["ABC"])).await;
    assert_eq!(lot(&a, "ABC", from()), 3);
    assert_eq!(lot(&a, "ABC", after_to()), 3);
    assert_eq!(a.widened_from("ABC"), Some(date(2026, 12, 28)));

    // One inside the range, one after `to`: the later one is dropped.
    let mut w = World::one();
    w.history.ignore_range = true;
    w.rows(
        "ABC",
        &[(days[3], "EQ", "0.05", 5), (after_to(), "EQ", "0.05", 50)],
    );
    let a = w.ok(&request(&["ABC"])).await;
    assert_eq!(lot(&a, "ABC", from()), 5);
    assert_eq!(lot(&a, "ABC", after_to()), 5);
}

#[tokio::test]
async fn ac18_no_snapshot_at_all_is_refused_naming_the_date() {
    for ignore_range in [false, true] {
        let mut w = World::one();
        w.history.rows.clear();
        w.history.ignore_range = ignore_range;
        let e = w.refused(&request(&["ABC"])).await;
        assert!(
            matches!(&e, AssembleError::Backtest(BacktestError::NoInstrumentSnapshot { symbol, on, first: None })
                if symbol == "ABC" && *on == from()),
            "{e:?}"
        );
    }
}

#[tokio::test]
async fn ac18_a_failed_widening_read_is_a_source_error_not_a_missing_snapshot() {
    for cause in [
        RepoError::Unavailable,
        RepoError::CorruptSnapshot(after_to()),
    ] {
        let mut w = World::one();
        w.rows("ABC", &[(after_to(), "EQ", "0.05", 1)]);
        w.history.fail_past = Some((to(), cause));
        let e = w.refused(&request(&["ABC"])).await;
        assert!(
            matches!(&e, AssembleError::Source { origin: SourceKind::InstrumentHistory, symbol, cause: got }
                if symbol == "ABC" && *got == cause),
            "{e:?}"
        );
    }
}

/// The widening read must work against the real store, whose dates compare as text: an end
/// date such as `NaiveDate::MAX` would find nothing.
#[tokio::test]
async fn ac18_widening_finds_a_later_snapshot_in_the_real_store() {
    let w = World::one();
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(&dir.path().join("h.db")).await.unwrap();
    let row = snapshot("ABC", after_to(), "EQ", "0.05", 5);
    store
        .upsert_instruments(&[row.instrument], row.fetched_on)
        .await
        .unwrap();
    let a = assemble(
        &request(&["ABC"]),
        w.config.path(),
        &w.candles,
        &store,
        &w.clock,
    )
    .await
    .unwrap();
    assert_eq!(a.instrument_basis(), InstrumentBasis::Approximate);
    assert_eq!(a.widened_from("ABC"), Some(after_to()));
    assert_eq!(lot(&a, "ABC", from()), 5);
}

#[tokio::test]
async fn ac18_an_fno_instrument_before_its_first_snapshot_is_refused_naming_the_date() {
    let days = World::one().days();
    for (code, seg) in [("FUT", "NFO-FUT"), ("CE", "NFO-OPT"), ("PE", "NFO-OPT")] {
        for first in [days[3], after_to()] {
            let mut w = World::one();
            w.rows("ABC", &[(first, code, "0.05", 50)]);
            w.history.rows.get_mut("ABC").unwrap()[0].instrument.segment = seg.into();
            let e = w.refused(&request(&["ABC"])).await;
            assert_non_equity(&e, "ABC", first, &InstrumentType::parse(code), seg);
        }
    }
}

// ---------------------------------------------------------------- AC-46: widened rows are checked

#[tokio::test]
async fn widened_history_keeps_constructor_checks() {
    let days = World::one().days();
    for real in [days[3], after_to()] {
        for (tick, lot, word) in [("0.05", 0, "lot"), ("0", 1, "tick"), ("-0.05", 1, "tick")] {
            let mut w = World::one();
            w.rows("ABC", &[(real, "EQ", tick, lot)]);
            let e = w.refused(&request(&["ABC"])).await;
            assert!(
                matches!(&e, AssembleError::Backtest(BacktestError::InconsistentSnapshots { on, reason })
                    if *on == real && reason.contains(word)),
                "must name the real snapshot date {real}: {e:?}"
            );
        }
    }
}

/// The engine asks `as_of` with the signal bar's date to size and the fill bar's date to
/// re-check (AC-37); a widened history must still answer the two differently across a revision.
#[tokio::test]
async fn ac46_a_lot_revision_after_the_widened_row_keeps_its_date() {
    let mut w = World::one();
    let days = w.days();
    w.rows(
        "ABC",
        &[(days[1], "EQ", "0.05", 1), (days[3], "EQ", "0.10", 100)],
    );
    let a = w.ok(&request(&["ABC"])).await;
    for (day, want) in [(days[0], 1), (days[2], 1), (days[3], 100), (days[4], 100)] {
        assert_eq!(lot(&a, "ABC", day), want, "{day}");
    }
}

// ---------------------------------------------------------------- AC-57: cash equity only

fn assert_non_equity(
    e: &AssembleError,
    name: &str,
    day: NaiveDate,
    kind: &InstrumentType,
    seg: &str,
) {
    assert!(
        matches!(e, AssembleError::NonEquity { symbol, on, instrument_type, segment }
            if symbol == name && *on == day && instrument_type == kind && segment == seg),
        "expected {name} {day} {kind:?} {seg:?} refused as non-equity, got {e:?}"
    );
}

#[tokio::test]
async fn later_non_equity_snapshot_refused() {
    let days = World::one().days();
    let before = date(2026, 11, 2);
    for code in ["FUT", "CE", "PE", "X"] {
        // (rows, the date that must be named)
        let cases = [
            // equity first, non-equity later in the range
            (vec![(from(), "EQ"), (days[5], code)], days[5]),
            // on the last day of the range
            (vec![(from(), "EQ"), (to(), code)], to()),
            // the row in force at `from`, dated before it
            (vec![(before, code), (days[2], "EQ")], before),
            // the widening row, after the whole range
            (vec![(after_to(), code)], after_to()),
            // the widening row inside the range, equity later
            (vec![(days[3], code), (days[6], "EQ")], days[3]),
            // widened from an equity row, non-equity later
            (vec![(days[3], "EQ"), (days[6], code)], days[6]),
        ];
        for (rows, named) in cases {
            let mut w = World::one();
            let rows: Vec<_> = rows.iter().map(|r| (r.0, r.1, "0.05", 1)).collect();
            w.rows("ABC", &rows);
            let e = w.refused(&request(&["ABC"])).await;
            assert_non_equity(&e, "ABC", named, &InstrumentType::parse(code), "NSE");
        }
    }
}

/// Type EQ is not enough: the segment must be exactly the requested exchange's code (CR-D5;
/// Kite index rows are type EQ with segment `INDICES`). The `BSE` accept case is in
/// `backtest_assemble.rs`.
#[tokio::test]
async fn ac57_an_eq_row_outside_the_cash_segments_is_refused_verbatim() {
    let days = World::one().days();
    for seg in ["INDICES", "NFO-FUT", "nse", " NSE", "", "BSE"] {
        // (row dates, index of the bad row): a later row, and the widening row after `to`.
        for (dates, bad) in [(vec![from(), days[5]], 1), (vec![after_to()], 0)] {
            let mut w = World::one();
            let rows: Vec<_> = dates.iter().map(|x| (*x, "EQ", "0.05", 1)).collect();
            w.rows("ABC", &rows);
            w.history.rows.get_mut("ABC").unwrap()[bad]
                .instrument
                .segment = seg.into();
            let e = w.refused(&request(&["ABC"])).await;
            assert_non_equity(&e, "ABC", dates[bad], &InstrumentType::Equity, seg);
        }
    }
}

#[tokio::test]
async fn ac57_a_non_equity_row_in_the_second_symbol_fails_the_whole_run() {
    let mut w = World::one();
    w.add("XYZ");
    let day = w.days()[5];
    w.rows("XYZ", &[(from(), "EQ", "0.05", 1), (day, "FUT", "0.05", 1)]);
    let e = w.refused(&request(&["ABC", "XYZ"])).await;
    assert_non_equity(&e, "XYZ", day, &InstrumentType::Future, "NSE");
}

/// The type is checked before any history is built: a row that the constructor would also
/// reject is reported as non-equity.
#[tokio::test]
async fn ac57_non_equity_is_refused_before_the_history_is_built() {
    let mut w = World::one();
    let day = w.days()[5];
    w.rows("ABC", &[(from(), "EQ", "0.05", 1), (day, "FUT", "0", 0)]);
    w.history.rows.get_mut("ABC").unwrap()[1]
        .instrument
        .instrument_token = 8;
    let e = w.refused(&request(&["ABC"])).await;
    assert_non_equity(&e, "ABC", day, &InstrumentType::Future, "NSE");
}

/// Stored text reaches the message only escaped.
#[tokio::test]
async fn ac57_the_refusal_message_carries_no_control_character() {
    let mut w = World::one();
    let kind = InstrumentType::Other("X\n\u{1b}Y".into());
    let seg = "NS\r\n\u{1b}[2J";
    let row = &mut w.history.rows.get_mut("ABC").unwrap()[0].instrument;
    row.instrument_type = kind.clone();
    row.segment = seg.into();
    let e = w.refused(&request(&["ABC"])).await;
    assert_non_equity(&e, "ABC", from(), &kind, seg);
    assert!(!e.to_string().chars().any(char::is_control), "{e:?}");
}

/// A row after `to` that widening does not need is not read, so it cannot refuse the run.
#[tokio::test]
async fn ac57_a_non_equity_row_the_run_never_reads_does_not_refuse_it() {
    let mut w = World::one();
    w.history.ignore_range = true;
    w.rows(
        "ABC",
        &[(from(), "EQ", "0.05", 1), (after_to(), "FUT", "0.05", 50)],
    );
    let a = w.ok(&request(&["ABC"])).await;
    assert_eq!(a.instrument_basis(), InstrumentBasis::AsOf);
}

// ---------------------------------------------------------------- AC-81: the asked instrument only

fn other_symbol(r: &mut InstrumentSnapshot) {
    r.instrument.tradingsymbol = "XYZ".into();
}

fn other_exchange(r: &mut InstrumentSnapshot) {
    r.instrument.exchange = Exchange::Bse;
    r.instrument.segment = "BSE".into();
}

fn assert_other_instrument(e: &AssembleError, name: &str, day: NaiveDate) {
    assert!(
        matches!(e, AssembleError::SnapshotForOtherInstrument { symbol, on }
            if symbol == name && *on == day),
        "expected a row of another instrument on {day} refused for {name}, got {e:?}"
    );
}

#[tokio::test]
async fn read_history_refuses_rows_for_another_symbol() {
    let days = World::one().days();
    let changes: [fn(&mut InstrumentSnapshot); 2] = [other_symbol, other_exchange];
    for change in changes {
        // (row dates, indexes of the foreign rows, the date that must be named)
        let cases = [
            // the only row: the constructor alone would accept it
            (vec![from()], vec![0], from()),
            // every row foreign and consistent with each other
            (vec![from(), days[5]], vec![0, 1], from()),
            // one later row
            (vec![from(), days[5]], vec![1], days[5]),
            // the widening row, inside the range
            (vec![days[3]], vec![0], days[3]),
            // the widening row, after the range
            (vec![after_to()], vec![0], after_to()),
        ];
        for (dates, foreign, named) in cases {
            let mut w = World::one();
            let rows: Vec<_> = dates.iter().map(|x| (*x, "EQ", "0.05", 1)).collect();
            w.rows("ABC", &rows);
            for i in foreign {
                change(&mut w.history.rows.get_mut("ABC").unwrap()[i]);
            }
            let e = w.refused(&request(&["ABC"])).await;
            assert_other_instrument(&e, "ABC", named);
        }
    }
}

#[tokio::test]
async fn ac81_a_foreign_row_for_the_second_symbol_fails_the_whole_run() {
    let mut w = World::one();
    w.add("XYZ");
    // The repo answers the XYZ request with ABC's rows.
    let rows = w.history.rows["ABC"].clone();
    w.history.rows.insert("XYZ".into(), rows);
    let e = w.refused(&request(&["ABC", "XYZ"])).await;
    assert_other_instrument(&e, "XYZ", from());
}

/// Every row the repo returns is checked, also one the date filter would drop (fail closed):
/// handed back by a repo ignoring the range, or by the widening read behind the earliest row.
#[tokio::test]
async fn ac81_a_foreign_row_the_run_would_drop_is_still_refused() {
    for (first, ignore_range) in [(from(), true), (date(2026, 12, 28), false)] {
        let mut w = World::one();
        w.history.ignore_range = ignore_range;
        w.rows(
            "ABC",
            &[(first, "EQ", "0.05", 1), (after_to(), "EQ", "0.05", 1)],
        );
        other_symbol(&mut w.history.rows.get_mut("ABC").unwrap()[1]);
        let e = w.refused(&request(&["ABC"])).await;
        assert_other_instrument(&e, "ABC", after_to());
    }
}

/// The message names the asked symbol, never the foreign row's text.
#[tokio::test]
async fn ac81_the_refusal_message_does_not_echo_the_foreign_row() {
    let mut w = World::one();
    w.history.rows.get_mut("ABC").unwrap()[0]
        .instrument
        .tradingsymbol = "EVIL\n\u{1b}[2J".into();
    let e = w.refused(&request(&["ABC"])).await;
    assert_other_instrument(&e, "ABC", from());
    let text = e.to_string();
    assert!(text.contains("ABC") && !text.contains("EVIL"), "{text:?}");
    assert!(!text.chars().any(char::is_control), "{text:?}");
}

/// Checked before any history is built: a foreign row with a zero lot is reported as foreign.
#[tokio::test]
async fn ac81_a_foreign_row_is_refused_before_the_history_is_built() {
    let mut w = World::one();
    w.rows("ABC", &[(from(), "EQ", "0", 0)]);
    other_symbol(&mut w.history.rows.get_mut("ABC").unwrap()[0]);
    let e = w.refused(&request(&["ABC"])).await;
    assert_other_instrument(&e, "ABC", from());
}
