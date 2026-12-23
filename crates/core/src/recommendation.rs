//! A scan's idea as stored (LIVE slice 0b): `RecommendationSnapshot` with the `IdeaId` it derives
//! from its own figures. A figure that cannot be known is `Field::Unknown` with a reason, never
//! zero, and a known one that is never zero is refused at or below zero. Exit levels are `stop`
//! and `target` only: every exit needs an approval (O7), so there is no auto-exit field.
//! Slice 0 adds the client's side: an id read from text only through `IdeaId::parse`, the
//! `ProposalRequest` (an idea id and an idempotency key, never a price, qty or stop) and the
//! `RecommendationSnapshotRepo` port.

use std::future::Future;

use chrono::{DateTime, SecondsFormat};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::decision_replay::{PutOutcome, ReplayError, check_key};
use crate::evidence::RunEvidence;
use crate::ports::RepoError;
use crate::text_guard::{name_ok, text_ok};

pub use crate::field::{Field, UnknownReason};
pub use crate::text_guard::MAX_NAME_LEN;

/// Longest why line, in bytes.
pub const MAX_WHY_LEN: usize = 500;
/// Most why lines.
pub const MAX_WHY_LINES: usize = 20;
/// Length of an idea id: lowercase hex SHA-256.
pub const IDEA_ID_LEN: usize = 64;
/// Version tag hashed first; a new id layout gets a new tag.
const ID_TAG: &[u8] = b"bazaar-idea-v1";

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

/// An idea id: `IDEA_ID_LEN` lowercase hex characters, derived by `RecommendationSnapshot::new`
/// or read from text through `parse` (decoding and `TryFrom` too).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct IdeaId(String);

/// Why text is not an idea id. The text is never echoed: it may be hostile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum IdeaIdError {
    #[error("idea_id is empty")]
    Empty,
    #[error("idea_id is shorter than {} characters", IDEA_ID_LEN)]
    TooShort,
    #[error("idea_id is longer than {} characters", IDEA_ID_LEN)]
    TooLong,
    #[error("idea_id must be lowercase hex")]
    NotHex,
}

/// Length first, then every byte `0-9a-f`; nothing is trimmed, and non-ASCII is `NotHex`.
fn check_idea_id(text: &str) -> Result<(), IdeaIdError> {
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    match text.len() {
        0 => Err(IdeaIdError::Empty),
        n if n < IDEA_ID_LEN => Err(IdeaIdError::TooShort),
        n if n > IDEA_ID_LEN => Err(IdeaIdError::TooLong),
        _ if !text.bytes().all(hex) => Err(IdeaIdError::NotHex),
        _ => Ok(()),
    }
}

impl IdeaId {
    /// # Errors
    /// The `IdeaIdError` naming the broken rule.
    pub fn parse(text: &str) -> Result<Self, IdeaIdError> {
        check_idea_id(text).map(|()| Self(text.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for IdeaId {
    type Error = IdeaIdError;
    fn try_from(text: String) -> Result<Self, IdeaIdError> {
        check_idea_id(&text).map(|()| Self(text))
    }
}

/// A client's idempotency key, under the approvals route's rule (`check_key`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    /// # Errors
    /// `ReplayError::InvalidKey`, which never carries the key.
    pub fn parse(text: &str) -> Result<Self, ReplayError> {
        check_key(text).map(|()| Self(text.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for IdempotencyKey {
    type Error = ReplayError;
    fn try_from(text: String) -> Result<Self, ReplayError> {
        check_key(&text).map(|()| Self(text))
    }
}

/// What a client sends to propose an idea: its id and an idempotency key, nothing else. Unknown
/// fields are refused, so a client price, qty or stop cannot ride along: those come from the
/// stored snapshot and a fresh quote.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalRequest {
    pub idea_id: IdeaId,
    pub idempotency_key: IdempotencyKey,
}

/// Storage port for idea snapshots, by idea id. First write wins; there is no update or delete.
/// `put`: a new id is `Stored`; the identical snapshot again is `AlreadyStored` and changes
/// nothing; the same id with other content is `RepoError::Conflict` and the first row stays.
/// `get`: an unknown id is `Ok(None)`. A store fault is `RepoError::Unavailable` and a row that
/// fails `RecommendationSnapshot::from_stored` is `RepoError::Corrupt`; neither is ever `None`.
pub trait RecommendationSnapshotRepo {
    fn put(
        &self,
        snapshot: &RecommendationSnapshot,
    ) -> impl Future<Output = Result<PutOutcome, RepoError>> + Send;

    fn get(
        &self,
        id: &IdeaId,
    ) -> impl Future<Output = Result<Option<RecommendationSnapshot>, RepoError>> + Send;
}
