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

const HEAD: &str = "Securities in Ban For the Trade Date 05-MAR-2026:";

#[test]
fn banlist_body_cut_mid_row_is_refused() {
    let day = NaiveDate::from_ymd_opt(2026, 3, 5).expect("date");
    for (body, line) in [
        (format!("{HEAD}\n1,ALPHA\n2,BRA"), 3),
        (format!("{HEAD}\r\n1,ALPHA\r\n2,BAJAJ-AU"), 3),
        (format!("{HEAD}\n1,ALPHA"), 2),
    ] {
        let got = parse_banlist(body.as_bytes(), day);
        assert_eq!(got, Err(BanListError::Truncated { line }), "{body:?}");
    }
}

#[test]
fn banlist_truncated_body_refused() {
    let day = NaiveDate::from_ymd_opt(2026, 3, 5).expect("date");
    let got = parse_banlist(HEAD.as_bytes(), day);
    assert_eq!(got, Err(BanListError::Truncated { line: 1 }));
    assert!(parse_banlist(format!("{HEAD}\n").as_bytes(), day).is_ok());
}

#[test]
fn banlist_non_utf8_on_header_line_is_bad_header() {
    let day = NaiveDate::from_ymd_opt(2026, 3, 5).expect("date");
    let mut body = b"Securities in Ban \xff\xfe".to_vec();
    body.extend_from_slice(b"\n1,ALPHA\n");
    assert_eq!(
        parse_banlist(&body, day),
        Err(BanListError::BadHeader { line: 1 })
    );
    let mut row = format!("{HEAD}\n1,AL").into_bytes();
    row.extend_from_slice(b"\xffPHA\n");
    assert_eq!(
        parse_banlist(&row, day),
        Err(BanListError::BadSymbol { line: 2 })
    );
}
