//! The unverified closing-auction row only labels a daily bar; it never moves `close_time`, which
//! stamps the stored daily bar (so correcting the row later cannot write a second row for a day).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::config::{CalendarConfig, Phase, load};
use bazaar_core::segment::{InstrumentKind, Segment};
use chrono::{NaiveDate, TimeZone, Utc};
use chrono_tz::Asia::Kolkata;

fn shipped() -> CalendarConfig {
    load(Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../config"
    )))
    .unwrap()
}

#[test]
fn closing_auction_row_does_not_move_cash_fno_close_time() {
    let cal = MarketCalendar::from_config(&shipped());
    let day = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
    let want = Kolkata
        .from_local_datetime(&day.and_hms_opt(15, 30, 0).unwrap())
        .unwrap()
        .with_timezone(&Utc);
    for kind in [InstrumentKind::CashFno, InstrumentKind::CashNonFno] {
        assert_eq!(cal.close_time(day, Segment::Equity, kind).unwrap(), want);
    }
}

#[test]
fn auction_row_correction_never_writes_a_second_daily_row_for_one_day() {
    let with_row = shipped();
    let mut without = shipped();
    without.session.retain(|s| s.phase != Phase::ClosingAuction);
    assert!(
        without.session.len() < with_row.session.len(),
        "row removed"
    );
    let (a, b) = (
        MarketCalendar::from_config(&with_row),
        MarketCalendar::from_config(&without),
    );
    for (m, dd) in [(7, 31), (8, 3), (8, 4), (12, 15)] {
        let day = NaiveDate::from_ymd_opt(2026, m, dd).unwrap();
        let k = InstrumentKind::CashFno;
        assert_eq!(
            a.close_time(day, Segment::Equity, k).unwrap(),
            b.close_time(day, Segment::Equity, k).unwrap(),
            "{day}: the daily stamp is the same with or without the row"
        );
    }
}
