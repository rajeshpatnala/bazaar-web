//! As-of lookup of an instrument's lot and tick (F9E slice 13a).
//!
//! A backtest must size and snap prices with the lot and tick that applied on each bar's date,
//! never today's. `InstrumentHistory` holds one symbol's dated snapshots; `as_of(T)` returns the
//! latest snapshot dated at or before `T`, or a typed error naming the symbol, `T` and the
//! first snapshot date. There is no fallback to a later row. The constructor refuses a row with a
//! zero lot or a non-positive tick, so a row handed out can always be sized and snapped with.

use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::InstrumentSnapshot;
use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::types::BacktestError;

/// One symbol's snapshots, sorted by date, unique per date, all the same token, exchange, symbol.
#[derive(Debug, Clone)]
pub struct InstrumentHistory {
    snaps: Vec<InstrumentSnapshot>,
    identity: Identity,
}

/// What does not change with the date. It deliberately has no lot or tick: those come only from
/// [`InstrumentHistory::as_of`].
#[derive(Debug, Clone)]
pub(crate) struct Identity {
    pub(crate) token: u64,
    pub(crate) symbol: String,
    pub(crate) exchange: Exchange,
    /// Of the earliest snapshot (rows are not compared on it; per-row refusal is F9E slice 15a).
    pub(crate) instrument_type: InstrumentType,
}

impl InstrumentHistory {
    /// Build from snapshots in any order. Refuses an empty list, a repeated date, rows that
    /// disagree on instrument token, exchange or symbol, a zero lot or a tick that is not
    /// positive (the error names the offending date).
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
            } else if i.lot_size == 0 {
                Some("lot size is zero")
            } else if i.tick_size <= Decimal::ZERO {
                Some("tick size is not positive")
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
        let identity = Identity {
            token: base.instrument_token,
            symbol: base.tradingsymbol,
            exchange: base.exchange,
            instrument_type: base.instrument_type,
        };
        Ok(Self { snaps, identity })
    }

    /// A history of one snapshot.
    ///
    /// # Errors
    /// As [`Self::new`].
    pub fn single(snap: InstrumentSnapshot) -> Result<Self, BacktestError> {
        Self::new(vec![snap])
    }

    pub(crate) const fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The instrument token every snapshot of this history shares (same for all dates).
    #[must_use]
    pub const fn token(&self) -> u64 {
        self.identity.token
    }

    /// The instrument row in force on `t`: the latest snapshot dated at or before `t`.
    pub fn as_of(&self, t: NaiveDate) -> Result<&Instrument, BacktestError> {
        self.snapshot_as_of(t).map(|s| &s.instrument)
    }

    /// [`Self::as_of`] with the snapshot's own date, for provenance.
    pub(crate) fn snapshot_as_of(
        &self,
        t: NaiveDate,
    ) -> Result<&InstrumentSnapshot, BacktestError> {
        let n = self.snaps.partition_point(|s| s.fetched_on <= t);
        match n.checked_sub(1).and_then(|i| self.snaps.get(i)) {
            Some(s) => Ok(s),
            None => Err(BacktestError::NoInstrumentSnapshot {
                symbol: self.identity.symbol.clone(),
                on: t,
                first: self.snaps.first().map(|s| s.fetched_on),
            }),
        }
    }
}

#[cfg(test)]
mod tests;
