//! Slice 11a1 acceptance tests: bhavcopy CSV parse (AC-113, AC-513, AC-514).
//! Synthetic fixtures under `fixtures/bhavcopy/` only; no network, no archive.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    // Names in errors are compared through `to_string`, so any bounded text type works.
    clippy::cmp_owned,
    clippy::implicit_clone,
    unreachable_pub,
    // The shared kit also holds the zip helpers of the download tests.
    dead_code
)]

#[path = "common/bhavcopy_kit.rs"]
mod kit;

use std::str::FromStr;

use bazaar_data::bhavcopy::{
    BhavcopyError, MAX_BYTES, MAX_FIELD_LEN, MAX_PRICE_DIGITS, MAX_ROWS, parse_bhavcopy,
};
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
fn bhavcopy_refuses_missing_column_ac113() {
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
    // High below low on line 3 (BETA: low 2480.55): the rule blames the HghPric column.
    let e = refusal(&kit::with_cell(3, "HghPric", "2000.00"));
    assert_bad_row(&e, 3, "HghPric");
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
    assert!(matches!(e, BhavcopyError::NoRows), "{e:?}");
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
    assert!(matches!(e, BhavcopyError::TooManyRows), "{e:?}");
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

    // Neither character is a "control" to `char::is_control`: only ASCII output is safe.
    let e = refusal(&kit::with_extra_column("\u{202e}\u{2028}x"));
    assert!(matches!(e, BhavcopyError::UnknownColumn(_)), "{e:?}");
    assert_ascii(&e);

    let e = refusal(&kit::with_extra_column(&long));
    assert!(
        matches!(&e, BhavcopyError::UnknownColumn(c) if c.to_string().len() <= 64),
        "{e:?}"
    );
    assert_no_long_z_run(&e);

    for column in ["ClsPric", "TradDt", "TtlTradgVol"] {
        let e = refusal(&kit::with_cell(3, column, "MARKER123"));
        assert_bad_row(&e, 3, column);
        assert_hides(&e, "MARKER123");
    }

    // A header name that is not UTF-8.
    let bytes = with_byte_ff(&kit::with_extra_column("@@"));
    let e = parse_bhavcopy(&bytes, file_date()).expect_err("non-UTF-8 header");
    assert!(matches!(e, BhavcopyError::UnknownColumn(_)), "{e:?}");
    assert_ascii(&e);
}

fn assert_bad_row(e: &BhavcopyError, want_line: u64, want_column: &str) {
    assert!(
        matches!(e, BhavcopyError::BadRow { line, column, .. }
            if line.to_string() == want_line.to_string() && column.to_string() == want_column),
        "want BadRow line {want_line} column {want_column}: {e:?}"
    );
}

fn assert_ascii(e: &BhavcopyError) {
    for shown in [e.to_string(), format!("{e:?}")] {
        assert!(shown.is_ascii(), "{shown:?}");
        assert!(!shown.chars().any(char::is_control), "{shown:?}");
        assert!(shown.len() < 500, "{} bytes", shown.len());
    }
}

fn assert_hides(e: &BhavcopyError, secret: &str) {
    for shown in [e.to_string(), format!("{e:?}")] {
        assert!(!shown.contains(secret), "echoes the file: {shown:?}");
    }
}

fn assert_no_long_z_run(e: &BhavcopyError) {
    for shown in [e.to_string(), format!("{e:?}")] {
        assert!(!shown.contains(&"Z".repeat(65)), "{shown:?}");
    }
}

/// `csv` with the first byte of its `@@` placeholder replaced by 0xFF (never valid UTF-8).
fn with_byte_ff(csv: &str) -> Vec<u8> {
    let mut bytes = csv.as_bytes().to_vec();
    bytes[csv.find("@@").expect("test bug: placeholder")] = 0xFF;
    bytes
}

fn header_names() -> Vec<&'static str> {
    CSV.lines().next().unwrap().split(',').collect()
}

#[test]
fn bhavcopy_header_requires_all_34_exact_names() {
    let names = header_names();
    assert_eq!(names.len(), 34);
    for name in names {
        let e = refusal(&kit::without_column(name));
        assert!(
            matches!(&e, BhavcopyError::MissingColumn(c) if c.to_string() == name),
            "{name}: {e:?}"
        );
    }
    // Case and spaces count.
    for wrong in ["clspric", "CLSPRIC", " ClsPric", "ClsPric "] {
        let e = refusal(&kit::with_cell(1, "ClsPric", wrong));
        assert!(
            matches!(&e, BhavcopyError::UnknownColumn(_)),
            "{wrong:?}: {e:?}"
        );
    }
    // An empty name is unknown too.
    let e = refusal(&kit::with_extra_column(""));
    assert!(matches!(&e, BhavcopyError::UnknownColumn(_)), "{e:?}");
}

#[test]
fn bhavcopy_checks_unused_fields_too() {
    let e = refusal(&kit::with_cell(3, "FinInstrmNm", "BETA\tLTD"));
    assert_bad_row(&e, 3, "FinInstrmNm");

    let bytes = with_byte_ff(&kit::with_cell(3, "FinInstrmNm", "@@"));
    let e = parse_bhavcopy(&bytes, file_date()).expect_err("non-UTF-8 unused field");
    assert_bad_row(&e, 3, "FinInstrmNm");

    // The limit is in bytes: this is over it in bytes and far under it in characters.
    let wide = "\u{e9}".repeat(MAX_FIELD_LEN / 2 + 1);
    let e = refusal(&kit::with_cell(3, "FinInstrmNm", &wide));
    assert!(
        matches!(&e, BhavcopyError::FieldTooLong { line: 3, .. }),
        "{e:?}"
    );
}

#[test]
fn bhavcopy_checks_every_one_of_the_34_fields_ac513() {
    for column in header_names() {
        let e = refusal(&kit::with_cell(3, column, "1\u{1b}"));
        assert_bad_row(&e, 3, column);

        let bytes = with_byte_ff(&kit::with_cell(3, column, "@@"));
        let e = parse_bhavcopy(&bytes, file_date()).expect_err(column);
        assert_bad_row(&e, 3, column);

        let e = refusal(&kit::with_cell(3, column, &"1".repeat(MAX_FIELD_LEN + 1)));
        assert!(
            matches!(&e, BhavcopyError::FieldTooLong { line: 3, .. }),
            "{column}: {e:?}"
        );
    }
    // Every kind of control character, CR and LF inside quotes included.
    for value in [
        "a\0b", "a\tb", "a\u{7f}b", "a\u{80}b", "a\u{85}b", "a\u{9f}b", "\"a\nb\"", "\"a\rb\"",
    ] {
        let e = refusal(&kit::with_cell(3, "Rmks", value));
        assert_bad_row(&e, 3, "Rmks");
    }
}

#[test]
fn bhavcopy_stray_quote_never_swallows_rows() {
    let csv = kit::with_cell(3, "Rsvd4", "\"");
    let e = parse_bhavcopy(csv.as_bytes(), file_date())
        .expect_err("line 4 was swallowed and the rest returned as success");
    assert_bad_row(&e, 3, "Rsvd4");
}

#[test]
fn bhavcopy_refuses_quote_that_swallows_a_row_ac113() {
    let e = refusal(&kit::with_cell(3, "Rsvd4", "\""));
    assert_bad_row(&e, 3, "Rsvd4");

    let e = refusal(&kit::with_cell(3, "FinInstrmNm", "BETA\u{1b}LTD"));
    assert_bad_row(&e, 3, "FinInstrmNm");

    let bytes = with_byte_ff(&kit::with_cell(3, "FinInstrmNm", "@@"));
    let e = parse_bhavcopy(&bytes, file_date()).expect_err("byte 0xFF");
    assert_bad_row(&e, 3, "FinInstrmNm");
}

#[test]
fn bhavcopy_errors_carry_no_cell_value() {
    for column in ["ClsPric", "TradDt"] {
        let e = refusal(&kit::with_cell(3, column, "SECRETMARK"));
        assert_bad_row(&e, 3, column);
        assert_hides(&e, "SECRETMARK");
    }
    let name = format!("\u{202e}{}", "Z".repeat(200));
    let e = refusal(&kit::with_extra_column(&name));
    assert!(matches!(e, BhavcopyError::UnknownColumn(_)), "{e:?}");
    assert_ascii(&e);
    assert_no_long_z_run(&e);
}

#[test]
fn bhavcopy_errors_of_every_row_rule_hide_the_row_ac513() {
    let marked = kit::with_cell(3, "TckrSymb", "SECRETMARK");
    let row = marked.lines().nth(2).unwrap();

    let e = refusal(&format!("{marked}{row}\n"));
    assert!(
        matches!(e, BhavcopyError::DuplicateRow { line: 5, .. }),
        "{e:?}"
    );
    assert_hides(&e, "SECRETMARK");

    // A short row and a long row.
    for broken in ["SECRETMARK,1".to_owned(), format!("{row},SECRETMARK")] {
        let e = refusal(&marked.replacen(row, &broken, 1));
        assert!(matches!(e, BhavcopyError::BadRow { line: 3, .. }), "{e:?}");
        assert_hides(&e, "SECRETMARK");
    }

    let e = refusal(&kit::with_cell(
        3,
        "Rmks",
        &"SECRETMARK".repeat(MAX_FIELD_LEN),
    ));
    assert!(
        matches!(e, BhavcopyError::FieldTooLong { line: 3, .. }),
        "{e:?}"
    );
    assert_hides(&e, "SECRETMARK");

    let other_date = row.replacen("2026-03-05", "2026-03-04", 1);
    let e = refusal(&marked.replacen(row, &other_date, 1));
    assert!(matches!(e, BhavcopyError::DateMismatch { .. }), "{e:?}");
    assert_hides(&e, "SECRETMARK");
}

#[test]
fn bhavcopy_refuses_symbol_or_series_not_plain_ascii_ac513() {
    for column in ["TckrSymb", "SctySrs"] {
        for value in [
            "",
            "   ",
            " EQ",
            "EQ ",
            "E Q",
            "EQ\u{200b}",
            "EQ\u{202e}",
            "EQ\u{85}",
            // Cyrillic capital Ie, which looks like E.
            "\u{415}Q",
            // Same kind: no-break space, byte-order mark, full-width E, DEL, NUL.
            "EQ\u{a0}",
            "EQ\u{feff}",
            "\u{ff25}Q",
            "EQ\u{7f}",
            "EQ\0",
        ] {
            let e = refusal(&kit::with_cell(3, column, value));
            assert_bad_row(&e, 3, column);
        }
    }
    for symbol in ["M&M", "BAJAJ-AUTO"] {
        let csv = kit::with_cell(3, "TckrSymb", symbol);
        let rows = parse_bhavcopy(csv.as_bytes(), file_date()).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].symbol, symbol);
    }
}

#[test]
fn bhavcopy_refuses_blank_and_non_positive_values() {
    for (column, value) in [
        // These two pass the range check, so only the above-zero rule catches them.
        ("LwPric", "0"),
        ("LwPric", "-1.00"),
        ("LwPric", "0.00"),
        ("LwPric", "-0"),
        ("OpnPric", "0.00"),
        ("OpnPric", "-1.00"),
        ("OpnPric", ""),
        ("HghPric", "0"),
        ("HghPric", "-1.00"),
        ("HghPric", ""),
        ("ClsPric", "0.00"),
        ("ClsPric", ""),
        ("TckrSymb", "   "),
        ("SctySrs", ""),
        ("SctySrs", "   "),
        ("TtlTradgVol", ""),
        ("TtlTradgVol", "   "),
    ] {
        let e = refusal(&kit::with_cell(3, column, value));
        assert_bad_row(&e, 3, column);
    }
}

#[test]
fn bhavcopy_refuses_blank_rows_and_blank_files_ac113() {
    // A row of 34 empty fields, and a line of spaces, are rows: refused, never skipped.
    for extra in [",".repeat(33), "   ".to_owned()] {
        let e = refusal(&format!("{CSV}{extra}\n"));
        assert!(
            matches!(e, BhavcopyError::BadRow { line: 5, .. }),
            "{extra:?}: {e:?}"
        );
    }
    for empty in ["", "\u{feff}", "\n\n"] {
        let e = refusal(empty);
        assert!(matches!(e, BhavcopyError::NoRows), "{empty:?}: {e:?}");
    }
}

#[test]
fn bhavcopy_refuses_duplicate_key_with_different_prices() {
    let alpha = CSV.lines().nth(1).unwrap();
    let repriced = alpha.replacen(",104.25,", ",101.00,", 1);
    assert_ne!(repriced, alpha, "test bug");
    // Quoting the symbol does not make it another symbol.
    let quoted = repriced.replacen(",ALPHA,", ",\"ALPHA\",", 1);
    assert_ne!(quoted, repriced, "test bug");
    for again in [repriced, quoted] {
        let e = refusal(&format!("{CSV}{again}\n"));
        assert!(
            matches!(e, BhavcopyError::DuplicateRow { line: 5, .. }),
            "{again}: {e:?}"
        );
    }
}

#[test]
fn bhavcopy_refuses_price_it_would_reinterpret_or_round_ac113() {
    // Lenient decimal parsing would read the first as 104.25 and round the second.
    for value in ["1_04.25", "104.2500000000000000000000000000001"] {
        let e = refusal(&kit::with_cell(2, "ClsPric", value));
        assert_bad_row(&e, 2, "ClsPric");
    }
}

#[test]
fn bhavcopy_refuses_any_number_not_written_plainly_ac113() {
    for (column, value) in [
        ("OpnPric", "1_00.00"),
        ("HghPric", "1_05.50"),
        ("LwPric", "9_9.05"),
        ("HghPric", "105.5000000000000000000000000000001"),
        ("ClsPric", "1.0425e2"),
        ("ClsPric", "1.0425E2"),
        ("ClsPric", " 104.25"),
        ("ClsPric", "104.25 "),
        ("ClsPric", "\"1,04.25\""),
        ("ClsPric", "104.25.0"),
        ("TtlTradgVol", "12_345"),
        ("TtlTradgVol", "1.2345e4"),
        ("TtlTradgVol", "12345.0"),
        ("TtlTradgVol", " 12345"),
        ("TtlTradgVol", "12345 "),
        // u64::MAX + 1
        ("TtlTradgVol", "18446744073709551616"),
        ("ClsPric", "+104.25"),
        ("ClsPric", ".5"),
        ("ClsPric", "104."),
        ("TtlTradgVol", "+123"),
        ("TradDt", "2026-3-5"),
        ("TradDt", "2026-02-30"),
        ("TradDt", "20260305"),
        ("TradDt", "2026-03-05T00:00:00"),
    ] {
        let e = refusal(&kit::with_cell(2, column, value));
        assert_bad_row(&e, 2, column);
    }
    // Over-long price: only the digit-count rule refuses it (a tiny low breaks no range).
    let long = format!("0.{}1", "0".repeat(MAX_PRICE_DIGITS));
    let e = refusal(&kit::with_cell(2, "LwPric", &long));
    assert_bad_row(&e, 2, "LwPric");
    let csv = kit::with_cell(2, "TtlTradgVol", "18446744073709551615");
    let rows = parse_bhavcopy(csv.as_bytes(), file_date()).unwrap();
    assert_eq!(rows[0].volume, u64::MAX);
}

#[test]
fn bhavcopy_price_digit_cap_keeps_price_times_quantity_inside_decimal_sec_335_4() {
    // price < 10^cap and quantity <= u64::MAX (< 1.9e19) must stay under Decimal max (~7.9e28).
    const { assert!(MAX_PRICE_DIGITS <= 9, "price digit cap too high") };
    let at = format!("0.{}1", "0".repeat(MAX_PRICE_DIGITS - 2));
    parse_bhavcopy(kit::with_cell(2, "LwPric", &at).as_bytes(), file_date()).expect("at the cap");
    let over = format!("0.{}1", "0".repeat(MAX_PRICE_DIGITS - 1));
    let e = refusal(&kit::with_cell(2, "LwPric", &over));
    assert_bad_row(&e, 2, "LwPric");
}

#[test]
fn bhavcopy_refuses_file_over_byte_cap_ac513() {
    assert!(MAX_BYTES >= CSV.len() && MAX_BYTES <= 512 * 1024 * 1024);
    assert!((8..=28).contains(&MAX_PRICE_DIGITS));
    // Refused before the CSV reader runs: read as a header this would be an unknown column
    // echoing the file, so only a size check can give this error.
    let over = vec![b'Z'; MAX_BYTES + 1];
    let e = parse_bhavcopy(&over, file_date()).expect_err("over the byte cap");
    assert!(matches!(e, BhavcopyError::TooLarge), "{e:?}");
    assert_no_long_z_run(&e);
    assert_ascii(&e);
    // Exactly at the cap is not "too large": the reader runs and refuses the content instead.
    let at = vec![b'Z'; MAX_BYTES];
    let e = parse_bhavcopy(&at, file_date()).expect_err("garbage");
    assert!(!matches!(e, BhavcopyError::TooLarge), "{e:?}");
}

#[test]
fn bhavcopy_refuses_row_not_nse_cash_market_ac113() {
    for (column, value) in [
        ("Src", "BSE"),
        ("Src", "nse"),
        ("Sgmt", "FO"),
        ("Sgmt", "cm"),
    ] {
        let e = refusal(&kit::with_cell(3, column, value));
        assert_bad_row(&e, 3, column);
    }
    // One foreign row among good ones is enough: nothing is skipped.
    let e = refusal(&kit::with_cell(4, "Src", "BSE"));
    assert_bad_row(&e, 4, "Src");
}

#[test]
fn bhavcopy_refuses_empty_line_between_rows_ac113() {
    let mut lines: Vec<&str> = CSV.lines().collect();
    lines.insert(2, "");
    let csv = format!("{}\n", lines.join("\n"));
    let e = refusal(&csv);
    assert_bad_row(&e, 3, "row");
}
