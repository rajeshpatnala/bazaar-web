//! Domain error enum shared by the pure domain types.

use thiserror::Error;

/// Violations of domain invariants (money, prices, quantities, sessions).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    /// Tick size was zero or negative.
    #[error("tick size must be positive")]
    InvalidTick,
    /// Lot size was zero.
    #[error("lot size must be positive")]
    InvalidLotSize,
    /// A derivative had no expiry, or a non-derivative carried one.
    #[error("expiry missing or not applicable")]
    InvalidExpiry,
    /// An option had no positive strike, or a non-option carried one.
    #[error("strike missing, not positive, or not applicable")]
    InvalidStrike,
    /// A text field of an instrument held a control or hidden character.
    #[error("control character in {field}")]
    ControlCharacter { field: &'static str },
    /// A price was negative.
    #[error("negative price")]
    NegativePrice,
    /// A quantity was negative.
    #[error("negative quantity or price")]
    NegativeQuantity,
    /// A timestamp fell outside the trading session.
    #[error("outside trading session")]
    OutsideSession,
    /// A decimal string could not be parsed.
    #[error("invalid decimal amount: {0}")]
    InvalidAmount(String),
    /// A candle broke an invariant (`high >= low`, open/close inside the range).
    #[error("invalid candle: {0}")]
    InvalidCandle(&'static str),
    /// Arithmetic overflowed.
    #[error("arithmetic overflow")]
    Overflow,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_stable() {
        assert_eq!(
            DomainError::InvalidTick.to_string(),
            "tick size must be positive"
        );
        assert_eq!(
            DomainError::InvalidAmount("x".into()).to_string(),
            "invalid decimal amount: x"
        );
        assert_eq!(DomainError::Overflow.to_string(), "arithmetic overflow");
    }
}
