//! TS-389-1: the no-mark booked sum never skips a replayed session that has no figures.

use bazaar_core::ports::LEDGER_OPENING_KIND;
use bazaar_paper::cost_pool::replay::ReplayLine;
use chrono::NaiveDate;

use super::super::*;

/// A replayed session id missing from the session figures (or an invalid id 0) is
/// `Unavailable`, so `read` fails and the breaker trips: never `NoMark`/`AwaitingMarks`.
#[test]
fn booked_sum_with_a_missing_session_is_unavailable() {
    let opening = ReplayLine {
        session: 1,
        kind: LEDGER_OPENING_KIND,
        amount: Decimal::from(250_000),
        ref_id: None,
        ts_ist_rfc3339: "2026-12-01T09:00:00+05:30",
        symbol: None,
        qty: None,
        product: None,
    };
    let today = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let active = PaperSessionId::new(1).unwrap();
    let sessions = session_figures(&[opening], today, active, |_| None).unwrap();
    let sum = |v: &[u32]| booked_sum(v.iter().copied().collect(), &sessions);
    assert_eq!(sum(&[1]), Ok(Decimal::ZERO), "all present");
    let gone = Err(SourceError::Unavailable);
    assert_eq!(sum(&[1, 2]), gone, "session 2 not in the book");
    assert_eq!(sum(&[0, 1]), gone, "invalid id");
}
