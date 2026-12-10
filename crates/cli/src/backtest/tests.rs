//! The one check the acceptance suite (`tests/backtest_assemble.rs`) does not reach.

use chrono::NaiveDate;

use super::*;

#[test]
fn an_exchange_without_cash_equity_is_refused_naming_exchange() {
    let day = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap();
    let mut r = AssembleRequest {
        exchange: Exchange::Nfo,
        universe: vec!["AAA".to_owned()],
        interval: Interval::Day,
        from: day,
        to: day,
    };
    let e = check_request(&r);
    assert!(
        matches!(e, Err(AssembleError::InvalidRequest { field: "exchange" })),
        "{e:?}"
    );
    r.exchange = Exchange::Bse;
    assert!(check_request(&r).is_ok());
}
