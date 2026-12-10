//! A scan's idea as stored (LIVE slice 0b): `RecommendationSnapshot` with the `IdeaId` it derives
//! from its own figures. A figure that cannot be known is `Field::Unknown` with a reason, never
//! zero, and a known one that is never zero is refused at or below zero. Exit levels are `stop`
//! and `target` only: every exit needs an approval (O7), so there is no auto-exit field. An id
//! cannot be made from text here: parsing is slice 0 (AC-08).

use chrono::{DateTime, SecondsFormat};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};

use crate::evidence::RunEvidence;

/// Longest strategy id or symbol, in bytes.
pub const MAX_NAME_LEN: usize = 64;
/// Longest why line, in bytes.
pub const MAX_WHY_LEN: usize = 500;
/// Most why lines.
pub const MAX_WHY_LINES: usize = 20;
/// Version tag hashed first; a new id layout gets a new tag.
const ID_TAG: &[u8] = b"bazaar-idea-v1";

/// A value, or why it cannot be known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field<T> {
    Known(T),
    Unknown(UnknownReason),
}

impl<T> Field<T> {
    /// The value, or `None` when Unknown.
    pub fn known(&self) -> Option<&T> {
        match self {
            Self::Known(v) => Some(v),
            Self::Unknown(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownReason {
    NoPrice,
    NoEntryZone,
    NoStop,
    NoTarget,
    NotSized,
    ChargesUnavailable,
    RiskUnavailable,
    RegimeUnavailable,
    NoEvidence,
}

/// Direction of the entry order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Buy,
    Sell,
}

/// Market trend at scan time (an unsettled trend is `Field::Unknown`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Regime {
    Up,
    Down,
    Range,
    Mixed,
}

/// The scan's figures for one idea. Money is `Decimal` (rupees); `qty` is shares.
/// `qty`, `charges` and `risk_inr` are for display and the id only: the `DecisionGate` re-derives
/// qty and rupee risk from fresh prices and never trusts these (G02).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotInput {
    pub strategy_id: String,
    pub instrument_token: u64,
    pub symbol: String,
    pub side: Side,
    pub entry: Field<Decimal>,
    /// (low, high) of the entry zone.
    pub zone: Field<(Decimal, Decimal)>,
    pub stop: Field<Decimal>,
    pub target: Field<Decimal>,
    pub qty: Field<u32>,
    pub charges: Field<Decimal>,
    pub risk_inr: Field<Decimal>,
    pub regime: Field<Regime>,
    pub why: Vec<String>,
    /// The scan's decision time; hashed as RFC 3339 at +05:30, sub-seconds kept.
    pub as_of: DateTime<Tz>,
    pub evidence: Field<RunEvidence>,
    /// `[scanner] min_trades_evidence`: own trades below it are low evidence.
    pub min_trades_evidence: u32,
}

/// A checked idea. Fields are private and the id is derived, never supplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecommendationSnapshot {
    idea_id: IdeaId,
    input: SnapshotInput,
}

/// Why a snapshot was refused. The value is never echoed: it may be hostile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SnapshotError {
    /// A symbol or strategy id must also be printable ASCII.
    #[error("{field} is blank, too long, has a hidden character or is a non-ASCII name")]
    BadText { field: &'static str },
    /// A known figure that can never be zero is at or below zero (charges: below zero), or a
    /// zone's low is above its high.
    #[error("{field} is zero, negative or out of order")]
    NonPositive { field: &'static str },
    #[error("idea_id does not match the snapshot's figures")]
    IdeaIdMismatch,
}

/// Characters that can reorder or hide text: bidi and format controls, zero-width, joiner, filler,
/// annotation, variation selector and tag characters, soft hyphen and line/paragraph separators.
fn is_hidden(c: char) -> bool {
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
fn name_ok(s: &str) -> bool {
    text_ok(s, MAX_NAME_LEN) && s.chars().all(|c| matches!(c, ' '..='~'))
}

fn text_ok(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(|c| c.is_control() || is_hidden(c))
}

/// The first text field that is blank, too long or has a control or hidden character.
fn bad_text(i: &SnapshotInput) -> Option<&'static str> {
    if !name_ok(&i.strategy_id) {
        return Some("strategy_id");
    }
    if !name_ok(&i.symbol) {
        return Some("symbol");
    }
    let why = &i.why;
    let why_ok = !why.is_empty()
        && why.len() <= MAX_WHY_LINES
        && why.iter().all(|w| text_ok(w, MAX_WHY_LEN));
    (!why_ok).then_some("why")
}

/// The first known figure out of range: entry, stop, target, risk and zone bounds must be above
/// zero (zone low at most high), qty at least 1, charges not negative. Unknown is never refused.
fn bad_figure(i: &SnapshotInput) -> Option<&'static str> {
    let above_zero = |f: &Field<Decimal>| f.known().is_none_or(|d| *d > Decimal::ZERO);
    let money = [
        ("entry", &i.entry),
        ("stop", &i.stop),
        ("target", &i.target),
        ("risk_inr", &i.risk_inr),
    ];
    if let Some((field, _)) = money.into_iter().find(|(_, f)| !above_zero(f)) {
        return Some(field);
    }
    let zone_ok = i
        .zone
        .known()
        .is_none_or(|(low, high)| *low > Decimal::ZERO && low <= high);
    if !zone_ok {
        return Some("zone");
    }
    if i.qty.known().is_some_and(|q| *q == 0) {
        return Some("qty");
    }
    i.charges
        .known()
        .is_some_and(|c| *c < Decimal::ZERO)
        .then_some("charges")
}

impl RecommendationSnapshot {
    /// # Errors
    /// `BadText` naming the first bad text field (an empty why list is refused too), then
    /// `NonPositive` naming the first known figure out of range.
    pub fn new(input: SnapshotInput) -> Result<Self, SnapshotError> {
        if let Some(field) = bad_text(&input) {
            return Err(SnapshotError::BadText { field });
        }
        if let Some(field) = bad_figure(&input) {
            return Err(SnapshotError::NonPositive { field });
        }
        Ok(Self {
            idea_id: idea_id_of(&input),
            input,
        })
    }

    /// Rebuild a stored row: every check of `new` runs, then its id must be the one its figures
    /// give.
    ///
    /// # Errors
    /// As `new`, or `IdeaIdMismatch`.
    pub fn from_stored(id: &IdeaId, input: SnapshotInput) -> Result<Self, SnapshotError> {
        let snapshot = Self::new(input)?;
        (snapshot.idea_id == *id)
            .then_some(snapshot)
            .ok_or(SnapshotError::IdeaIdMismatch)
    }

    /// No evidence, fewer own trades than `min_trades_evidence`, or a threshold of 0 (which
    /// config refuses; here it fails closed, so every own n is low). The pooled part never
    /// clears it.
    #[must_use]
    pub fn low_evidence(&self) -> bool {
        let min = self.input.min_trades_evidence;
        self.input
            .evidence
            .known()
            .is_none_or(|e| min == 0 || e.own_trades() < min)
    }

    #[must_use]
    pub fn idea_id(&self) -> &IdeaId {
        &self.idea_id
    }
    #[must_use]
    pub fn strategy_id(&self) -> &str {
        &self.input.strategy_id
    }
    #[must_use]
    pub fn symbol(&self) -> &str {
        &self.input.symbol
    }
    #[must_use]
    pub fn why(&self) -> &[String] {
        &self.input.why
    }

    getters!(input; instrument_token: u64, side: Side, as_of: DateTime<Tz>, min_trades_evidence: u32);
    getters!(input; ref entry: Field<Decimal>, zone: Field<(Decimal, Decimal)>, stop: Field<Decimal>,
        target: Field<Decimal>, qty: Field<u32>, charges: Field<Decimal>, risk_inr: Field<Decimal>,
        regime: Field<Regime>, evidence: Field<RunEvidence>);
}

/// SHA-256 of the tag, then each part as a 4-byte big-endian length plus UTF-8. Parts that can
/// be Unknown (entry, stop, target, qty) are one 0x00 byte, or 0x01 and the part. Private: an id
/// is reached only through `new` / `from_stored`, which check the text first.
fn idea_id_of(i: &SnapshotInput) -> IdeaId {
    fn part(h: &mut Sha256, text: &str) {
        // Every part is capped (names) or short (numbers, time): far below u32::MAX bytes.
        h.update(u32::try_from(text.len()).unwrap_or(u32::MAX).to_be_bytes());
        h.update(text.as_bytes());
    }
    fn maybe(h: &mut Sha256, text: Option<String>) {
        match text {
            None => h.update([0u8]),
            Some(t) => {
                h.update([1u8]);
                part(h, &t);
            }
        }
    }
    let side = match i.side {
        Side::Buy => "BUY",
        Side::Sell => "SELL",
    };
    let as_of = i
        .as_of
        .with_timezone(&Kolkata)
        .to_rfc3339_opts(SecondsFormat::AutoSi, false);
    let mut h = Sha256::new();
    h.update(ID_TAG);
    let token = i.instrument_token.to_string();
    for text in [i.strategy_id.as_str(), &token, &i.symbol, side] {
        part(&mut h, text);
    }
    for money in [&i.entry, &i.stop, &i.target] {
        maybe(&mut h, money.known().map(|d| d.normalize().to_string()));
    }
    maybe(&mut h, i.qty.known().map(u32::to_string));
    part(&mut h, &as_of);
    // Two lowercase hex digits per byte (every nibble is < 16, so `from_digit` never drops one).
    let nibbles = h.finalize().into_iter().flat_map(|b| [b >> 4, b & 0x0f]);
    IdeaId(
        nibbles
            .filter_map(|n| char::from_digit(u32::from(n), 16))
            .collect(),
    )
}

/// An idea id: 64 lowercase hex characters, made only by `RecommendationSnapshot::new`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IdeaId(String);

impl IdeaId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
