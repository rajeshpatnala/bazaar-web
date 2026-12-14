//! Developer's additions for LIVE slice 10b: auction rows across intervals and chunks (AC-124),
//! a repeated auction stamp, and range edges (AC-507). Same fakes as the parent module.

use super::slice10b::auction_from_august;
use super::*;
use crate::kite::default_from;

fn stamp(date: NaiveDate, h: u32, mi: u32) -> Value {
    row(date.and_hms_opt(h, mi, 0).unwrap())
}

fn fno(interval: Interval, from: NaiveDate, to: NaiveDate) -> CandleRequest {
    let mut req = request(interval, from, to);
    req.kind = InstrumentKind::CashFno;
    req
}

#[tokio::test]
async fn intraday_auction_skip_counted_across_chunks_ac124() {
    // Min60 skips an auction row as Min15 does.
    let rig = rig_at(auction_from_august(), ist(day(9, 15), 12, 0, 0)).await;
    rig.kite
        .script
        .lock()
        .unwrap()
        .extra_rows
        .push((0, stamp(day(8, 3), 14, 0)));
    let report = rig
        .fetch(&fno(Interval::Min60, day(8, 3), day(8, 3)))
        .await
        .unwrap();
    assert_eq!(report.skipped_auction, 1);
    assert_eq!(report.gaps, Vec::new());

    // Two chunks (3-day span), one auction row in each: summed, not the last chunk's.
    let rig = rig_at(auction_from_august(), ist(day(9, 15), 12, 0, 0)).await;
    {
        let mut script = rig.kite.script.lock().unwrap();
        script.extra_rows.push((0, stamp(day(8, 3), 14, 0)));
        script.extra_rows.push((1, stamp(day(8, 6), 14, 10)));
    }
    let report = rig
        .fetch(&fno(Interval::Min15, day(8, 3), day(8, 6)))
        .await
        .unwrap();
    assert_eq!(rig.requests().await.len(), 2);
    assert_eq!(report.skipped_auction, 2);
    assert_eq!(report.gaps, Vec::new());
}

#[tokio::test]
async fn intraday_auction_same_stamp_twice_is_refused_not_counted_twice() {
    let rig = rig_at(auction_from_august(), ist(day(9, 15), 12, 0, 0)).await;
    {
        let mut script = rig.kite.script.lock().unwrap();
        script.extra_rows.push((0, stamp(day(8, 3), 14, 0)));
        script.extra_rows.push((0, stamp(day(8, 3), 14, 0)));
    }
    let result = rig
        .fetch(&fno(Interval::Min15, day(8, 3), day(8, 3)))
        .await;
    let (_, _, cause) = chunk_error(result);
    assert!(matches!(cause, ChunkCause::BadResponse(_)), "{cause:?}");
    assert!(rig.store.closes().is_empty(), "nothing stored");
}

#[tokio::test]
async fn history_range_edges_ac507() {
    // `to` in a year the calendar lacks, `from` inside: refused naming it, no request.
    let rig = rig().await;
    let to = NaiveDate::from_ymd_opt(2027, 1, 4).unwrap();
    let error = rig
        .fetch(&daily(day(1, 5), to))
        .await
        .expect_err("refused");
    assert!(
        matches!(&error, CandleFetchError::Calendar(CalendarError::OutOfRange(d)) if *d == to),
        "{error:?}"
    );
    assert!(error.to_string().contains("2027-01-04"), "{error}");
    assert_eq!(rig.requests().await.len(), 0);
    assert_eq!(rig.store.write_count(), 0);

    // 29 February: no panic, the day before in a year without one.
    let config = parse_str::<DataConfig>(SHIPPED).unwrap();
    let mut history = config.history().unwrap().clone();
    history.daily_years = 1;
    let leap = NaiveDate::from_ymd_opt(2028, 2, 29).unwrap();
    assert_eq!(
        default_from(Interval::Day, &history, leap),
        NaiveDate::from_ymd_opt(2027, 2, 28).unwrap()
    );
}
