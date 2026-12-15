//! LIVE slice 10b2b (AC-123, AC-517): the closing-price method of a daily bar is derived at read
//! from the closing-auction row of `config/calendar.toml`, and the shipped placeholder row for
//! `cash_fno` leaves the normal session as it was.
//!
//! Names assumed: `bazaar_core::calendar::{closing_method, ClosingMethod}` with
//! `closing_method(date: NaiveDate, kind: InstrumentKind, calendar: &MarketCalendar) ->
//! ClosingMethod` (no Result, no segment: it reads the Equity segment rows), and
//! `ClosingMethod::{PreAuction, Auction}`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use bazaar_core::calendar::{ClosingMethod, MarketCalendar, Session, closing_method};
use bazaar_core::config::{AppliesTo, CalendarConfig, Phase, load};
use bazaar_core::segment::{InstrumentKind, Segment};
use chrono::{DateTime, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Asia::Kolkata;

fn shipped() -> CalendarConfig {
    load(Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../config"
    )))
    .unwrap()
}

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn ist(date: NaiveDate, h: u32, mi: u32) -> DateTime<Utc> {
    Kolkata
        .from_local_datetime(&date.and_hms_opt(h, mi, 0).unwrap())
        .unwrap()
        .with_timezone(&Utc)
}

const ALL_KINDS: [InstrumentKind; 4] = [
    InstrumentKind::CashNonFno,
    InstrumentKind::CashFno,
    InstrumentKind::Derivative,
    InstrumentKind::DerivativeExpiringIndex,
];

fn auction_rows(c: &CalendarConfig) -> Vec<&bazaar_core::config::SessionRow> {
    c.session
        .iter()
        .filter(|s| s.phase == Phase::ClosingAuction)
        .collect()
}

#[test]
fn daily_series_spanning_cas_switch_is_labelled() {
    let cal = MarketCalendar::from_config(&shipped());
    let m = |date| closing_method(date, InstrumentKind::CashFno, &cal);
    // The day before the start, the start day itself, the day after, and far on each side.
    assert_eq!(m(d(2026, 7, 31)), ClosingMethod::PreAuction);
    assert_eq!(
        m(d(2026, 8, 2)),
        ClosingMethod::PreAuction,
        "the day before"
    );
    assert_eq!(m(d(2026, 8, 3)), ClosingMethod::Auction, "the start day");
    assert_eq!(m(d(2026, 8, 4)), ClosingMethod::Auction);
    assert_eq!(m(d(2026, 1, 5)), ClosingMethod::PreAuction);
    assert_eq!(m(d(2026, 12, 1)), ClosingMethod::Auction);
}

#[test]
fn closing_method_non_fno_kinds_are_never_auction_on_any_date() {
    let cal = MarketCalendar::from_config(&shipped());
    for kind in [
        InstrumentKind::CashNonFno,
        InstrumentKind::Derivative,
        InstrumentKind::DerivativeExpiringIndex,
    ] {
        for date in [
            d(2026, 1, 5),
            d(2026, 8, 2),
            d(2026, 8, 3),
            d(2026, 8, 4),
            d(2026, 12, 1),
        ] {
            assert_eq!(
                closing_method(date, kind, &cal),
                ClosingMethod::PreAuction,
                "{kind:?} {date}"
            );
        }
    }
}

#[test]
fn closing_method_is_derived_at_read_so_a_calendar_correction_fixes_old_bars() {
    let mut cfg = shipped();
    let before = MarketCalendar::from_config(&cfg);
    assert_eq!(
        closing_method(d(2026, 8, 20), InstrumentKind::CashFno, &before),
        ClosingMethod::Auction
    );
    // The owner corrects the start to 1 Sep: the same date now reads PreAuction, no rewrite.
    let moved = d(2026, 9, 1);
    let mut changed = 0;
    for s in &mut cfg.session {
        if s.phase == Phase::ClosingAuction
            && s.applies_to == AppliesTo::Kind(InstrumentKind::CashFno)
        {
            s.effective_from = moved;
            changed += 1;
        }
    }
    assert_eq!(changed, 1, "one cash_fno closing-auction row");
    let after = MarketCalendar::from_config(&cfg);
    let m = |date| closing_method(date, InstrumentKind::CashFno, &after);
    assert_eq!(m(d(2026, 8, 20)), ClosingMethod::PreAuction);
    assert_eq!(m(d(2026, 8, 31)), ClosingMethod::PreAuction);
    assert_eq!(m(moved), ClosingMethod::Auction);
}

#[test]
fn closing_method_with_no_auction_row_is_pre_auction_for_every_kind() {
    let mut cfg = shipped();
    cfg.session.retain(|s| s.phase != Phase::ClosingAuction);
    let cal = MarketCalendar::from_config(&cfg);
    for kind in ALL_KINDS {
        assert_eq!(
            closing_method(d(2026, 12, 1), kind, &cal),
            ClosingMethod::PreAuction
        );
    }
}

#[test]
fn shipped_calendar_auction_row_leaves_normal_session_unchanged() {
    let cfg = shipped();
    let rows = auction_rows(&cfg);
    assert_eq!(
        rows.len(),
        1,
        "exactly one shipped closing-auction row: {rows:?}"
    );
    let row = rows[0];
    assert_eq!(row.segment, Segment::Equity);
    assert_eq!(row.applies_to, AppliesTo::Kind(InstrumentKind::CashFno));
    assert_eq!(row.effective_from, d(2026, 8, 3));
    assert_eq!(row.effective_to, None);
    assert_eq!(row.start, NaiveTime::from_hms_opt(15, 30, 0).unwrap());
    assert_eq!(row.end, NaiveTime::from_hms_opt(16, 0, 0).unwrap());
    assert!(row.source.contains("UNVERIFIED"), "{}", row.source);
    assert!(
        row.source.contains("O16"),
        "names the owner input: {}",
        row.source
    );

    // The normal window of every kind is untouched: 09:15 to 15:30.
    for r in cfg.session.iter().filter(|s| s.phase == Phase::Normal) {
        assert_eq!(r.start, NaiveTime::from_hms_opt(9, 15, 0).unwrap());
        assert_eq!(r.end, NaiveTime::from_hms_opt(15, 30, 0).unwrap());
    }

    // Session::Normal (what paper fills and the square-off check read) is the same with and
    // without the row, on both sides of its start date, for every kind.
    let with = MarketCalendar::from_config(&cfg);
    let mut bare = cfg.clone();
    bare.session.retain(|s| s.phase != Phase::ClosingAuction);
    let without = MarketCalendar::from_config(&bare);
    for date in [d(2026, 7, 31), d(2026, 8, 3), d(2026, 8, 4), d(2026, 12, 1)] {
        for kind in ALL_KINDS {
            for (h, mi) in [
                (9, 14),
                (9, 15),
                (12, 0),
                (15, 29),
                (15, 30),
                (15, 59),
                (16, 0),
            ] {
                let at = |c: &MarketCalendar| {
                    c.session_at(ist(date, h, mi), Segment::Equity, kind)
                        .unwrap()
                };
                let (a, b) = (at(&with), at(&without));
                assert_eq!(
                    a == Session::Normal,
                    b == Session::Normal,
                    "{kind:?} {date} {h}:{mi}"
                );
            }
        }
    }
    // Normal ends at 15:30 sharp even on and after the start date.
    let fno = |h, mi| {
        with.session_at(
            ist(d(2026, 8, 4), h, mi),
            Segment::Equity,
            InstrumentKind::CashFno,
        )
        .unwrap()
    };
    assert_eq!(fno(15, 29), Session::Normal);
    assert_ne!(fno(15, 30), Session::Normal);
    assert_ne!(fno(16, 0), Session::Normal);
}

#[test]
fn f3_record_lists_o16_under_known_limits() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/features/F3-kite-data.md"
    ))
    .unwrap();
    let start = text
        .find("\n## Known limits")
        .expect("a Known limits section");
    let rest = &text[start + 1..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |i| i + 3);
    let section = &rest[..end];
    assert!(
        section.contains("O16"),
        "O16 is not under Known limits:\n{section}"
    );
}
