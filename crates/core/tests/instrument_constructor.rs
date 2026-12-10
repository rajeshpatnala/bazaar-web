//! LIVE slice 9, AC-91: the instrument type's own constructor refuses a bad row.
#![allow(clippy::unwrap_used)]

use bazaar_core::error::DomainError;
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use chrono::NaiveDate;
use rust_decimal::Decimal;

/// A valid cash equity row, not yet checked.
fn equity() -> Instrument {
    Instrument {
        instrument_token: 1,
        exchange_token: 2,
        tradingsymbol: "TESTEQ".into(),
        name: "TEST EQUITY".into(),
        exchange: Exchange::Nse,
        instrument_type: InstrumentType::Equity,
        segment: "NSE".into(),
        expiry: None,
        strike: None,
        tick_size: Decimal::new(5, 2),
        lot_size: 1,
    }
}

fn day() -> NaiveDate {
    NaiveDate::from_ymd_opt(2031, 1, 29).unwrap()
}

fn refused(edit: impl FnOnce(&mut Instrument)) -> DomainError {
    let mut row = equity();
    edit(&mut row);
    Instrument::new(row).unwrap_err()
}

#[test]
fn ac91_constructor_accepts_a_good_row_unchanged() {
    assert_eq!(Instrument::new(equity()), Ok(equity()));
}

#[test]
fn ac91_constructor_refuses_zero_and_negative_tick() {
    for tick in [Decimal::ZERO, Decimal::new(-5, 2)] {
        assert_eq!(refused(|r| r.tick_size = tick), DomainError::InvalidTick);
    }
}

#[test]
fn ac91_constructor_refuses_zero_lot() {
    assert_eq!(refused(|r| r.lot_size = 0), DomainError::InvalidLotSize);
}

#[test]
fn ac91_constructor_refuses_wrong_expiry_for_the_type() {
    assert_eq!(
        refused(|r| r.instrument_type = InstrumentType::Future),
        DomainError::InvalidExpiry
    );
    assert_eq!(
        refused(|r| r.expiry = Some(day())),
        DomainError::InvalidExpiry
    );
}

/// Newline, NUL and ESC in the middle of the value, so trimming cannot hide them.
fn assert_control_refused(field: &'static str, set: impl Fn(&mut Instrument, String)) {
    for bad in ['\n', '\r', '\t', '\0', '\u{1b}', '\u{7f}', '\u{85}'] {
        let got = refused(|r| set(r, format!("AB{bad}CD")));
        assert_eq!(
            got,
            DomainError::ControlCharacter { field },
            "{field} with {bad:?}"
        );
    }
}

#[test]
fn ac91_constructor_refuses_control_characters_in_tradingsymbol() {
    assert_control_refused("tradingsymbol", |r, v| r.tradingsymbol = v);
}

#[test]
fn ac91_constructor_refuses_control_characters_in_name() {
    assert_control_refused("name", |r, v| r.name = v);
}

#[test]
fn ac91_constructor_refuses_control_characters_in_segment() {
    assert_control_refused("segment", |r, v| r.segment = v);
}

#[test]
fn ac91_constructor_refuses_control_characters_in_unknown_exchange() {
    assert_control_refused("exchange", |r, v| r.exchange = Exchange::Other(v));
}

#[test]
fn ac91_constructor_refuses_control_characters_in_unknown_type() {
    assert_control_refused("instrument_type", |r, v| {
        r.instrument_type = InstrumentType::Other(v);
    });
}

#[test]
fn ac91_deserialising_cannot_skip_the_constructor_checks() {
    let good = serde_json::to_value(equity()).unwrap();
    assert!(serde_json::from_value::<Instrument>(good.clone()).is_ok());
    for (key, value) in [
        ("lot_size", serde_json::json!(0)),
        ("tick_size", serde_json::json!("0")),
        ("expiry", serde_json::json!("2031-01-29")),
        ("tradingsymbol", serde_json::json!("AB\u{1b}CD")),
        ("name", serde_json::json!("AB\nCD")),
    ] {
        let mut row = good.clone();
        row[key] = value;
        assert!(serde_json::from_value::<Instrument>(row).is_err(), "{key}");
    }
}
