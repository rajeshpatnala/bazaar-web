//! Helpers for the bhavcopy parse tests (`tests/bhavcopy_parse.rs`): the synthetic CSV and column edits.

use chrono::NaiveDate;

/// The one entry name a real archive carries.
pub const ENTRY: &str = "BhavCopy_NSE_CM_0_0_0_20260305_F_0000.csv";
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

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, b| {
        (0..8).fold(c ^ u32::from(*b), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1))
        })
    })
}

pub struct Member<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
    /// Written as the uncompressed size in both headers (a forged value for bomb tests).
    pub declared: Option<u32>,
    /// Method 8 (deflate) built from uncompressed blocks, instead of method 0.
    pub deflate: bool,
}

impl<'a> Member<'a> {
    pub fn stored(name: &'a str, data: &'a [u8]) -> Self {
        Self {
            name,
            data,
            declared: None,
            deflate: false,
        }
    }
}

fn deflate_blocks(data: &[u8]) -> Vec<u8> {
    let chunks: Vec<&[u8]> = data.chunks(0xFFFF).collect();
    let mut out = Vec::new();
    for (i, c) in chunks.iter().enumerate() {
        let len = u16::try_from(c.len()).unwrap();
        out.push(u8::from(i + 1 == chunks.len()));
        out.extend(len.to_le_bytes());
        out.extend((!len).to_le_bytes());
        out.extend_from_slice(c);
    }
    out
}

fn le16(out: &mut Vec<u8>, v: &[u16]) {
    out.extend(v.iter().flat_map(|x| x.to_le_bytes()));
}

fn le32(out: &mut Vec<u8>, v: &[u32]) {
    out.extend(v.iter().flat_map(|x| x.to_le_bytes()));
}

pub fn zip(members: &[Member<'_>]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for m in members {
        let body = if m.deflate {
            deflate_blocks(m.data)
        } else {
            m.data.to_vec()
        };
        let method = if m.deflate { 8 } else { 0 };
        let size = u32::try_from(body.len()).unwrap();
        let plain = m.declared.unwrap_or(u32::try_from(m.data.len()).unwrap());
        let crc = crc32(m.data);
        let name_len = u16::try_from(m.name.len()).unwrap();
        let offset = u32::try_from(out.len()).unwrap();

        le32(&mut out, &[0x0403_4b50]);
        le16(&mut out, &[20, 0, method, 0, 0x21]);
        le32(&mut out, &[crc, size, plain]);
        le16(&mut out, &[name_len, 0]);
        out.extend_from_slice(m.name.as_bytes());
        out.extend_from_slice(&body);

        le32(&mut central, &[0x0201_4b50]);
        le16(&mut central, &[20, 20, 0, method, 0, 0x21]);
        le32(&mut central, &[crc, size, plain]);
        le16(&mut central, &[name_len, 0, 0, 0, 0]);
        le32(&mut central, &[0, offset]);
        central.extend_from_slice(m.name.as_bytes());
    }
    let count = u16::try_from(members.len()).unwrap();
    let start = u32::try_from(out.len()).unwrap();
    let len = u32::try_from(central.len()).unwrap();
    out.extend(central);
    le32(&mut out, &[0x0605_4b50]);
    le16(&mut out, &[0, 0, count, count]);
    le32(&mut out, &[len, start]);
    le16(&mut out, &[0]);
    out
}

/// A well-formed one-entry bhavcopy zip holding `csv`.
pub fn zipped(csv: &str) -> Vec<u8> {
    zip(&[Member::stored(ENTRY, csv.as_bytes())])
}
