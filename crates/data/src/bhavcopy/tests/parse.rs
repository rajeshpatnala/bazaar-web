//! Slice 11a1 unit test, moved out of `parse.rs`. Wire from `bhavcopy/mod.rs` with
//! `#[cfg(test)] #[path = "tests/parse.rs"] mod parse_tests;`

use chrono::NaiveDate;

use super::{BhavcopyError, parse_bhavcopy};

const CSV: &str = include_str!("../../../../../fixtures/bhavcopy/nse_cm_20260305.csv");

#[test]
fn price_that_would_be_reinterpreted_or_rounded_is_refused() {
    let day = NaiveDate::from_ymd_opt(2026, 3, 5).unwrap_or_default();
    assert!(parse_bhavcopy(CSV.as_bytes(), day).is_ok(), "control");
    // Lenient decimal parsing would read the first as 104.25 and round the second.
    for value in ["1_04.25", "104.2500000000000000000000000000001"] {
        let csv = CSV.replacen(",104.25,", &format!(",{value},"), 1);
        let got = parse_bhavcopy(csv.as_bytes(), day);
        let refused = matches!(
            &got,
            Err(BhavcopyError::BadRow {
                line: 2,
                column,
                ..
            }) if column.to_string() == "ClsPric"
        );
        assert!(refused, "{value}: {got:?}");
    }
}
