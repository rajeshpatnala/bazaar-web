//! F9E-evidence slice 15a1: what the run assembler reads and refuses
//! (AC-14, AC-19, AC-43, AC-44, AC-80). Widening and the non-equity check are slice 15a2.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod backtest_support;

use backtest_support::*;
use bazaar_backtest::BacktestError;
use bazaar_cli::backtest::{AssembleError, SourceKind};
use bazaar_core::calendar::CalendarError;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::instrument::Exchange;
use bazaar_core::ports::RepoError;
use chrono::TimeZone;

fn assert_gap(e: &AssembleError, symbol: &str, day: chrono::NaiveDate) {
    assert!(
        matches!(e, AssembleError::MissingTradingDay { symbol: s, date }
            if s == symbol && *date == day),
        "expected a gap on {day} for {symbol}, got {e:?}"
    );
}

fn assert_field(e: &AssembleError, name: &str) {
    assert!(
        matches!(e, AssembleError::InvalidRequest { field } if *field == name),
        "expected a refusal naming {name}, got {e:?}"
    );
}

fn untouched(w: &World) {
    assert!(
        w.candles.calls.lock().unwrap().is_empty(),
        "candles were read"
    );
    assert!(
        w.history.calls.lock().unwrap().is_empty(),
        "history was read"
    );
}

// ---------------------------------------------------------------- AC-14: gaps

#[tokio::test]
async fn ac14_holidays_and_weekends_are_not_gaps() {
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    let got: Vec<_> = a.bars("ABC").unwrap().iter().map(bar_date).collect();
    assert_eq!(got, w.days());
    assert!(!got.contains(&date(2026, 11, 24)), "fixture: a holiday");
}

#[tokio::test]
async fn ac14_missing_day_fails_naming_the_first_missing_date() {
    let days = World::one().days();
    // Middle (two holes: the first is named), leading day, trailing day.
    for (holes, first) in [
        (vec![days[5], days[9]], days[5]),
        (vec![days[0]], days[0]),
        (vec![days[days.len() - 1]], days[days.len() - 1]),
    ] {
        let mut w = World::one();
        for h in holes {
            w.remove_bar("ABC", h);
        }
        assert_gap(&w.refused(&request(&["ABC"])).await, "ABC", first);
    }
}

#[tokio::test]
async fn ac14_gap_in_the_second_symbol_fails_the_whole_run() {
    let mut w = World::one();
    w.add("XYZ");
    let day = w.days()[7];
    w.remove_bar("XYZ", day);
    assert_gap(&w.refused(&request(&["ABC", "XYZ"])).await, "XYZ", day);
}

#[tokio::test]
async fn ac14_date_the_calendar_does_not_cover_is_refused_not_skipped() {
    // calendar.toml covers 2026 only.
    for (stored, asked, first_uncovered) in [
        (
            (date(2026, 1, 1), date(2026, 1, 9)),
            (date(2025, 12, 29), date(2026, 1, 9)),
            date(2025, 12, 29),
        ),
        (
            (date(2026, 12, 28), date(2026, 12, 31)),
            (date(2026, 12, 28), date(2027, 1, 8)),
            date(2027, 1, 1),
        ),
    ] {
        let mut w = World::with_config(temp_config());
        w.add_over("ABC", stored.0, stored.1);
        let e = w.refused(&request_over(&["ABC"], asked.0, asked.1)).await;
        assert!(
            matches!(e, AssembleError::Calendar(CalendarError::OutOfRange(d)) if d == first_uncovered),
            "{e:?}"
        );
    }
}

// ---------------------------------------------------------------- AC-80: bars on closed days

/// An adjusted daily bar on a day the market was closed (the calendar has no close time for it).
fn store_closed_day_bar(w: &mut World, symbol: &str, day: chrono::NaiveDate) {
    let close = chrono_tz::Asia::Kolkata
        .from_local_datetime(&day.and_hms_opt(15, 30, 0).unwrap())
        .unwrap();
    let bar = Candle::new(close, Interval::Day, FLAT.map(d), 1000, true).unwrap();
    let bars = w.candles.bars.get_mut(symbol).unwrap();
    bars.push(bar);
    bars.sort_by_key(Candle::close_time);
}

fn assert_closed_day(e: &AssembleError, symbol: &str, day: chrono::NaiveDate) {
    assert!(
        matches!(e, AssembleError::NonTradingDayBar { symbol: s, date }
            if s == symbol && *date == day),
        "expected the bar on closed day {day} refused for {symbol}, got {e:?}"
    );
}

#[tokio::test]
async fn ac14_a_bar_on_a_weekend_or_holiday_is_refused_naming_the_date() {
    // A Saturday, and a calendar.toml holiday that falls on a Tuesday.
    for day in [date(2026, 11, 28), date(2026, 11, 24)] {
        let mut w = World::one();
        store_closed_day_bar(&mut w, "ABC", day);
        assert_closed_day(&w.refused(&request(&["ABC"])).await, "ABC", day);
    }

    // Sunday 2026-11-08: Muhurat, with no `[[special_session]]` row, so closed.
    let (a, b) = (date(2026, 11, 2), date(2026, 11, 18));
    let muhurat = date(2026, 11, 8);
    let mut w = World::with_config(temp_config());
    w.add_over("ABC", a, b);
    store_closed_day_bar(&mut w, "ABC", muhurat);
    let e = w.refused(&request_over(&["ABC"], a, b)).await;
    assert_closed_day(&e, "ABC", muhurat);

    // Two such bars, in the second symbol only: the whole run fails, naming the first.
    let mut w = World::one();
    w.add("XYZ");
    store_closed_day_bar(&mut w, "XYZ", date(2026, 12, 5));
    store_closed_day_bar(&mut w, "XYZ", date(2026, 11, 29));
    let e = w.refused(&request(&["ABC", "XYZ"])).await;
    assert_closed_day(&e, "XYZ", date(2026, 11, 29));
}

// ---------------------------------------------------------------- calendar config

#[tokio::test]
async fn assemble_refuses_missing_or_invalid_calendar_config() {
    let assert_config = |e: AssembleError| {
        assert!(
            matches!(&e, AssembleError::Config(m) if m.contains("calendar.toml")),
            "expected a config refusal naming calendar.toml, got {e:?}"
        );
    };

    // Missing.
    let w = World::one();
    std::fs::remove_file(w.config.path().join("calendar.toml")).unwrap();
    assert_config(w.refused(&request(&["ABC"])).await);
    untouched(&w);

    // Valid TOML that the loader's checks reject.
    let w = World::one();
    edit(
        w.config.path(),
        "calendar.toml",
        "schema_version = 1",
        "schema_version = 999",
    );
    assert_config(w.refused(&request(&["ABC"])).await);
    untouched(&w);
}

// ---------------------------------------------------------------- reads stay inside the range

#[tokio::test]
async fn ac14_bars_after_to_or_before_from_never_leave_the_assembly() {
    let clean = World::one();
    let mut dirty = World::one();
    // A source that ignores the asked range and hands back earlier and later rows.
    dirty.candles.ignore_range = true;
    let before = candle(&dirty.cal, date(2026, 11, 20), FLAT, true);
    let bars = dirty.candles.bars.get_mut("ABC").unwrap();
    bars.insert(0, before);
    for day in trading_days(&dirty.cal, date(2026, 12, 21), date(2026, 12, 31)) {
        let spike = candle(&dirty.cal, day, ["100", "200", "10", "150"], true);
        dirty.candles.bars.get_mut("ABC").unwrap().push(spike);
    }
    let req = request(&["ABC"]);
    let (a, b) = (clean.ok(&req).await, dirty.ok(&req).await);
    assert_eq!(a.bars("ABC").unwrap(), b.bars("ABC").unwrap());
}

#[tokio::test]
async fn ac14_a_one_day_range_is_assembled() {
    let w = World::one();
    let a = w.ok(&request_over(&["ABC"], from(), from())).await;
    let got: Vec<_> = a.bars("ABC").unwrap().iter().map(bar_date).collect();
    assert_eq!(got, vec![from()]);
}

#[tokio::test]
async fn ac14_candles_are_read_daily_and_adjusted_for_every_symbol() {
    let mut w = World::one();
    w.add("XYZ");
    w.ok(&request(&["ABC", "XYZ"])).await;
    let calls = w.candles.calls.lock().unwrap();
    for symbol in ["ABC", "XYZ"] {
        assert!(
            calls.iter().any(|c| c.symbol == symbol),
            "{symbol} not read"
        );
    }
    assert!(
        calls
            .iter()
            .all(|c| c.adjusted && c.interval == Interval::Day)
    );
    // The asked range is the IST days `from..=to`, both inclusive.
    for c in calls.iter() {
        let ist = |t: chrono::DateTime<chrono_tz::Tz>| t.with_timezone(&chrono_tz::Asia::Kolkata);
        assert_eq!(ist(c.from).date_naive(), from(), "{c:?}");
        assert_eq!(ist(c.to).date_naive(), to(), "{c:?}");
        assert!(c.to.time() >= chrono::NaiveTime::from_hms_opt(15, 30, 0).unwrap());
    }
}

#[tokio::test]
async fn ac14_unadjusted_candle_is_refused_never_a_silent_zero_trade_run() {
    let mut w = World::one();
    let day = w.days()[4];
    let raw = candle(&w.cal, day, FLAT, false);
    w.candles.bars.get_mut("ABC").unwrap()[4] = raw;
    let e = w.refused(&request(&["ABC"])).await;
    assert!(
        matches!(&e, AssembleError::UnadjustedCandle { symbol, date }
            if symbol == "ABC" && *date == day),
        "{e:?}"
    );
}

// ---------------------------------------------------------------- snapshots: in or before the range

#[tokio::test]
async fn ac43_snapshots_are_never_asked_for_past_the_range_end() {
    let mut w = World::one();
    w.add("XYZ");
    w.ok(&request(&["ABC", "XYZ"])).await;
    let calls = w.history.calls.lock().unwrap();
    for symbol in ["ABC", "XYZ"] {
        assert!(calls.iter().any(|c| c.0 == symbol), "{symbol} not read");
    }
    assert!(calls.iter().all(|c| c.2 <= to()), "{calls:?}");
}

#[tokio::test]
async fn ac43_the_snapshot_before_from_and_changes_in_range_are_kept_later_ones_dropped() {
    let mut w = World::one();
    let days = w.days();
    // A repo that ignores the asked range.
    w.history.ignore_range = true;
    w.rows(
        "ABC",
        &[
            (date(2026, 11, 2), "EQ", "0.05", 3),
            (days[5], "EQ", "0.05", 5),
            (date(2026, 12, 21), "EQ", "0.10", 50),
        ],
    );
    let a = w.ok(&request(&["ABC"])).await;
    let h = a.history("ABC").unwrap();
    assert_eq!(h.as_of(days[0]).unwrap().lot_size, 3);
    assert_eq!(h.as_of(days[5]).unwrap().lot_size, 5);
    assert_eq!(h.as_of(date(2026, 12, 31)).unwrap().lot_size, 5);
}

#[tokio::test]
async fn ac43_no_snapshot_in_or_before_the_range_is_refused_not_widened() {
    // None at all; only one dated after `to`, from an honest repo and from one ignoring the range.
    let later = date(2027, 1, 4);
    for (rows, ignore_range) in [
        (vec![], false),
        (vec![(later, "EQ", "0.05", 3)], false),
        (vec![(later, "EQ", "0.05", 3)], true),
    ] {
        let mut w = World::one();
        w.rows("ABC", &rows);
        w.history.ignore_range = ignore_range;
        let e = w.refused(&request(&["ABC"])).await;
        assert!(
            matches!(&e, AssembleError::Backtest(BacktestError::NoInstrumentSnapshot { symbol, on, first: None })
                if symbol == "ABC" && *on == from()),
            "{rows:?} {ignore_range}: {e:?}"
        );
    }
}

/// Slice 15a1 does not widen: a bar before the first snapshot refuses the run.
/// Slice 15a2 (AC-18) replaces this test.
#[tokio::test]
async fn ac43_a_bar_before_the_first_snapshot_refuses_the_run() {
    let mut w = World::one();
    let days = w.days();
    w.rows("ABC", &[(days[3], "EQ", "0.05", 5)]);
    let e = w.refused(&request(&["ABC"])).await;
    assert!(
        matches!(&e, AssembleError::Backtest(BacktestError::NoInstrumentSnapshot { symbol, on, .. })
            if symbol == "ABC" && *on == days[0]),
        "{e:?}"
    );
}

#[tokio::test]
async fn ac43_snapshot_rows_go_through_the_history_constructor_checks() {
    for (tick, lot, word) in [("0.05", 0, "lot"), ("0", 1, "tick")] {
        let mut w = World::one();
        let bad = w.days()[3];
        w.rows("ABC", &[(from(), "EQ", "0.05", 1), (bad, "EQ", tick, lot)]);
        let e = w.refused(&request(&["ABC"])).await;
        assert!(
            matches!(&e, AssembleError::Backtest(BacktestError::InconsistentSnapshots { on, reason })
                if *on == bad && reason.contains(word)),
            "{e:?}"
        );
    }
}

// ---------------------------------------------------------------- AC-19: interval

#[tokio::test]
async fn ac19_non_daily_interval_is_refused_before_any_read() {
    use Interval::{Min1, Min3, Min5, Min10, Min15, Min30, Min60};
    for i in [Min1, Min3, Min5, Min10, Min15, Min30, Min60] {
        let w = World::one();
        let mut req = request(&["ABC"]);
        req.interval = i;
        let e = w.refused(&req).await;
        assert!(
            matches!(e, AssembleError::UnsupportedInterval(got) if got == i),
            "{i:?}: {e:?}"
        );
        untouched(&w);
    }
}

// ---------------------------------------------------------------- AC-43: source errors

#[tokio::test]
async fn assemble_fails_whole_on_source_error() {
    let two = || {
        let mut w = World::one();
        w.add("XYZ");
        w
    };
    let mut w = two();
    w.candles.fail = Some(("XYZ".into(), RepoError::Unavailable));
    let e = w.refused(&request(&["ABC", "XYZ"])).await;
    assert!(
        matches!(&e, AssembleError::Source { origin: SourceKind::Candles, symbol, cause: RepoError::Unavailable }
            if symbol == "XYZ"),
        "{e:?}"
    );

    // The first symbol, and a different cause: the cause is passed on, not replaced.
    let mut w = two();
    w.candles.fail = Some(("ABC".into(), RepoError::Corrupt));
    let e = w.refused(&request(&["ABC", "XYZ"])).await;
    assert!(
        matches!(&e, AssembleError::Source { origin: SourceKind::Candles, symbol, cause: RepoError::Corrupt }
            if symbol == "ABC"),
        "{e:?}"
    );

    let mut w = two();
    w.history.fail = Some(("ABC".into(), RepoError::Unavailable));
    let e = w.refused(&request(&["ABC", "XYZ"])).await;
    assert!(
        matches!(&e, AssembleError::Source { origin: SourceKind::InstrumentHistory, symbol, cause: RepoError::Unavailable }
            if symbol == "ABC"),
        "{e:?}"
    );

    let bad = date(2026, 11, 23);
    let mut w = two();
    w.history.fail = Some(("XYZ".into(), RepoError::CorruptSnapshot(bad)));
    let e = w.refused(&request(&["ABC", "XYZ"])).await;
    assert!(
        matches!(&e, AssembleError::Source { origin: SourceKind::InstrumentHistory, symbol, cause: RepoError::CorruptSnapshot(d) }
            if symbol == "XYZ" && *d == bad),
        "{e:?}"
    );
}

#[tokio::test]
async fn ac43_a_broken_store_bar_is_refused() {
    // Two bars on one day.
    let mut w = World::one();
    let bars = w.candles.bars.get_mut("ABC").unwrap();
    bars.insert(5, bars[4].clone());
    let e = w.refused(&request(&["ABC"])).await;
    assert!(
        matches!(&e, AssembleError::Source { origin: SourceKind::Candles, symbol, cause: RepoError::Corrupt }
            if symbol == "ABC"),
        "{e:?}"
    );

    // Bars out of order.
    let mut w = World::one();
    w.candles.bars.get_mut("ABC").unwrap().swap(4, 5);
    let e = w.refused(&request(&["ABC"])).await;
    assert!(
        matches!(&e, AssembleError::Source { origin: SourceKind::Candles, symbol, cause: RepoError::Corrupt }
            if symbol == "ABC"),
        "{e:?}"
    );

    // An intraday bar handed back for a daily read.
    let mut w = World::one();
    w.candles.ignore_range = true;
    let bar = &mut w.candles.bars.get_mut("ABC").unwrap()[4];
    let prices = [bar.open(), bar.high(), bar.low(), bar.close()];
    *bar = Candle::new(bar.close_time(), Interval::Min60, prices, 1, true).unwrap();
    let e = w.refused(&request(&["ABC"])).await;
    assert!(
        matches!(e, AssembleError::UnsupportedInterval(Interval::Min60)),
        "{e:?}"
    );
}

// ---------------------------------------------------------------- AC-44: range and universe

#[tokio::test]
async fn an_exchange_without_cash_equity_is_refused_naming_exchange() {
    let w = World::one();
    let mut req = request(&["ABC"]);
    req.exchange = Exchange::Nfo;
    assert_field(&w.refused(&req).await, "exchange");
    untouched(&w);
    // The other cash-equity exchange is not refused.
    req.exchange = Exchange::Bse;
    w.ok(&req).await;
}

#[tokio::test]
async fn assemble_refuses_empty_or_inverted_range() {
    let w = World::one();
    assert_field(
        &w.refused(&request_over(&["ABC"], to(), from())).await,
        "from",
    );
    assert_field(&w.refused(&request(&[])).await, "universe");
    untouched(&w);
    // A weekend: no trading day, so nothing stored.
    let weekend = request_over(&["ABC"], date(2026, 11, 28), date(2026, 11, 29));
    assert_field(&w.refused(&weekend).await, "candles");
    // Nothing stored in the asked range.
    let none = request_over(&["ABC"], date(2026, 10, 5), date(2026, 10, 9));
    assert_field(&w.refused(&none).await, "candles");

    let mut w = World::one();
    w.rows("XYZ", &[(from(), "EQ", "0.05", 1)]);
    assert_field(&w.refused(&request(&["ABC", "XYZ"])).await, "candles");
}

#[tokio::test]
async fn ac44_bad_universe_is_refused_before_any_source_call() {
    for bad in [
        vec![" "],
        vec![""],
        vec!["AB\nC"],
        vec!["AB\u{1}"],
        vec!["AB\rC"],
        vec!["AB\0C"],
        vec!["AB\u{1b}C"],
        // A comma would read as two symbols in the joined universe label.
        vec!["AB,C"],
        vec!["ABC", "ABC"],
        // A bad second symbol: the good first one is not read either.
        vec!["ABC", "XY\nZ"],
        vec!["ABC", "XY\u{1b}Z"],
    ] {
        let w = World::one();
        let e = w.refused(&request(&bad)).await;
        assert!(!e.to_string().chars().any(char::is_control), "{e}");
        assert_field(&e, "universe");
        untouched(&w);
    }
}
