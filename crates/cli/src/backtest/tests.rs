//! Unit tests of the cases the acceptance suite does not reach.

use bazaar_core::instrument::Exchange;
use chrono::NaiveDate;

use super::*;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 3, d).unwrap()
}

fn request(universe: &[&str]) -> AssembleRequest {
    AssembleRequest {
        exchange: Exchange::Nse,
        universe: universe.iter().map(|s| (*s).to_owned()).collect(),
        interval: Interval::Day,
        from: day(2),
        to: day(6),
    }
}

/// The refused field, or `None` for anything else.
fn field(r: &AssembleRequest) -> Option<&'static str> {
    match check_request(r) {
        Err(AssembleError::InvalidRequest { field }) => Some(field),
        _ => None,
    }
}

/// A comma in a symbol would make the stored universe label read as two symbols.
#[test]
fn a_symbol_holding_a_comma_or_control_character_is_refused() {
    assert_eq!(field(&request(&["AAA,BBB"])), Some("universe"));
    assert_eq!(field(&request(&["AAA\n"])), Some("universe"));
    assert!(check_request(&request(&["M&M", "BAJAJ-AUTO"])).is_ok());
}

#[test]
fn an_exchange_without_cash_charges_is_refused() {
    let mut r = request(&["AAA"]);
    r.exchange = Exchange::Nfo;
    assert_eq!(field(&r), Some("exchange"));
}

/// Every caller character a message could carry is refused first, so one check covers them all.
#[test]
fn every_control_character_in_a_symbol_is_refused() {
    for c in ['\0', '\t', '\r', '\u{1b}', '\u{7f}', '\u{85}'] {
        let s = format!("AA{c}A");
        assert_eq!(field(&request(&["GOOD", &s])), Some("universe"), "{c:?}");
    }
}
