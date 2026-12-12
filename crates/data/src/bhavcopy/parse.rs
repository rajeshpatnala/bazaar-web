//! Strict parse of the CSV. Any doubt refuses the whole file; no row is skipped.

use std::collections::HashSet;
use std::io::{Cursor, Read};

use chrono::NaiveDate;
use rust_decimal::Decimal;

use super::BhavcopyError;

/// Most data rows one file may hold.
pub const MAX_ROWS: usize = 50_000;
/// Most bytes one file may hold (a real day is a few MB); checked before the reader runs.
pub const MAX_BYTES: usize = 64 << 20;
/// Most digits in one price (dot not counted). 9 keeps price times any u64 quantity
/// under Decimal max (about 7.9e28), so a later multiply cannot panic.
pub const MAX_PRICE_DIGITS: usize = 9;
/// Most bytes the one unzipped entry may hold, counted as inflated, never as declared.
pub const MAX_UNZIPPED_BYTES: u64 = 64 << 20;
/// Most bytes one field may hold.
pub const MAX_FIELD_LEN: usize = 256;

/// The NSE `UDiFF` cash-market header, in any order. Unverified against a real file until O13.
const COLUMNS: [&str; 34] = [
    "TradDt",
    "BizDt",
    "Sgmt",
    "Src",
    "FinInstrmTp",
    "FinInstrmId",
    "ISIN",
    "TckrSymb",
    "SctySrs",
    "XpryDt",
    "FininstrmActlXpryDt",
    "StrkPric",
    "OptnTp",
    "FinInstrmNm",
    "OpnPric",
    "HghPric",
    "LwPric",
    "ClsPric",
    "LastPric",
    "PrvsClsgPric",
    "UndrlygPric",
    "SttlmPric",
    "OpnIntrst",
    "ChngInOpnIntrst",
    "TtlTradgVol",
    "TtlTrfVal",
    "TtlNbOfTxsExctd",
    "SsnId",
    "NewBrdLotQty",
    "Rmks",
    "Rsvd1",
    "Rsvd2",
    "Rsvd3",
    "Rsvd4",
];

/// One security's day, unadjusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BhavRow {
    pub symbol: String,
    pub series: String,
    pub date: NaiveDate,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume: u64,
}

/// Every row of the file, all dated `asked`. A file over `MAX_BYTES` is refused unread.
pub fn parse_bhavcopy(csv: &[u8], asked: NaiveDate) -> Result<Vec<BhavRow>, BhavcopyError> {
    if csv.len() > MAX_BYTES {
        return Err(BhavcopyError::TooLarge);
    }
    let mut records = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(csv.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(csv))
        .into_byte_records();
    // Reading from memory with `flexible` and byte records has no error of its own.
    let unreadable = |_| BhavcopyError::BadRow {
        line: 0,
        column: "row",
    };
    let header = records
        .next()
        .ok_or(BhavcopyError::NoRows)?
        .map_err(unreadable)?;
    let at = column_positions(&header)?;
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    if let Some(line) = empty_line_before_end(csv) {
        return Err(BhavcopyError::BadRow {
            line,
            column: "row",
        });
    }
    for record in records {
        let record = record.map_err(unreadable)?;
        let line = record.position().map_or(0, csv::Position::line);
        if rows.len() == MAX_ROWS {
            return Err(BhavcopyError::TooManyRows);
        }
        let row = parse_row(&record, &at, line, asked)?;
        if !seen.insert((row.symbol.clone(), row.series.clone())) {
            return Err(BhavcopyError::DuplicateRow { line });
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(BhavcopyError::NoRows);
    }
    Ok(rows)
}

/// The csv reader drops empty lines silently, so they are found in the bytes: the line number of
/// the first empty line that is followed by more text (blank lines at the very end are ignored).
fn empty_line_before_end(csv: &[u8]) -> Option<u64> {
    let csv = csv.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(csv);
    let end = csv.iter().rposition(|b| !matches!(b, b'\n' | b'\r'))? + 1;
    let body = &csv[..end];
    let at = (0..body.len()).find(|&i| {
        let rest = &body[i + 1..];
        body[i] == b'\n' && (rest.starts_with(b"\n") || rest.starts_with(b"\r\n"))
    })?;
    // The slice ends in a newline, so the pieces are the lines before it plus the empty one.
    u64::try_from(body[..=at].split(|b| *b == b'\n').count()).ok()
}

/// Where each of [`COLUMNS`] sits: all of them, once each, and nothing else.
fn column_positions(header: &csv::ByteRecord) -> Result<[usize; 34], BhavcopyError> {
    let mut found = [None; 34];
    for (position, name) in header.iter().enumerate() {
        let Some(i) = COLUMNS.iter().position(|c| c.as_bytes() == name) else {
            let shown = String::from_utf8_lossy(name);
            return Err(BhavcopyError::UnknownColumn(
                shown.escape_default().take(64).collect(),
            ));
        };
        if found[i].replace(position).is_some() {
            return Err(BhavcopyError::DuplicateColumn(COLUMNS[i]));
        }
    }
    let mut at = [0; 34];
    for ((slot, position), name) in at.iter_mut().zip(found).zip(COLUMNS) {
        *slot = position.ok_or(BhavcopyError::MissingColumn(name))?;
    }
    Ok(at)
}

/// ASCII digits with at most one dot, a digit on both sides of it, at most `MAX_PRICE_DIGITS` digits.
fn plain_price(s: &str) -> bool {
    let (whole, frac) = s.split_once('.').map_or((s, None), |(w, f)| (w, Some(f)));
    let digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    !whole.is_empty()
        && digits(whole)
        && frac.is_none_or(|f| !f.is_empty() && digits(f))
        && s.len() - usize::from(frac.is_some()) <= MAX_PRICE_DIGITS
}

fn parse_row(
    record: &csv::ByteRecord,
    at: &[usize; 34],
    line: u64,
    asked: NaiveDate,
) -> Result<BhavRow, BhavcopyError> {
    let bad = |column| BhavcopyError::BadRow { line, column };
    if record.iter().any(|f| f.len() > MAX_FIELD_LEN) {
        return Err(BhavcopyError::FieldTooLong { line });
    }
    if record.len() != COLUMNS.len() {
        return Err(bad("row"));
    }
    // Every field, used or not: UTF-8 with no control characters (so no embedded newline).
    let mut fields = [""; 34];
    for ((field, position), name) in fields.iter_mut().zip(at).zip(COLUMNS) {
        *field = record
            .get(*position)
            .and_then(|b| std::str::from_utf8(b).ok())
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or_else(|| bad(name))?;
    }
    let get = |name| {
        COLUMNS
            .iter()
            .zip(fields)
            .find_map(|(c, f)| (*c == name).then_some(f))
            .unwrap_or_default()
    };
    // Printable ASCII with no space, so a padded or look-alike name cannot pass as a second one.
    let text = |name| {
        Some(get(name))
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()))
            .map(str::to_owned)
            .ok_or_else(|| bad(name))
    };
    // Bytes are checked before parsing, so no sign, underscore, exponent or rounding is read in.
    let price = |name| {
        Some(get(name))
            .filter(|s| plain_price(s))
            .and_then(|s| Decimal::from_str_exact(s).ok())
            .filter(|p| *p > Decimal::ZERO)
            .ok_or_else(|| bad(name))
    };
    let volume = Some(get("TtlTradgVol"))
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| bad("TtlTradgVol"))?;
    // Every row is the NSE cash market, like the date.
    for (name, want) in [("Src", "NSE"), ("Sgmt", "CM")] {
        if get(name) != want {
            return Err(bad(name));
        }
    }
    let day = get("TradDt").as_bytes();
    let padded = day.len() == 10
        && day.iter().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    let date = padded
        .then(|| NaiveDate::parse_from_str(get("TradDt"), "%Y-%m-%d").ok())
        .flatten()
        .ok_or_else(|| bad("TradDt"))?;
    if date != asked {
        return Err(BhavcopyError::DateMismatch {
            line,
            asked,
            found: date,
        });
    }
    let row = BhavRow {
        symbol: text("TckrSymb")?,
        series: text("SctySrs")?,
        date,
        open: price("OpnPric")?,
        high: price("HghPric")?,
        low: price("LwPric")?,
        close: price("ClsPric")?,
        volume,
    };
    let range = row.low..=row.high;
    if row.low > row.high {
        return Err(bad("HghPric"));
    }
    if !range.contains(&row.open) {
        return Err(bad("OpnPric"));
    }
    if !range.contains(&row.close) {
        return Err(bad("ClsPric"));
    }
    Ok(row)
}

/// The one entry of the archive, read into memory and never written anywhere. The entry must be
/// named exactly `entry_name`; its real inflated size is counted, not the size it declares.
pub fn unzip_bhavcopy(zip: &[u8], entry_name: &str) -> Result<Vec<u8>, BhavcopyError> {
    let bad = |reason| BhavcopyError::BadZip { reason };
    let mut archive =
        zip::ZipArchive::new(Cursor::new(zip)).map_err(|_| bad("not a readable zip"))?;
    // Our own scan of the end record comes first: it refuses a directory the end record lies about.
    let (records, dir_start) = central_records(zip)?;
    // The library skips an end marker that fails its own checks and uses an earlier one, so the
    // end record it settled on must be plain: no comment, no bytes before the archive.
    if !archive.comment().is_empty() || archive.offset() != 0 {
        return Err(bad("an archive comment or bytes before the archive"));
    }
    // The library folds duplicate names into one entry, so count the raw central-directory
    // records too: exactly one, and the two counts must agree.
    if archive.is_empty() {
        return Err(bad("no entries"));
    }
    if archive.len() != 1 {
        return Err(BhavcopyError::TooManyEntries { max: 1 });
    }
    if records != 1 {
        return Err(BhavcopyError::TooManyEntries { max: 1 });
    }
    // The library and this scan must have found the same directory.
    if u64::try_from(dir_start).ok() != Some(archive.central_directory_start()) {
        return Err(bad("the library and the scan disagree on the directory"));
    }
    let entry = archive
        .by_index(0)
        .map_err(|_| bad("the entry cannot be opened"))?;
    // Exact match on the raw name: a path, a backslash or a NUL can never equal a plain file name.
    if entry.name_raw() != entry_name.as_bytes() || !plain_name(entry_name) {
        return Err(BhavcopyError::BadEntryName {
            reason: "the entry is not the expected file name",
        });
    }
    let too_large = BhavcopyError::UncompressedTooLarge {
        max: MAX_UNZIPPED_BYTES,
    };
    if entry.size() > MAX_UNZIPPED_BYTES {
        return Err(too_large);
    }
    let mut out = Vec::new();
    entry
        .take(MAX_UNZIPPED_BYTES.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| {
            // The zip library stops at the size the entry declares; more real bytes than that
            // is a forged or bomb entry (a bad checksum has another message). This text match
            // relies on the zip =9.9.0 pin: re-run the bomb tests on any bump.
            if e.to_string().contains("larger than its declared") {
                BhavcopyError::UncompressedTooLarge {
                    max: MAX_UNZIPPED_BYTES,
                }
            } else {
                bad("the entry is damaged")
            }
        })?;
    if u64::try_from(out.len()).map_or(true, |n| n > MAX_UNZIPPED_BYTES) {
        return Err(too_large);
    }
    Ok(out)
}

/// Central-directory records of a zip: the end-of-archive total. The end record must be the very
/// last 22 bytes (no comment, no trailing bytes) and the directory must end exactly where it
/// starts; otherwise a second record could hide behind a fake end marker.
fn central_records(zip: &[u8]) -> Result<(usize, usize), BhavcopyError> {
    let bad = |reason| BhavcopyError::BadZip { reason };
    let eocd = zip
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .ok_or(bad("no end record"))?;
    let field = |from: usize, len: usize| zip.get(eocd + from..eocd + from + len);
    let u16_at = |from| field(from, 2).and_then(|b| Some(u16::from_le_bytes(b.try_into().ok()?)));
    let u32_at = |from| field(from, 4).and_then(|b| Some(u32::from_le_bytes(b.try_into().ok()?)));
    let (Some(total), Some(size), Some(start), Some(comment)) =
        (u16_at(10), u32_at(12), u32_at(16), u16_at(20))
    else {
        return Err(bad("the end record is cut short"));
    };
    let start = usize::try_from(start).map_err(|_| bad("bad directory offset"))?;
    let size = usize::try_from(size).map_err(|_| bad("bad directory size"))?;
    // Count first: a directory holding more records than the end record admits is the
    // entry-count refusal, however the end record was dressed up.
    let dir = zip.get(start..eocd).ok_or(bad("bad directory offset"))?;
    let headers = dir.windows(4).filter(|w| *w == b"PK\x01\x02").count();
    if headers != usize::from(total) {
        return Err(BhavcopyError::TooManyEntries { max: 1 });
    }
    if comment != 0 || eocd + 22 != zip.len() {
        return Err(bad("an archive comment or trailing bytes"));
    }
    if start.checked_add(size) != Some(eocd) {
        return Err(bad("the directory does not end at the end record"));
    }
    Ok((headers, start))
}

fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}
