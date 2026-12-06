//! F9E slice 13a, AC-1, AC-2, AC-4. Names assumed: `InstrumentHistory::new(Vec<InstrumentSnapshot>)`,
//! `as_of(NaiveDate) -> Result<&Instrument, BacktestError>`, `BacktestError::NoInstrumentSnapshot
//! { symbol: String, on: NaiveDate, first: Option<NaiveDate> }`, `BacktestError::InconsistentSnapshots
//! { on: NaiveDate, .. }` (AC-4; message carries the date), `bazaar_core::ports::InstrumentSnapshot`.

use std::str::FromStr;

use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::InstrumentSnapshot;
use chrono::NaiveDate;
use rust_decimal::Decimal;

use super::*;
use crate::types::BacktestError;

fn day(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

fn snap(on: NaiveDate, lot: u32) -> InstrumentSnapshot {
    InstrumentSnapshot {
        fetched_on: on,
        instrument: Instrument {
            instrument_token: 11,
            exchange_token: 22,
            tradingsymbol: "ABC".to_owned(),
            name: "ABC".to_owned(),
            exchange: Exchange::Nse,
            instrument_type: InstrumentType::Equity,
            segment: "SEG".to_owned(),
            expiry: None,
            strike: None,
            tick_size: Decimal::from_str("0.05").unwrap(),
            lot_size: lot.into(),
        },
    }
}

fn two() -> InstrumentHistory {
    InstrumentHistory::new(vec![snap(day(1, 10), 10), snap(day(1, 20), 20)]).unwrap()
}

#[test]
fn ac1_returns_d1_row_between_d1_and_d2() {
    let h = two();
    assert_eq!(h.as_of(day(1, 10)).unwrap().lot_size, 10); // T == D1
    assert_eq!(h.as_of(day(1, 15)).unwrap().lot_size, 10);
    assert_eq!(h.as_of(day(1, 19)).unwrap().lot_size, 10); // the day before D2
}

#[test]
fn ac1_returns_d2_row_from_d2_onward() {
    let h = two();
    assert_eq!(h.as_of(day(1, 20)).unwrap().lot_size, 20); // T == D2
    assert_eq!(h.as_of(day(6, 1)).unwrap().lot_size, 20);
}

#[test]
fn ac1_unsorted_input_is_handled_by_date_not_by_position() {
    let h = InstrumentHistory::new(vec![snap(day(1, 20), 20), snap(day(1, 10), 10)]).unwrap();
    assert_eq!(h.as_of(day(1, 15)).unwrap().lot_size, 10);
    assert_eq!(h.as_of(day(1, 25)).unwrap().lot_size, 20);
}

#[test]
fn ac1_single_snapshot_serves_every_later_date() {
    let h = InstrumentHistory::new(vec![snap(day(1, 10), 10)]).unwrap();
    assert_eq!(h.as_of(day(12, 31)).unwrap().lot_size, 10);
}

#[test]
fn ac2_before_first_snapshot_names_symbol_t_and_first_date() {
    let err = two().as_of(day(1, 9)).unwrap_err();
    assert!(
        matches!(
            &err,
            BacktestError::NoInstrumentSnapshot { symbol, on, first }
                if symbol == "ABC" && *on == day(1, 9) && *first == Some(day(1, 10))
        ),
        "{err:?}"
    );
    let msg = err.to_string();
    assert!(
        msg.contains("ABC") && msg.contains("2026-01-09") && msg.contains("2026-01-10"),
        "{msg}"
    );
}

#[test]
fn ac2_today_row_is_never_used_for_an_earlier_date() {
    // Even a very late first snapshot ("today's master") must not answer for the past.
    let h = InstrumentHistory::new(vec![snap(day(12, 1), 1)]).unwrap();
    assert!(matches!(
        h.as_of(day(6, 1)),
        Err(BacktestError::NoInstrumentSnapshot { .. })
    ));
}

#[test]
fn ac4_empty_list_is_refused() {
    let err = InstrumentHistory::new(vec![]).unwrap_err();
    // No date to name for an empty list; it must still be a typed error, not a panic.
    assert!(
        matches!(
            err,
            BacktestError::NoInstrumentSnapshot { first: None, .. } | BacktestError::Invalid(_)
        ),
        "{err:?}"
    );
}

fn refused_naming(list: Vec<InstrumentSnapshot>, date: NaiveDate) {
    let err = InstrumentHistory::new(list).unwrap_err();
    assert!(
        matches!(err, BacktestError::InconsistentSnapshots { on, .. } if on == date),
        "{err:?}"
    );
    assert!(err.to_string().contains(&date.to_string()), "{err}");
}

#[test]
fn ac4_token_mismatch_is_refused_naming_the_date() {
    let mut bad = snap(day(1, 20), 20);
    bad.instrument.instrument_token = 99;
    refused_naming(vec![snap(day(1, 10), 10), bad], day(1, 20));
}

#[test]
fn ac4_exchange_mismatch_is_refused_naming_the_date() {
    let mut bad = snap(day(1, 20), 20);
    bad.instrument.exchange = Exchange::Bse;
    refused_naming(vec![snap(day(1, 10), 10), bad], day(1, 20));
}

#[test]
fn ac4_symbol_mismatch_is_refused_naming_the_date() {
    let mut bad = snap(day(1, 20), 20);
    bad.instrument.tradingsymbol = "XYZ".to_owned();
    refused_naming(vec![snap(day(1, 10), 10), bad], day(1, 20));
}

#[test]
fn ac4_duplicate_date_is_refused_naming_the_date() {
    refused_naming(vec![snap(day(1, 10), 10), snap(day(1, 10), 11)], day(1, 10));
}
