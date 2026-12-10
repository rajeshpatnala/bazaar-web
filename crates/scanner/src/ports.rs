//! Ports the scanner reads through. The scanner owns them so it needs no `backtest` edge:
//! F13 composition adapts F9 stats, the NSE ban list and the events calendar to these traits.

use bazaar_core::config::Event;
use bazaar_core::evidence::RunEvidence;
use bazaar_core::instrument::Instrument;
use bazaar_risk::rules::inputs::DataInputs;
use chrono::{DateTime, NaiveDate};
use chrono_tz::Tz;

use crate::gate_ctx::{ContextUnavailable, ScanGateContext};
use crate::runner::Hit;
use crate::types::Evidence;

/// Source of the gate inputs. Sync, no network: the composition (BZ-519) fills it from stores
/// already read. `context` is read once per scan (portfolio, limits, costs, mode); `data_for` once
/// per idea, because evidence, ban, event and quote facts belong to one instrument.
pub trait GateContextSource: Send + Sync {
    /// # Errors
    /// `ContextUnavailable` when any part cannot be read: every idea is then blocked.
    fn context(&self) -> Result<ScanGateContext, ContextUnavailable>;
    /// The per-instrument gate data for this idea. The scanner overlays the evidence and event
    /// facts it holds itself; whatever the source cannot supply must be `Tri::Unknown` (the gate
    /// then says no).
    ///
    /// # Errors
    /// `ContextUnavailable` when the data cannot be read: only this idea is blocked.
    fn data_for(
        &self,
        instrument: &Instrument,
        hit: &Hit,
    ) -> Result<DataInputs, ContextUnavailable>;
}

/// Backtest statistics for a strategy. `None` means no evidence: the caller must label it so.
pub trait EvidenceSource: Send + Sync {
    /// Stats of `strategy_id` on this instrument (out of sample, net of costs when available).
    /// Only trades closed before `as_of` (the decision bar) may count: no look-ahead.
    fn for_instrument(
        &self,
        strategy_id: &str,
        instrument_token: u64,
        as_of: DateTime<Tz>,
    ) -> Option<Evidence>;
    /// Strategy-wide stats (same `as_of` cutoff); the shrink prior only when they hold enough
    /// trades, else `None` (no evidence).
    fn for_strategy(&self, strategy_id: &str, as_of: DateTime<Tz>) -> Option<Evidence>;
    /// Pooled and own figures of `strategy_id` from one run (RES-1). `Some` only when the
    /// instrument is a member of that run's universe and in the run's segment (cash equity,
    /// daily bars); a non-member, another segment or no run gives `None` (no evidence), never
    /// zeros. Every figure (trade counts, PF, expectancy, `walk_forward_pass`, M =
    /// `traded_instruments` and K = `universe_size`) is computed only from trades and folds
    /// closed before `as_of` (no look-ahead). G01 counts come only from the pooled part; the
    /// own part only drives the shrink, `low_evidence` and the display.
    fn run_evidence(
        &self,
        strategy_id: &str,
        instrument_token: u64,
        as_of: DateTime<Tz>,
    ) -> Option<RunEvidence>;
}

/// State of the ban list as the source reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BanListStatus {
    /// Names (tradingsymbols) in the ban period, compared trimmed and upper-case. Adapters (F13)
    /// must cap the list and event sizes; `as_of` is the instant the source published the list. Its
    /// age is measured against the clock, not the decision date, so a Friday-evening list is stale on a
    /// Monday-morning scan (fails closed; owner to confirm, RISK-102-10).
    Available {
        symbols: Vec<String>,
        as_of: Option<DateTime<Tz>>,
    },
    /// No list could be obtained.
    Unavailable { reason: String },
}

/// Ban list source. The scanner fails closed on `Unavailable`, an undated list, or a list older
/// than `max_ban_list_age_hours`.
pub trait BanList: Send + Sync {
    fn status(&self) -> BanListStatus;
}

/// Event calendar (results, policy dates, ex-dates). An empty calendar is reported as a warning,
/// never read as "no events".
pub trait EventCalendar: Send + Sync {
    /// Events from `from` within `days` calendar days touching `tradingsymbol` or the market.
    fn upcoming(&self, tradingsymbol: &str, from: NaiveDate, days: u32) -> Vec<Event>;
    /// True when the calendar holds no real rows (placeholder), so absence proves nothing.
    fn is_empty(&self) -> bool;
}
