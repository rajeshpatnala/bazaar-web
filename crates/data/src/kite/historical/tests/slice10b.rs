//! LIVE slice 10b acceptance tests for the fetch itself: settle window (AC-504), closing-auction
//! candles (AC-124), special sessions (AC-506) and the calendar-year range (AC-507). Same fakes
//! as the parent module.

use super::*;
use crate::kite::default_from;

/// Close times of the 15-minute bars of one fixture session.
fn quarter_closes(date: NaiveDate) -> Vec<DateTime<Tz>> {
    session_bars(SHORT, date, 15)
        .into_iter()
        .map(|(_, close)| local(close))
        .collect()
}

fn at(date: NaiveDate, h: u32, mi: u32) -> NaiveDateTime {
    date.and_hms_opt(h, mi, 0).unwrap()
}

// ---------------------------------------------------------------- AC-504

#[tokio::test]
async fn candle_bar_inside_settle_window_not_stored() {
    let (from, today) = (day(8, 3), day(8, 18));
    let before = daily_closes(SHORT, from, day(8, 17));
    let all = daily_closes(SHORT, from, today);

    // Daily, 600 s: Kite sends today's row inside the window. Skipped and counted, no gap, and
    // never offered to the sink. The close itself and one second short are both inside.
    for now in [ist(today, 14, 0, 0), ist(today, 14, 9, 59)] {
        let rig = rig_at(SHORT, now).await;
        let report = rig.fetch(&daily(from, today)).await.unwrap();
        assert_eq!(rig.store.closes(), before, "at {now}");
        assert_eq!(report.skipped_forming, 1, "at {now}");
        assert_eq!(report.stored, before.len() as u64, "at {now}");
        assert_eq!(report.gaps, Vec::new(), "inside the window is not a gap");
        let offered = rig.store.writes.lock().unwrap().concat();
        assert!(
            offered
                .iter()
                .all(|c| c.close_time() < ist(today, 14, 0, 0))
        );

        // Still inside on a resume: nothing new, still no gap.
        let again = rig.fetch(&daily(from, today)).await.unwrap();
        assert_eq!(rig.store.closes(), before);
        assert_eq!(again.gaps, Vec::new());

        // At close + settle it is stored once, under the calendar close (not close + settle).
        rig.set_now(ist(today, 14, 10, 0));
        let later = rig.fetch(&daily(from, today)).await.unwrap();
        assert_eq!(rig.store.closes(), all);
        assert_eq!(later.skipped_forming, 0);
        assert_eq!(later.gaps, Vec::new());
    }

    // The reply WITHOUT the row: still not a gap inside the window, a gap once it has passed.
    let rig = rig_at(SHORT, ist(today, 14, 9, 59)).await;
    rig.withhold_days(today, today);
    assert_eq!(
        rig.fetch(&daily(from, today)).await.unwrap().gaps,
        Vec::new()
    );
    rig.set_now(ist(today, 14, 10, 0));
    let report = rig.fetch(&daily(from, today)).await.unwrap();
    let close = ist(today, 14, 0, 0);
    assert_eq!(report.gaps, vec![gap(close, close)]);
}

#[tokio::test]
async fn candle_bar_inside_settle_window_not_stored_intraday_ac504() {
    let date = day(8, 3);
    let req = request(Interval::Min15, date, date);
    let closes = quarter_closes(date);

    // 5 s settle. At 11:00:04 the 10:45-11:00 bar is closed but unsettled, and the bar that
    // starts at 11:00 is forming.
    let rig = rig_at(SHORT, ist(date, 11, 0, 4)).await;
    let report = rig.fetch(&req).await.unwrap();
    assert_eq!(rig.store.closes(), closes[..3]);
    assert_eq!(report.skipped_forming, 2);
    assert_eq!(report.gaps, Vec::new());

    // At 11:00:05 it is settled; only the forming bar is left out.
    let rig = rig_at(SHORT, ist(date, 11, 0, 5)).await;
    let report = rig.fetch(&req).await.unwrap();
    assert_eq!(rig.store.closes(), closes[..4]);
    assert_eq!(report.skipped_forming, 1);
    assert_eq!(report.gaps, Vec::new());

    // Reply without the unsettled row (or any later one): no gap.
    let rig = rig_at(SHORT, ist(date, 11, 0, 4)).await;
    rig.withhold(at(date, 10, 45), at(date, 13, 45));
    let report = rig.fetch(&req).await.unwrap();
    assert_eq!(rig.store.closes(), closes[..3]);
    assert_eq!(report.gaps, Vec::new());
}

#[tokio::test]
async fn candle_bar_settle_largest_value_stores_nothing_ac504() {
    for interval in [Interval::Day, Interval::Min15] {
        let mut rig = rig().await;
        rig.config.bar_settle_secs.daily = u32::MAX;
        rig.config.bar_settle_secs.intraday = u32::MAX;
        // An error or an empty result are both fine; a panic or a stored bar is not.
        let _ = rig.fetch(&request(interval, day(8, 3), day(8, 3))).await;
        assert!(rig.store.closes().is_empty(), "{interval:?}");
    }
}

// ---------------------------------------------------------------- AC-124

/// The fixture calendar with the closing auction (14:00-14:30) starting on 3 August 2026.
fn auction_from_august() -> Hours {
    let old = "[[session]]\nsegment = \"equity\"\napplies_to = \"cash_fno\"\n\
               phase = \"closing_auction\"\nstart = \"14:00\"\nend = \"14:20\"\n\
               effective_from = \"2020-01-01\"\neffective_to = \"2026-06-30\"\n\
               source = \"synthetic fixture\"\n";
    assert!(SHORT_DAY.contains(old), "test bug: fixture row moved");
    let text = SHORT_DAY.replacen(old, "", 1).replacen(
        "effective_from = \"2026-07-01\"",
        "effective_from = \"2026-08-03\"",
        1,
    );
    Hours {
        toml: Box::leak(text.into_boxed_str()),
        ..SHORT
    }
}

/// One fetch of `date` whose reply is every normal bar plus `extra` rows.
async fn fetch_with_extra(
    hours: Hours,
    kind: InstrumentKind,
    interval: Interval,
    date: NaiveDate,
    extra: &[(u32, u32)],
) -> (Rig, Result<CandleReport, CandleFetchError>) {
    let rig = rig_at(hours, ist(day(9, 15), 12, 0, 0)).await;
    let mut rows: Vec<Value> = match interval {
        Interval::Day => vec![row(at(date, 0, 0))],
        _ => session_bars(hours, date, 15)
            .into_iter()
            .map(|(start, _)| row(start))
            .collect(),
    };
    rows.extend(extra.iter().map(|(h, m)| row(at(date, *h, *m))));
    rig.fault(0, Fault::Reply(candles_reply(rows)));
    let mut req = request(interval, date, date);
    req.kind = kind;
    let result = rig.fetch(&req).await;
    (rig, result)
}

#[tokio::test]
async fn intraday_auction_window_candle_skipped_and_counted() {
    use InstrumentKind::CashFno;
    let date = day(8, 3);
    // First and last minute of the 14:00-14:30 window.
    let (rig, result) = fetch_with_extra(
        auction_from_august(),
        CashFno,
        Interval::Min15,
        date,
        &[(14, 0), (14, 29)],
    )
    .await;
    let report = result.unwrap();
    assert_eq!(report.skipped_auction, 2);
    assert_eq!(
        report.skipped_forming, 0,
        "an auction candle is not a forming one"
    );
    assert_eq!(rig.store.closes(), quarter_closes(date), "the rest is kept");
    assert_eq!(report.stored, 16);
    assert_eq!(report.gaps, Vec::new());

    // The window is the calendar's for that date: 14:25 is inside it from 1 July (ends 14:30).
    let (_, result) =
        fetch_with_extra(SHORT, CashFno, Interval::Min15, day(7, 1), &[(14, 25)]).await;
    assert_eq!(result.unwrap().skipped_auction, 1);
}

#[tokio::test]
async fn intraday_auction_skip_is_narrow_ac124() {
    use InstrumentKind::{CashFno, CashNonFno};
    let cas = auction_from_august();
    let (after, before) = (day(8, 3), day(7, 31));
    let min15 = Interval::Min15;
    let cases: [(
        &str,
        Hours,
        InstrumentKind,
        Interval,
        NaiveDate,
        &[(u32, u32)],
    ); 7] = [
        (
            "at the auction end",
            cas,
            CashFno,
            min15,
            after,
            &[(14, 30)],
        ),
        (
            "before the session opens",
            cas,
            CashFno,
            min15,
            after,
            &[(9, 45)],
        ),
        (
            "odd row next to an auction row",
            cas,
            CashFno,
            min15,
            after,
            &[(14, 0), (9, 45)],
        ),
        (
            "before the auction started",
            cas,
            CashFno,
            min15,
            before,
            &[(14, 0)],
        ),
        (
            "not an F&O stock",
            cas,
            CashNonFno,
            min15,
            after,
            &[(14, 0)],
        ),
        (
            "a daily reply",
            cas,
            CashFno,
            Interval::Day,
            after,
            &[(14, 0)],
        ),
        // Before 1 July the fixture window ends 14:20.
        (
            "after that date's window",
            SHORT,
            CashFno,
            min15,
            day(6, 29),
            &[(14, 25)],
        ),
    ];
    for (why, hours, kind, interval, date, extra) in cases {
        let (rig, result) = fetch_with_extra(hours, kind, interval, date, extra).await;
        let (_, _, cause) = chunk_error(result);
        assert!(
            matches!(cause, ChunkCause::BadResponse(_)),
            "{why}: {cause:?}"
        );
        assert!(rig.store.closes().is_empty(), "{why}: nothing stored");
    }
}

// ---------------------------------------------------------------- AC-507, AC-506

#[tokio::test]
async fn history_range_inside_calendar_years() {
    for from in [
        NaiveDate::from_ymd_opt(2025, 12, 31).unwrap(),
        NaiveDate::from_ymd_opt(2023, 9, 15).unwrap(),
    ] {
        let rig = rig().await;
        let error = rig
            .fetch(&daily(from, day(1, 9)))
            .await
            .expect_err("refused");
        assert!(
            matches!(&error, CandleFetchError::Calendar(CalendarError::OutOfRange(d)) if *d == from),
            "{error:?}"
        );
        assert!(
            error.to_string().contains(&from.to_string()[..4]),
            "{error}"
        );
        assert_eq!(
            rig.requests().await.len(),
            0,
            "never clipped to the covered years"
        );
        assert_eq!(rig.store.write_count(), 0);
    }
    let rig = rig().await;
    rig.fetch(&daily(day(1, 1), day(1, 9))).await.unwrap();
    assert_eq!(
        rig.store.closes(),
        daily_closes(SHORT, day(1, 1), day(1, 9))
    );
}

#[tokio::test]
async fn special_session_bar_accepted_when_in_calendar() {
    // Saturday 7 November: the only session is the listed 18:00-19:00 muhurat.
    let special = day(11, 7);
    let later = ist(day(11, 20), 12, 0, 0);

    let rig = rig_at(SHORT, later).await;
    let report = rig.fetch(&daily(day(11, 6), day(11, 9))).await.unwrap();
    let want = vec![
        ist(day(11, 6), 14, 0, 0),
        ist(special, 19, 0, 0),
        ist(day(11, 9), 14, 0, 0),
    ];
    assert_eq!(rig.store.closes(), want);
    assert_eq!(report.gaps, Vec::new());

    // At the regular 14:00 close the special session has not begun.
    let rig = rig_at(SHORT, ist(special, 15, 0, 0)).await;
    let report = rig.fetch(&daily(day(11, 6), special)).await.unwrap();
    assert_eq!(rig.store.closes(), want[..1]);
    assert_eq!(report.gaps, Vec::new());

    // Intraday bars come from the special hours; the one left out is a gap.
    let rig = rig_at(SHORT, later).await;
    let rows = [(18, 0), (18, 15), (18, 45)].map(|(h, m)| row(at(special, h, m)));
    rig.fault(0, Fault::Reply(candles_reply(rows.to_vec())));
    let report = rig
        .fetch(&request(Interval::Min15, special, special))
        .await
        .unwrap();
    let t = |h, m| ist(special, h, m, 0);
    assert_eq!(rig.store.closes(), vec![t(18, 15), t(18, 30), t(19, 0)]);
    assert_eq!(report.gaps, vec![gap(t(18, 45), t(18, 45))]);

    // A regular-hours candle on that day is refused.
    let rig = rig_at(SHORT, later).await;
    rig.fault(
        0,
        Fault::Reply(candles_reply(vec![row(at(special, 10, 0))])),
    );
    let (_, _, cause) = chunk_error(rig.fetch(&request(Interval::Min15, special, special)).await);
    assert!(matches!(cause, ChunkCause::BadResponse(_)), "{cause:?}");
    assert!(rig.store.closes().is_empty());
}

/// The fixture calendar text with the muhurat's two hour lines replaced by `lines`.
fn muhurat_hours_replaced(lines: &str) -> String {
    let hours = "start = \"18:00\"\nend = \"19:00\"\n";
    assert_eq!(
        SHORT_DAY.matches(hours).count(),
        1,
        "test bug: fixture row moved"
    );
    SHORT_DAY.replacen(hours, lines, 1)
}

#[tokio::test]
async fn special_session_without_hours_still_refuses_ac506() {
    let special = day(11, 7);
    let hours = Hours {
        toml: Box::leak(muhurat_hours_replaced("").into_boxed_str()),
        ..SHORT
    };
    for interval in [Interval::Day, Interval::Min15] {
        let rig = rig_at(hours, ist(day(11, 20), 12, 0, 0)).await;
        let result = rig.fetch(&request(interval, day(11, 6), day(11, 9))).await;
        assert!(
            matches!(
                &result,
                Err(CandleFetchError::Calendar(CalendarError::NoSession { date, .. }))
                    if *date == special
            ),
            "{result:?}"
        );
        assert_eq!(rig.requests().await.len(), 0);
        assert_eq!(rig.store.write_count(), 0);
    }
}

#[test]
fn special_session_entries_carry_source_and_verified_on_ac506() {
    // The calendar accepts `verified_on` on a special session.
    let dated = muhurat_hours_replaced(
        "start = \"18:00\"\nend = \"19:00\"\nverified_on = \"2026-01-01\"\n",
    );
    parse_str::<CalendarConfig>(&dated).unwrap();

    // Every shipped entry has both.
    const SHIPPED_CALENDAR: &str = include_str!("../../../../../../config/calendar.toml");
    for block in SHIPPED_CALENDAR.split("\n[[special_session]]").skip(1) {
        let block = block.split("\n[").next().unwrap();
        for key in ["\nsource = ", "\nverified_on = "] {
            assert!(block.contains(key), "{key:?} missing in:{block}");
        }
    }
}

// ---------------------------------------------------------------- AC-507, default start

#[test]
fn history_default_start_comes_from_config_ac507() {
    let today = day(9, 15);
    let date = |y| NaiveDate::from_ymd_opt(y, 9, 15).unwrap();
    let config = parse_str::<DataConfig>(SHIPPED).unwrap();
    let mut history = config.history().unwrap().clone();
    for (daily_years, min15_years) in [(3, 1), (5, 2)] {
        history.daily_years = daily_years;
        history.min15_years = min15_years;
        assert_eq!(
            default_from(Interval::Day, &history, today),
            date(2026 - daily_years as i32)
        );
        assert_eq!(
            default_from(Interval::Min15, &history, today),
            date(2026 - min15_years as i32)
        );
    }
}
