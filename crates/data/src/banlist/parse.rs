//! Strict reader for the ban list file: a header naming the trade date, then `number,SYMBOL`
//! rows. Anything else is refused; no error carries a cell value.

use std::collections::HashSet;

use chrono::NaiveDate;

use super::BanListError;

/// Most rows a list may have.
pub const MAX_ROWS: usize = 1000;
/// Longest field in bytes.
pub const MAX_FIELD_LEN: usize = 32;

const HEADER_PREFIX: &str = "Securities in Ban For the Trade Date ";

/// One trade date's list: trimmed upper-case symbols in file order. Empty is a valid list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BanListFile {
    pub trade_date: NaiveDate,
    pub symbols: Vec<String>,
}

/// The header's date: `DD-MON-YYYY` with an upper-case month, then `:`.
fn header_date(line: &str) -> Option<NaiveDate> {
    let text = line.strip_prefix(HEADER_PREFIX)?.strip_suffix(':')?;
    let date = NaiveDate::parse_from_str(text, "%d-%b-%Y").ok()?;
    // Only the exact shape: the parser above also takes "5-MAR" and "05-MARCH".
    let exact = date.format("%d-%b-%Y").to_string().to_ascii_uppercase();
    (text == exact).then_some(date)
}

/// The list in `body` for exactly `asked`, or the first rule it breaks.
pub fn parse_banlist(body: &[u8], asked: NaiveDate) -> Result<BanListFile, BanListError> {
    let text = std::str::from_utf8(body).map_err(|e| {
        let before = body.get(..e.valid_up_to()).unwrap_or_default();
        let lines = before.split(|&b| b == b'\n').count();
        let line = u64::try_from(lines).unwrap_or(u64::MAX);
        if line == 1 {
            BanListError::BadHeader { line }
        } else {
            BanListError::BadSymbol { line }
        }
    })?;
    if text.trim().is_empty() {
        return Err(BanListError::EmptyBody);
    }
    let mut lines = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
    let found = lines
        .next()
        .and_then(header_date)
        .ok_or(BanListError::BadHeader { line: 1 })?;
    if found != asked {
        return Err(BanListError::DateMismatch { asked, found });
    }
    // A cut exactly after a full row cannot be seen; a cut inside a row or the header can.
    if body.last() != Some(&b'\n') {
        let count = text.split('\n').count();
        return Err(BanListError::Truncated {
            line: u64::try_from(count).unwrap_or(u64::MAX),
        });
    }
    // Bounded: one past the row limit (and the empty tail) is enough to refuse.
    let mut rows: Vec<&str> = lines.take(MAX_ROWS + 2).collect();
    if rows.last() == Some(&"") {
        rows.pop();
    }
    if rows.len() > MAX_ROWS {
        return Err(BanListError::TooManyRows);
    }
    let mut symbols = Vec::with_capacity(rows.len());
    let mut seen = HashSet::new();
    for (i, row) in rows.iter().enumerate() {
        let line = u64::try_from(i).unwrap_or(0).saturating_add(2);
        let fields: Vec<&str> = row.splitn(4, ',').collect();
        // Spaces are the only padding; "+1", "01" and tabs are not the known shape.
        let number = fields.first().map(|f| f.trim_matches(' '));
        if number != Some((i + 1).to_string().as_str()) {
            return Err(BanListError::BadRowNumber { line });
        }
        if fields.iter().any(|f| f.len() > MAX_FIELD_LEN) {
            return Err(BanListError::FieldTooLong { line });
        }
        let [_, cell] = fields[..] else {
            return Err(BanListError::BadSymbol { line });
        };
        let symbol = cell.trim_matches(' ').to_ascii_uppercase();
        let plain =
            |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'&' | b'-');
        if symbol.is_empty() || !symbol.bytes().all(plain) {
            return Err(BanListError::BadSymbol { line });
        }
        if !seen.insert(symbol.clone()) {
            return Err(BanListError::DuplicateSymbol { line });
        }
        symbols.push(symbol);
    }
    Ok(BanListFile {
        trade_date: found,
        symbols,
    })
}
