//! Shared checks for text that is stored or shown later. Refused: control characters (newline and
//! tab included) and characters that can reorder or hide text (bidi and format controls,
//! zero-width, joiner, filler, annotation, variation selector and tag characters, soft hyphen and
//! line/paragraph separators). Names must also be printable ASCII.

/// Longest strategy id or symbol, in bytes.
pub const MAX_NAME_LEN: usize = 64;

/// Characters that can reorder or hide text: bidi and format controls, zero-width, joiner, filler,
/// annotation, variation selector and tag characters, soft hyphen and line/paragraph separators.
#[must_use]
pub fn is_hidden(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}')
        || matches!(
            c,
            '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{00AD}' | '\u{180E}' | '\u{034F}'
        )
        || matches!(
            c,
            '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' | '\u{FFF9}'..='\u{FFFB}'
        )
        || matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{E0000}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}')
}

/// Symbols and strategy ids are printable ASCII only (NSE symbols are, e.g. `M&M`, `NIFTY 50`).
#[must_use]
pub fn name_ok(s: &str) -> bool {
    text_ok(s, MAX_NAME_LEN) && s.chars().all(|c| matches!(c, ' '..='~'))
}

/// Not blank, at most `max` bytes, and no control or hidden character; other Unicode is kept.
#[must_use]
pub fn text_ok(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(|c| c.is_control() || is_hidden(c))
}
