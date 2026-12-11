//! Helpers for the bhavcopy parse tests (`tests/bhavcopy_parse.rs`): the synthetic CSV and column edits.

use chrono::NaiveDate;

pub const CSV: &str = include_str!("../../../../fixtures/bhavcopy/nse_cm_20260305.csv");

pub fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

/// The date every row of [`CSV`] carries.
pub fn file_date() -> NaiveDate {
    day(2026, 3, 5)
}

fn table(csv: &str) -> Vec<Vec<String>> {
    csv.lines()
        .map(|l| l.split(',').map(str::to_owned).collect())
        .collect()
}

fn text(t: &[Vec<String>]) -> String {
    t.iter().map(|r| r.join(",") + "\n").collect()
}

fn col(t: &[Vec<String>], name: &str) -> usize {
    t[0].iter()
        .position(|c| c == name)
        .expect("test bug: column")
}

/// [`CSV`] with one cell replaced. `line` is the file line, header = 1.
pub fn with_cell(line: usize, column: &str, value: &str) -> String {
    let mut t = table(CSV);
    let i = col(&t, column);
    value.clone_into(&mut t[line - 1][i]);
    text(&t)
}

pub fn without_column(column: &str) -> String {
    let mut t = table(CSV);
    let i = col(&t, column);
    for r in &mut t {
        r.remove(i);
    }
    text(&t)
}

/// [`CSV`] with its columns in reverse order.
pub fn reversed_columns() -> String {
    let mut t = table(CSV);
    for r in &mut t {
        r.reverse();
    }
    text(&t)
}

/// A header and `count` valid rows with distinct symbols.
pub fn with_rows(count: usize) -> String {
    let t = table(CSV);
    let (symbol, mut row) = (col(&t, "TckrSymb"), t[1].clone());
    let mut out = text(&t[..1]);
    for n in 0..count {
        row[symbol] = format!("S{n}");
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

pub fn with_extra_column(name: &str) -> String {
    let mut t = table(CSV);
    for (n, r) in t.iter_mut().enumerate() {
        r.push(if n == 0 { name } else { "1" }.to_owned());
    }
    text(&t)
}
