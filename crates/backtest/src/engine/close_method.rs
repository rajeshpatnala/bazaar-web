//! The closing-price method break inside a run (AC-123): a daily series that spans the date a
//! closing-auction row starts changes how its close is set. The run shows it, never hides it.

use bazaar_core::calendar::{ClosingMethod, closing_method};
use bazaar_core::candle::Interval;
use chrono::NaiveDate;

use super::RunSpec;
use crate::fill::trade_date;

/// A symbol whose bars switch from the pre-auction close to the auction close inside the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseMethodChange {
    pub symbol: String,
    /// The first bar date read as `Auction` after a bar read as `PreAuction`.
    pub first_auction_date: NaiveDate,
}

/// The break in `spec.bars`, if any. Only daily bars are labelled; the kind is `spec.kind`.
pub(super) fn changes(spec: &RunSpec<'_>) -> Vec<CloseMethodChange> {
    let mut seen_pre = false;
    for bar in spec.bars.iter().filter(|b| b.interval() == Interval::Day) {
        let day = trade_date(bar.close_time());
        match closing_method(day, spec.kind, spec.calendar) {
            ClosingMethod::PreAuction => seen_pre = true,
            ClosingMethod::Auction if seen_pre => {
                return vec![CloseMethodChange {
                    symbol: spec.history.identity().symbol.clone(),
                    first_auction_date: day,
                }];
            }
            ClosingMethod::Auction => return Vec::new(),
        }
    }
    Vec::new()
}
