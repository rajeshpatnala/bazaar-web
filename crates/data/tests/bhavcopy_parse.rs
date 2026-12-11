//! Slice 11a1 acceptance tests: bhavcopy CSV parse (AC-113, AC-513, AC-514).
//! Synthetic fixtures under `fixtures/bhavcopy/` only; no network, no archive.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    // Names in errors are compared through `to_string`, so any bounded text type works.
    clippy::cmp_owned,
    clippy::implicit_clone,
    unreachable_pub
)]

#[path = "common/bhavcopy_kit.rs"]
mod kit;

use std::str::FromStr;

use bazaar_data::bhavcopy::{BhavcopyError, MAX_FIELD_LEN, MAX_ROWS, parse_bhavcopy};
use chrono::NaiveDate;
use kit::{CSV, day, file_date};
use rust_decimal::Decimal;

fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

type Expected<'a> = (&'a str, &'a str, NaiveDate, [Decimal; 4], u64);

fn expected<'a>(symbol: &'a str, series: &'a str, ohlc: [&str; 4], volume: u64) -> Expected<'a> {
    (symbol, series, file_date(), ohlc.map(dec), volume)
}

#[test]
fn bhavcopy_parse_keeps_every_row_with_exact_decimals_ac113() {
    let rows = parse_bhavcopy(CSV.as_bytes(), file_date()).unwrap();
    // All three, including the non-EQ series and the zero-volume row.
    assert_eq!(rows.len(), CSV.lines().count() - 1);
    let got: Vec<Expected<'_>> = rows
        .iter()
        .map(|r| {
            (
                r.symbol.as_str(),
                r.series.as_str(),
                r.date,
                [r.open, r.high, r.low, r.close],
                r.volume,
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            expected(
                "ALPHA",
                "EQ",
                ["100.00", "105.50", "99.05", "104.25"],
                12345
            ),
            expected(
                "BETA",
                "EQ",
                ["2500.10", "2510.00", "2480.55", "2499.95"],
                700
            ),
            expected("GAMMA", "BE", ["12.35", "12.35", "12.35", "12.35"], 0),
        ]
    );
}

#[test]
fn bhavcopy_parse_accepts_bom_crlf_and_any_column_order_ac113() {
    let plain = parse_bhavcopy(CSV.as_bytes(), file_date()).unwrap();
    let windows = format!("\u{feff}{}", CSV.replace('\n', "\r\n"));
    for csv in [windows, kit::reversed_columns()] {
        assert_eq!(parse_bhavcopy(csv.as_bytes(), file_date()).unwrap(), plain);
    }
}

/// The error for `csv`, after proving the unchanged control file parses.
fn refusal(csv: &str) -> BhavcopyError {
    assert!(
        parse_bhavcopy(CSV.as_bytes(), file_date()).is_ok(),
        "control"
    );
    parse_bhavcopy(csv.as_bytes(), file_date()).expect_err("must refuse the whole file")
}

#[test]
fn bhavcopy_refuses_unknown_column_and_date_mismatch_ac113() {
    let e = refusal(&kit::with_extra_column("NewCol"));
    assert!(
        matches!(&e, BhavcopyError::UnknownColumn(c) if c.to_string() == "NewCol"),
        "{e:?}"
    );
    assert!(e.to_string().contains("NewCol"), "{e}");

    let e = parse_bhavcopy(CSV.as_bytes(), day(2026, 3, 6)).expect_err("wrong date");
    assert!(
        matches!(e, BhavcopyError::DateMismatch { asked, found, .. }
            if asked == day(2026, 3, 6) && found == file_date()),
        "{e:?}"
    );
}

#[test]
fn bhavcopy_refuses_unknown_column_and_date_mismatch_missing_column_ac113() {
    for name in [
        "TradDt",
        "ISIN",
        "TckrSymb",
        "SctySrs",
        "ClsPric",
        "TtlTradgVol",
    ] {
        let e = refusal(&kit::without_column(name));
        assert!(
            matches!(&e, BhavcopyError::MissingColumn(c) if c.to_string() == name),
            "{name}: {e:?}"
        );
        assert!(e.to_string().contains(name), "{e}");
    }
}

#[test]
fn bhavcopy_refuses_repeated_column_ac113() {
    let e = refusal(&kit::with_extra_column("ClsPric"));
    assert!(
        matches!(&e, BhavcopyError::DuplicateColumn(c) if c.to_string() == "ClsPric"),
        "{e:?}"
    );
}

#[test]
fn bhavcopy_refuses_one_row_of_another_date_ac113() {
    // Only the last row differs: checking the first row alone is not enough.
    let e = refusal(&kit::with_cell(4, "TradDt", "2026-03-04"));
    assert!(
        matches!(e, BhavcopyError::DateMismatch { asked, found, .. }
            if asked == file_date() && found == day(2026, 3, 4)),
        "{e:?}"
    );
}

#[test]
fn bhavcopy_refuses_any_unreadable_row_never_skips_it_ac113() {
    let cases = [
        ("TradDt", "05-03-2026"),
        ("TradDt", ""),
        ("TckrSymb", ""),
        ("TckrSymb", "BE\u{1b}TA"),
        ("SctySrs", "E\tQ"),
        ("OpnPric", "-"),
        ("OpnPric", "0"),
        // open above the high, below the low
        ("OpnPric", "9999.00"),
        ("OpnPric", "1.00"),
        ("HghPric", "abc"),
        ("HghPric", "inf"),
        ("HghPric", "1e400"),
        ("LwPric", ""),
        ("ClsPric", "0"),
        ("ClsPric", "-1.00"),
        ("ClsPric", "NaN"),
        // close above the high, below the low
        ("ClsPric", "9999.00"),
        ("ClsPric", "1.00"),
        ("TtlTradgVol", "-1"),
        ("TtlTradgVol", "1.5"),
        ("TtlTradgVol", "99999999999999999999999"),
    ];
    for (column, value) in cases {
        let e = refusal(&kit::with_cell(3, column, value));
        assert!(
            matches!(&e, BhavcopyError::BadRow { line: 3, column: c, .. }
                if c.to_string() == column),
            "{column}={value:?}: {e:?}"
        );
    }
}

#[test]
fn bhavcopy_refuses_high_below_low_ac113() {
    // Which price column is blamed is not pinned; the line is.
    let e = refusal(&kit::with_cell(3, "HghPric", "2000.00"));
    assert!(matches!(&e, BhavcopyError::BadRow { line: 3, .. }), "{e:?}");
}

#[test]
fn bhavcopy_refuses_short_long_and_cut_off_rows_ac113() {
    let short = CSV.replacen(",F1,1,,,,,\n", ",F1,1\n", 1);
    let long = CSV.replacen(",F1,1,,,,,\n", ",F1,1,,,,,,extra\n", 1);
    for csv in [short, long] {
        assert_ne!(csv, CSV, "test bug");
        let e = refusal(&csv);
        assert!(matches!(&e, BhavcopyError::BadRow { line: 2, .. }), "{e:?}");
    }
    // A file cut in the middle of the last row.
    let e = refusal(&CSV[..CSV.len() - 60]);
    assert!(matches!(&e, BhavcopyError::BadRow { line: 4, .. }), "{e:?}");
}

#[test]
fn bhavcopy_refuses_duplicate_symbol_and_series_ac113() {
    let again = format!("{CSV}{}\n", CSV.lines().nth(1).unwrap());
    let e = refusal(&again);
    assert!(
        matches!(&e, BhavcopyError::DuplicateRow { line: 5, .. }),
        "{e:?}"
    );
    // The same symbol in another series is a different row.
    let other = kit::with_cell(4, "TckrSymb", "ALPHA");
    assert!(parse_bhavcopy(other.as_bytes(), file_date()).is_ok());
}

#[test]
fn bhavcopy_refuses_non_utf8_row_ac113() {
    let mut bytes = CSV.as_bytes().to_vec();
    bytes[CSV.find("BETA,").unwrap()] = 0xFF;
    let got = parse_bhavcopy(&bytes, file_date());
    assert!(
        matches!(got, Err(BhavcopyError::BadRow { line: 3, .. })),
        "{got:?}"
    );
}

#[test]
fn bhavcopy_refuses_file_with_no_rows_ac113() {
    let header = format!("{}\n", CSV.lines().next().unwrap());
    let e = refusal(&header);
    assert!(matches!(e, BhavcopyError::NoRows { .. }), "{e:?}");
}

#[test]
fn bhavcopy_limits_are_finite_and_roomy_ac513() {
    // A real daily file is a few thousand rows.
    assert!((10_000..=1_000_000).contains(&MAX_ROWS));
    assert!((64..=1024).contains(&MAX_FIELD_LEN));
}

#[test]
fn bhavcopy_row_and_text_bounds_rows_ac513() {
    let at_cap = kit::with_rows(MAX_ROWS);
    assert_eq!(
        parse_bhavcopy(at_cap.as_bytes(), file_date())
            .unwrap()
            .len(),
        MAX_ROWS
    );
    let e = refusal(&kit::with_rows(MAX_ROWS + 1));
    assert!(matches!(e, BhavcopyError::TooManyRows { .. }), "{e:?}");
}

#[test]
fn bhavcopy_row_and_text_bounds_field_length_ac513() {
    let at_cap = kit::with_cell(3, "FinInstrmNm", &"N".repeat(MAX_FIELD_LEN));
    assert!(parse_bhavcopy(at_cap.as_bytes(), file_date()).is_ok());
    for column in ["FinInstrmNm", "TckrSymb", "Rmks"] {
        let e = refusal(&kit::with_cell(3, column, &"N".repeat(MAX_FIELD_LEN + 1)));
        assert!(
            matches!(&e, BhavcopyError::FieldTooLong { line: 3, .. }),
            "{column}: {e:?}"
        );
    }
}

#[test]
fn bhavcopy_row_and_text_bounds_errors_never_echo_input_ac513() {
    let long = "Z".repeat(100_000);
    let hostile = "\u{1b}[2Jgone";
    for csv in [
        kit::with_extra_column(&long),
        kit::with_extra_column(hostile),
        kit::with_cell(3, "TckrSymb", &long),
        kit::with_cell(3, "TckrSymb", hostile),
        kit::with_cell(3, "ClsPric", hostile),
        kit::with_cell(3, "TradDt", &long),
    ] {
        let e = refusal(&csv);
        for shown in [e.to_string(), format!("{e:?}")] {
            assert!(shown.len() < 500, "{} bytes", shown.len());
            assert!(!shown.chars().any(char::is_control), "{shown:?}");
        }
    }
}
