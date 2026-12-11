//! LIVE slice 9a, AC-94: the instrument type's own constructor refuses a bad row.
#![allow(clippy::unwrap_used)]

use bazaar_core::error::DomainError;
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde_json::json;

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

const DERIVATIVES: [InstrumentType; 3] = [
    InstrumentType::Future,
    InstrumentType::Call,
    InstrumentType::Put,
];

/// Options carry a positive strike, so only the expiry rule can refuse them.
fn make_derivative(r: &mut Instrument, kind: InstrumentType) {
    let option = matches!(kind, InstrumentType::Call | InstrumentType::Put);
    r.strike = option.then(|| Decimal::new(100, 0));
    r.instrument_type = kind;
}

#[test]
fn ac94_constructor_accepts_a_good_row_unchanged() {
    assert_eq!(Instrument::new(equity()), Ok(equity()));
}

#[test]
fn ac94_constructor_accepts_a_derivative_with_expiry() {
    for kind in DERIVATIVES {
        let mut row = equity();
        make_derivative(&mut row, kind);
        row.expiry = Some(day());
        assert_eq!(Instrument::new(row.clone()), Ok(row));
    }
}

#[test]
fn ac94_constructor_refuses_zero_and_negative_tick() {
    for tick in [Decimal::ZERO, Decimal::new(-5, 2)] {
        assert_eq!(refused(|r| r.tick_size = tick), DomainError::InvalidTick);
    }
}

#[test]
fn ac94_constructor_refuses_zero_lot() {
    assert_eq!(refused(|r| r.lot_size = 0), DomainError::InvalidLotSize);
}

#[test]
fn ac94_constructor_refuses_a_derivative_without_expiry() {
    for kind in DERIVATIVES {
        assert_eq!(
            refused(|r| make_derivative(r, kind.clone())),
            DomainError::InvalidExpiry,
            "{kind:?}"
        );
    }
}

#[test]
fn ac94_constructor_refuses_an_equity_with_expiry() {
    assert_eq!(
        refused(|r| r.expiry = Some(day())),
        DomainError::InvalidExpiry
    );
}

/// The bad character sits in the middle of the value, so trimming cannot hide it.
fn assert_control_refused(field: &'static str, set: impl Fn(&mut Instrument, String)) {
    for bad in ['\n', '\r', '\t', '\0', '\u{1b}', '\u{7f}', '\u{85}'] {
        let got = refused(|r| set(r, format!("QZX{bad}QZX")));
        assert_eq!(
            got,
            DomainError::ControlCharacter { field },
            "{field} with {bad:?}"
        );
        // The message names the field and never echoes the value.
        let text = got.to_string();
        assert!(text.contains(field), "{text:?}");
        assert!(!text.contains("QZX") && !text.contains(bad), "{text:?}");
        assert!(!format!("{got:?}").contains("QZX"), "{got:?}");
    }
}

#[test]
fn ac94_constructor_refuses_control_characters_in_tradingsymbol() {
    assert_control_refused("tradingsymbol", |r, v| r.tradingsymbol = v);
}

#[test]
fn ac94_constructor_refuses_control_characters_in_name() {
    assert_control_refused("name", |r, v| r.name = v);
}

#[test]
fn ac94_constructor_refuses_control_characters_in_segment() {
    assert_control_refused("segment", |r, v| r.segment = v);
}

#[test]
fn ac94_constructor_refuses_control_characters_in_unknown_exchange() {
    assert_control_refused("exchange", |r, v| r.exchange = Exchange::Other(v));
}

#[test]
fn ac94_constructor_refuses_control_characters_in_unknown_type() {
    assert_control_refused("instrument_type", |r, v| {
        r.instrument_type = InstrumentType::Other(v);
    });
}

#[test]
fn ac94_deserialising_cannot_skip_the_constructor_checks() {
    let good = serde_json::to_value(equity()).unwrap();
    assert_eq!(
        serde_json::from_value::<Instrument>(good.clone()).unwrap(),
        equity()
    );
    let control = |field| DomainError::ControlCharacter { field };
    for (key, value, rule) in [
        ("lot_size", json!(0), DomainError::InvalidLotSize),
        ("tick_size", json!("0"), DomainError::InvalidTick),
        ("tick_size", json!("-0.05"), DomainError::InvalidTick),
        ("expiry", json!("2031-01-29"), DomainError::InvalidExpiry),
        (
            "instrument_type",
            json!("Future"),
            DomainError::InvalidExpiry,
        ),
        (
            "tradingsymbol",
            json!("AB\u{1b}CD"),
            control("tradingsymbol"),
        ),
        ("name", json!("AB\nCD"), control("name")),
        ("segment", json!("AB\0CD"), control("segment")),
        ("exchange", json!({"Other": "AB\nCD"}), control("exchange")),
        (
            "instrument_type",
            json!({"Other": "AB\nCD"}),
            control("instrument_type"),
        ),
    ] {
        let mut row = good.clone();
        row[key] = value;
        let err = serde_json::from_value::<Instrument>(row)
            .unwrap_err()
            .to_string();
        assert!(err.contains(&rule.to_string()), "{key}: {err}");
    }
}
