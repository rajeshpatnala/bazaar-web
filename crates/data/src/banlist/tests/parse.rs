//! Slice 12 acceptance tests for the ban list parser and `ban_list_read` (AC-1203..AC-1205).
//! Wire from `banlist/mod.rs` with `#[cfg(test)] #[path = "tests/parse.rs"] mod parse_tests;`.
//! The file format is from memory (O13); the tests pin the shape the criteria give.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::len_zero,
    clippy::const_is_empty,
    clippy::bool_assert_comparison,
    clippy::manual_assert,
    clippy::format_push_string,
    clippy::type_complexity,
    clippy::match_wildcard_for_single_variants,
    unreachable_pub,
    dead_code
)]

use chrono::{DateTime, Duration, NaiveDate, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};

use super::{
    BanListError, BanListFile, BanListRead, MAX_FIELD_LEN, MAX_ROWS, ban_list_read, parse_banlist,
};

fn day() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()
}

const HEADER: &str = "Securities in Ban For the Trade Date 05-MAR-2026:";

fn file(rows: &[&str]) -> Vec<u8> {
    let mut text = HEADER.to_owned();
    for r in rows {
        text.push('\n');
        text.push_str(r);
    }
    text.push('\n');
    text.into_bytes()
}

fn err(body: &[u8]) -> BanListError {
    parse_banlist(body, day()).expect_err("must be refused")
}

#[test]
fn banlist_parses_listed_symbols() {
    let body = file(&["1,ALPHA", "2, bravo ", "3,M&M", "4,BAJAJ-AUTO", "5,ABC123"]);
    let f = parse_banlist(&body, day()).unwrap();
    assert_eq!(f.trade_date, day());
    // Trimmed, upper-case, file order, all five (one is not enough, nor two).
    assert_eq!(f.symbols, ["ALPHA", "BRAVO", "M&M", "BAJAJ-AUTO", "ABC123"]);
    // Windows line endings read the same.
    let crlf = String::from_utf8(body).unwrap().replace('\n', "\r\n");
    assert_eq!(parse_banlist(crlf.as_bytes(), day()).unwrap(), f);
}

#[test]
fn banlist_for_another_trade_date_refused() {
    let body = file(&["1,ALPHA"]);
    let asked = NaiveDate::from_ymd_opt(2026, 3, 6).unwrap();
    let e = parse_banlist(&body, asked).expect_err("other day");
    assert!(
        matches!(e, BanListError::DateMismatch { asked: a, found } if a == asked && found == day()),
        "{e:?}"
    );
}

#[test]
fn banlist_file_dated_after_the_asked_day_refused_and_lowercase_month_is_bad_header() {
    let asked = NaiveDate::from_ymd_opt(2026, 3, 4).unwrap();
    let e = parse_banlist(&file(&["1,ALPHA"]), asked).expect_err("later day");
    assert!(
        matches!(e, BanListError::DateMismatch { asked: a, found } if a == asked && found == day()),
        "{e:?}"
    );
    let lower = b"Securities in Ban For the Trade Date 05-mar-2026:\n1,ALPHA\n";
    let e = err(lower);
    assert!(matches!(e, BanListError::BadHeader { line: 1 }), "{e:?}");
}

#[test]
fn banlist_header_only_is_empty_but_valid() {
    let f = parse_banlist(&file(&[]), day()).unwrap();
    assert_eq!(f.trade_date, day());
    assert_eq!(f.symbols, Vec::<String>::new());
}

#[test]
fn banlist_empty_body_is_refused_not_empty() {
    for body in [&b""[..], b"\n", b"  \r\n\r\n"] {
        let e = err(body);
        assert!(matches!(e, BanListError::EmptyBody), "{body:?}: {e:?}");
    }
}

#[test]
fn banlist_malformed_rows_refused_by_rule() {
    // Header rules.
    let header = |text: &str| err(format!("{text}\n1,ALPHA\n").as_bytes());
    for text in [
        "1,ALPHA",
        "Securities in Ban For the Trade Date",
        "Securities in Ban For the Trade Date 05-MAR-2026",
        "Securities in Ban For the Trade Date 2026-03-05:",
        "Securities in Ban For the Trade Date 05-XXX-2026:",
        "Securities in Ban For the Trade Date 31-FEB-2026:",
        "Something else 05-MAR-2026:",
    ] {
        let e = header(text);
        assert!(
            matches!(e, BanListError::BadHeader { line: 1 }),
            "{text}: {e:?}"
        );
    }
    // Row rules, each on line 3 after one good row, so a half-right parser that checks
    // only the first row fails.
    let long = "A".repeat(MAX_FIELD_LEN + 1);
    let cases: Vec<(String, fn(&BanListError) -> bool)> = vec![
        ("3,BRAVO".into(), |e| {
            matches!(e, BanListError::BadRowNumber { line: 3 })
        }),
        ("x,BRAVO".into(), |e| {
            matches!(e, BanListError::BadRowNumber { line: 3 })
        }),
        ("1,BRAVO".into(), |e| {
            matches!(e, BanListError::BadRowNumber { line: 3 })
        }),
        ("2,ALPHA".into(), |e| {
            matches!(e, BanListError::DuplicateSymbol { line: 3 })
        }),
        ("2, alpha".into(), |e| {
            matches!(e, BanListError::DuplicateSymbol { line: 3 })
        }),
        ("2,BRA VO".into(), |e| {
            matches!(e, BanListError::BadSymbol { line: 3 })
        }),
        ("2,BRA_VO".into(), |e| {
            matches!(e, BanListError::BadSymbol { line: 3 })
        }),
        ("2,BRA\u{7}VO".into(), |e| {
            matches!(e, BanListError::BadSymbol { line: 3 })
        }),
        ("2,BRÄVO".into(), |e| {
            matches!(e, BanListError::BadSymbol { line: 3 })
        }),
        ("2,".into(), |e| {
            matches!(e, BanListError::BadSymbol { line: 3 })
        }),
        ("2".into(), |e| {
            matches!(e, BanListError::BadSymbol { line: 3 })
        }),
        ("2,BRAVO,EXTRA".into(), |e| {
            matches!(e, BanListError::BadSymbol { line: 3 })
        }),
        (format!("2,{long}"), |e| {
            matches!(e, BanListError::FieldTooLong { line: 3 })
        }),
    ];
    for (row, is_expected) in cases {
        let e = err(format!("{HEADER}\n1,ALPHA\n{row}\n").as_bytes());
        assert!(is_expected(&e), "{row:?}: {e:?}");
    }
    // A control character or NUL inside a symbol, and a blank line in the middle, are refused.
    let e = err(format!("{HEADER}\n1,AL\0PHA\n").as_bytes());
    assert!(matches!(e, BanListError::BadSymbol { line: 2 }), "{e:?}");
    let e = err(format!("{HEADER}\n1,ALPHA\n\n2,BRAVO\n").as_bytes());
    assert!(matches!(e, BanListError::BadRowNumber { line: 3 }), "{e:?}");
    // Not UTF-8.
    let mut bad = file(&["1,ALPHA"]);
    bad.extend_from_slice(&[0xff, 0xfe]);
    assert!(parse_banlist(&bad, day()).is_err());
}

#[test]
fn banlist_row_and_field_bounds_exact_at_cap_and_one_over() {
    let at = "A".repeat(MAX_FIELD_LEN);
    let f = parse_banlist(&file(&[&format!("1,{at}")]), day()).unwrap();
    assert_eq!(f.symbols, [at]);

    let rows = |n: usize| -> Vec<u8> {
        let mut text = format!("{HEADER}\n");
        for i in 1..=n {
            text.push_str(&format!("{i},S{i}\n"));
        }
        text.into_bytes()
    };
    assert_eq!(
        parse_banlist(&rows(MAX_ROWS), day()).unwrap().symbols.len(),
        MAX_ROWS
    );
    let e = err(&rows(MAX_ROWS + 1));
    assert!(matches!(e, BanListError::TooManyRows), "{e:?}");
}

#[test]
fn banlist_errors_never_carry_a_cell_value() {
    // Hostile cell values that must not show up in any error's Display or Debug.
    for cell in ["SECRETSYM!", "SECRETSYM\u{7}", "SECRETSYM_X"] {
        let e = err(format!("{HEADER}\n1,ALPHA\n2,{cell}\n").as_bytes());
        let text = format!("{e} {e:?}");
        assert!(!text.contains("SECRETSYM"), "{text}");
    }
    let e = err(format!("{HEADER}\n1,ALPHA\n2,ALPHA\n").as_bytes());
    assert!(!format!("{e} {e:?}").contains("ALPHA"));
    let e = err(b"SECRETHEADER 05-MAR-2026:\n1,ALPHA\n");
    assert!(!format!("{e} {e:?}").contains("SECRETHEADER"));
}

// ---- ban_list_read (AC-1205) ----

fn at(h: u32, m: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 3, 5, h, m, 0).unwrap()
}

fn list(date: NaiveDate) -> BanListFile {
    BanListFile {
        trade_date: date,
        symbols: vec!["ALPHA".to_owned(), "BRAVO".to_owned()],
    }
}

const MAX_AGE: u32 = 24;

#[test]
fn ban_list_read_available_for_today_within_age() {
    let fetched = at(8, 0);
    let now = at(9, 0);
    let read = ban_list_read(Ok((list(day()), fetched)), now, MAX_AGE);
    match read {
        BanListRead::Available {
            trade_date,
            symbols,
            fetched_at,
        } => {
            assert_eq!(trade_date, day());
            assert_eq!(symbols, ["ALPHA", "BRAVO"]);
            assert_eq!(fetched_at, fetched);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn ban_list_read_unavailable_on_error() {
    let read = ban_list_read(
        Err(BanListError::NotPublished { date: day() }),
        at(9, 0),
        MAX_AGE,
    );
    assert!(matches!(read, BanListRead::Unavailable { .. }), "{read:?}");
    // An empty-but-valid list is Available, never confused with an error.
    let empty = BanListFile {
        trade_date: day(),
        symbols: vec![],
    };
    let read = ban_list_read(Ok((empty, at(8, 0))), at(9, 0), MAX_AGE);
    assert!(
        matches!(&read, BanListRead::Available { symbols, .. } if symbols.is_empty()),
        "{read:?}"
    );
}

#[test]
fn ban_list_read_stale_fetch_unavailable() {
    // Age exactly at the limit still counts; one second past it does not.
    let now = at(12, 0);
    let limit = Duration::hours(i64::from(MAX_AGE));
    let at_limit = ban_list_read(Ok((list(day()), now - limit)), now, MAX_AGE);
    assert!(
        matches!(at_limit, BanListRead::Available { .. }),
        "{at_limit:?}"
    );
    let over = ban_list_read(
        Ok((list(day()), now - limit - Duration::seconds(1))),
        now,
        MAX_AGE,
    );
    assert!(matches!(over, BanListRead::Unavailable { .. }), "{over:?}");
    // A fetch stamped in the future is not fresh either.
    let future = ban_list_read(Ok((list(day()), now + Duration::hours(1))), now, MAX_AGE);
    assert!(
        matches!(future, BanListRead::Unavailable { .. }),
        "{future:?}"
    );
}

#[test]
fn ban_list_read_yesterdays_list_unavailable() {
    let yesterday = day().pred_opt().unwrap();
    // Fetched minutes ago, so only the date rule can refuse it.
    let read = ban_list_read(Ok((list(yesterday), at(8, 55))), at(9, 0), MAX_AGE);
    assert!(matches!(read, BanListRead::Unavailable { .. }), "{read:?}");
    let tomorrow = day().succ_opt().unwrap();
    let read = ban_list_read(Ok((list(tomorrow), at(8, 55))), at(9, 0), MAX_AGE);
    assert!(matches!(read, BanListRead::Unavailable { .. }), "{read:?}");
}

#[test]
fn ban_list_read_reasons_name_which_rule() {
    let reason = |read: BanListRead| match read {
        BanListRead::Unavailable { reason } => format!("{reason:?}"),
        other => panic!("{other:?}"),
    };
    let yesterday = day().pred_opt().unwrap();
    let error = reason(ban_list_read(
        Err(BanListError::Status(500)),
        at(9, 0),
        MAX_AGE,
    ));
    let date = reason(ban_list_read(
        Ok((list(yesterday), at(8, 55))),
        at(9, 0),
        MAX_AGE,
    ));
    let old = reason(ban_list_read(
        Ok((list(day()), at(0, 0) - Duration::hours(30))),
        at(9, 0),
        MAX_AGE,
    ));
    let tomorrow = day().succ_opt().unwrap();
    let next_day = reason(ban_list_read(
        Ok((list(tomorrow), at(8, 55))),
        at(9, 0),
        MAX_AGE,
    ));
    let future_fetch = reason(ban_list_read(
        Ok((list(day()), at(10, 0))),
        at(9, 0),
        MAX_AGE,
    ));
    assert!(
        error != date && date != old && error != old,
        "{error} {date} {old}"
    );
    assert_ne!(future_fetch, old, "future fetch must not read as stale");
    assert_ne!(future_fetch, error);
    assert_ne!(future_fetch, date);
    // The same rule refused both; the reason may also carry the dates it saw.
    let rule = |r: &str| {
        r.split([' ', '{', '('])
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(
        rule(&next_day),
        rule(&date),
        "tomorrow's list is a date-rule refusal like yesterday's"
    );
}

#[test]
fn ban_list_read_uses_the_ist_date_of_now() {
    // 00:30 IST on the 6th is still the 5th in UTC: the IST date decides.
    let now = Kolkata.with_ymd_and_hms(2026, 3, 6, 0, 30, 0).unwrap();
    let read = ban_list_read(Ok((list(day()), now - Duration::hours(1))), now, MAX_AGE);
    assert!(matches!(read, BanListRead::Unavailable { .. }), "{read:?}");
    // The positive half: a 06-MAR list fetched 00:10 IST, read 00:30 IST on 06-MAR.
    let sixth = day().succ_opt().unwrap();
    let fetched = Kolkata.with_ymd_and_hms(2026, 3, 6, 0, 10, 0).unwrap();
    let read = ban_list_read(Ok((list(sixth), fetched)), now, MAX_AGE);
    assert!(matches!(read, BanListRead::Available { .. }), "{read:?}");
}

#[test]
fn ban_list_read_unavailable_on_every_error() {
    let errors = vec![
        BanListError::DisallowedUrl { reason: "x" },
        BanListError::NotPublished { date: day() },
        BanListError::Status(500),
        BanListError::DownloadTooLarge { max: 1 },
        BanListError::Timeout { secs: 1 },
        BanListError::Transport { reason: "x" },
        BanListError::DateMismatch {
            asked: day(),
            found: day().succ_opt().unwrap(),
        },
        BanListError::EmptyBody,
        BanListError::BadHeader { line: 1 },
        BanListError::BadRowNumber { line: 2 },
        BanListError::DuplicateSymbol { line: 2 },
        BanListError::BadSymbol { line: 2 },
        BanListError::FieldTooLong { line: 2 },
        BanListError::TooManyRows,
    ];
    for e in errors {
        let label = format!("{e:?}");
        let read = ban_list_read(Err(e), at(9, 0), MAX_AGE);
        assert!(
            matches!(read, BanListRead::Unavailable { .. }),
            "{label}: {read:?}"
        );
    }
}

#[test]
fn banlist_errors_never_carry_an_overlong_or_cr_cell_value() {
    let long = format!("SECRETSYM{}", "X".repeat(MAX_FIELD_LEN));
    let e = err(format!("{HEADER}\n1,ALPHA\n2,{long}\n").as_bytes());
    assert!(matches!(e, BanListError::FieldTooLong { line: 3 }), "{e:?}");
    assert!(!format!("{e} {e:?}").contains("SECRETSYM"));
    let e = err(format!("{HEADER}\n1,ALPHA\n2,SECRET\rSYM\n").as_bytes());
    assert!(matches!(e, BanListError::BadSymbol { line: 3 }), "{e:?}");
    assert!(!format!("{e} {e:?}").contains("SECRET"));
}
