//! The official NSE cash-market bhavcopy: parse one trading day's CSV.
//!
//! The whole typed file comes back or an error does; nothing is stored here. Prices are raw
//! (not adjusted for corporate actions). An error carries no cell value; the only file text is
//! an unknown column's name, escaped and cut short.

mod parse;

use chrono::NaiveDate;

pub use parse::{BhavRow, MAX_BYTES, MAX_FIELD_LEN, MAX_PRICE_DIGITS, MAX_ROWS, parse_bhavcopy};

/// Why a day's bhavcopy was refused. `line` counts file lines, header = 1.
#[derive(Debug, thiserror::Error)]
pub enum BhavcopyError {
    #[error("bhavcopy has an unknown column: {0}")]
    UnknownColumn(String),
    #[error("bhavcopy is missing the column {0}")]
    MissingColumn(&'static str),
    #[error("bhavcopy repeats the column {0}")]
    DuplicateColumn(&'static str),
    #[error("bhavcopy line {line} is dated {found}, not {asked}")]
    DateMismatch {
        line: u64,
        asked: NaiveDate,
        found: NaiveDate,
    },
    #[error("bhavcopy line {line} has a bad value in {column}")]
    BadRow { line: u64, column: &'static str },
    #[error("bhavcopy line {line} repeats a symbol and series")]
    DuplicateRow { line: u64 },
    #[error("bhavcopy line {line} has a field longer than {MAX_FIELD_LEN} bytes")]
    FieldTooLong { line: u64 },
    #[error("bhavcopy has more than {MAX_ROWS} rows")]
    TooManyRows,
    #[error("bhavcopy is larger than {MAX_BYTES} bytes")]
    TooLarge,
    #[error("bhavcopy has no rows")]
    NoRows,
}

#[cfg(test)]
#[path = "tests/parse.rs"]
mod parse_tests;
