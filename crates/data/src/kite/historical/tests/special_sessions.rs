//! LIVE slice 10b1 acceptance tests: special sessions with their own hours (AC-506). Same fakes
//! as the parent module.

use super::*;

const SHIPPED_CALENDAR: &str = include_str!("../../../../../../config/calendar.toml");

fn at(date: NaiveDate, h: u32, mi: u32) -> NaiveDateTime {
    date.and_hms_opt(h, mi, 0).unwrap()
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

    // A missing daily bar on the special day is a gap at the special close.
    let rig = rig_at(SHORT, later).await;
    rig.withhold_days(special, special);
    let report = rig.fetch(&daily(day(11, 6), day(11, 9))).await.unwrap();
    assert_eq!(report.gaps, vec![gap(want[1], want[1])]);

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
    // The calendar accepts `verified_on` on a special session, and refuses one without it.
    parse_str::<CalendarConfig>(SHORT_DAY).unwrap();
    let dated = "live_data = true\nsource = \"synthetic fixture\"\nverified_on = \"2026-01-01\"\n";
    assert_eq!(
        SHORT_DAY.matches(dated).count(),
        1,
        "test bug: fixture row moved"
    );
    let undated = dated.replace("verified_on = \"2026-01-01\"\n", "");
    let error = parse_str::<CalendarConfig>(&SHORT_DAY.replacen(dated, &undated, 1))
        .expect_err("refused")
        .to_string();
    assert!(error.contains("special_session[0].verified_on"), "{error}");
    assert!(error.contains("2026-11-07"), "{error}");

    // Every shipped entry has both.
    for block in SHIPPED_CALENDAR.split("\n[[special_session]]").skip(1) {
        let block = block.split("\n[").next().unwrap();
        for key in ["\nsource = ", "\nverified_on = "] {
            assert!(block.contains(key), "{key:?} missing in:{block}");
        }
    }
}

/// An entry whose open is not before its close refuses the whole calendar, naming its date. Both
/// fixture entries are tried, so the date comes from the bad row.
#[test]
fn special_session_open_not_before_close_refuses_load_ac506() {
    let rows = [
        (0, "2026-11-07", "start = \"18:00\"\nend = \"19:00\"\n"),
        (1, "2026-05-02", "start = \"11:00\"\nend = \"12:00\"\n"),
    ];
    for (index, date, good) in rows {
        assert_eq!(
            SHORT_DAY.matches(good).count(),
            1,
            "test bug: fixture row moved"
        );
        for (start, end) in [("19:00", "18:00"), ("18:00", "18:00")] {
            let bad = format!("start = \"{start}\"\nend = \"{end}\"\n");
            let error = parse_str::<CalendarConfig>(&SHORT_DAY.replacen(good, &bad, 1))
                .expect_err("refused")
                .to_string();
            let key = format!("special_session[{index}].start");
            assert!(error.contains(&key), "{start}-{end}: {error}");
            assert!(error.contains(date), "{start}-{end}: {error}");
        }
    }
}
