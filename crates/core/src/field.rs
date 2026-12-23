//! `Field<T>`: a value, or the reason it cannot be known (never a zero stand-in).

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
