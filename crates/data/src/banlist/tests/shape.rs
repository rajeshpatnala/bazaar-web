//! Shapes close to the known one are refused, not guessed.

#![allow(clippy::expect_used)]

use chrono::NaiveDate;

use super::{BanListError, parse_banlist};

#[test]
fn banlist_near_miss_header_and_row_shapes_are_refused() {
    let day = NaiveDate::from_ymd_opt(2026, 3, 5).expect("date");
    let read = |date: &str, row: &str| {
        let body = format!("Securities in Ban For the Trade Date {date}:\n{row}\n");
        parse_banlist(body.as_bytes(), day)
    };
    assert!(read("05-MAR-2026", " 1 , alpha ").is_ok());
    for date in ["5-MAR-2026", "05-MARCH-2026", "05-Mar-2026"] {
        let got = read(date, "1,ALPHA");
        assert_eq!(got, Err(BanListError::BadHeader { line: 1 }), "{date}");
    }
    for row in ["+1,ALPHA", "01,ALPHA", "\t1,ALPHA"] {
        let got = read("05-MAR-2026", row);
        assert_eq!(got, Err(BanListError::BadRowNumber { line: 2 }), "{row:?}");
    }
    for row in ["1,ALPHA\t", "1,ALPHA\r\r", "1,\u{a0}ALPHA", "1,=ALPHA"] {
        let got = read("05-MAR-2026", row);
        assert_eq!(got, Err(BanListError::BadSymbol { line: 2 }), "{row:?}");
    }
}
