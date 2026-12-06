//! As-of lookup of an instrument's lot and tick (F9E slice 13a).
//!
//! A backtest must size and snap prices with the lot and tick that applied on each bar's date,
//! never today's. `InstrumentHistory` holds one symbol's dated snapshots; `as_of(T)` returns the
//! latest snapshot dated at or before `T`, or a typed error naming the symbol, `T` and the
//! first snapshot date. There is no fallback to a later row.

use bazaar_core::instrument::Instrument;
use bazaar_core::ports::InstrumentSnapshot;
use chrono::NaiveDate;

use crate::types::BacktestError;

/// One symbol's snapshots, sorted by date, unique per date, all the same token, exchange, symbol.
#[derive(Debug, Clone)]
pub struct InstrumentHistory {
    snaps: Vec<InstrumentSnapshot>,
}

impl InstrumentHistory {
    /// Build from snapshots in any order. Refuses an empty list, a repeated date, or rows that
    /// disagree on instrument token, exchange or symbol (error names the offending date).
    pub fn new(mut snaps: Vec<InstrumentSnapshot>) -> Result<Self, BacktestError> {
        snaps.sort_by_key(|s| s.fetched_on);
        let Some(first) = snaps.first() else {
            return Err(BacktestError::Invalid(
                "instrument history needs at least one snapshot".to_owned(),
            ));
        };
        let base = first.instrument.clone();
        let mut prev: Option<NaiveDate> = None;
        for s in &snaps {
            let on = s.fetched_on;
            let i = &s.instrument;
            let reason = if prev == Some(on) {
                Some("two snapshots on one date")
            } else if i.instrument_token != base.instrument_token {
                Some("instrument token differs")
            } else if i.exchange != base.exchange {
                Some("exchange differs")
            } else if i.tradingsymbol != base.tradingsymbol {
                Some("symbol differs")
            } else {
                None
            };
            if let Some(r) = reason {
                return Err(BacktestError::InconsistentSnapshots {
                    on,
                    reason: r.to_owned(),
                });
            }
            prev = Some(on);
        }
        Ok(Self { snaps })
    }

    /// The instrument row in force on `t`: the latest snapshot dated at or before `t`.
    pub fn as_of(&self, t: NaiveDate) -> Result<&Instrument, BacktestError> {
        let n = self.snaps.partition_point(|s| s.fetched_on <= t);
        match n.checked_sub(1).and_then(|i| self.snaps.get(i)) {
            Some(s) => Ok(&s.instrument),
            None => Err(BacktestError::NoInstrumentSnapshot {
                symbol: self
                    .snaps
                    .first()
                    .map(|s| s.instrument.tradingsymbol.clone())
                    .unwrap_or_default(),
                on: t,
                first: self.snaps.first().map(|s| s.fetched_on),
            }),
        }
    }
}

#[cfg(test)]
mod tests;
