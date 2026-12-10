//! Instrument specs for the paper executor (BZ-521 S1): `InstrumentSnapshot` is a `SpecSource`
//! built ONCE at startup from the instrument master for the watchlist symbols.
//!
//! - NSE `EQ` cash instruments only; lot, tick and kind come from the master, the freeze quantity
//!   is `None` because the master carries none. Nothing is defaulted: a symbol that is missing,
//!   not NSE EQ, a derivative, or has a zero tick or lot has NO spec (`None`, order refused).
//! - Freshness is judged by the SAME rule as `check-connections` (`commands::instruments_state`).
//!   A stale but dated master (an import refused or skipped) still loads the stored rows, marked
//!   `SpecFreshness::Stale` so the executor serves only exits from them (AC-97); a never-fetched,
//!   unreadable or calendar-less master gives an empty snapshot. Both give a warning.
//!   `Fresh` holds only on the IST date it was judged on; on a later date every spec is stale.
//! - The port is sync, so the snapshot is read-only data: `spec()` never touches the database.
//! - More symbols than [`MAX_SPECS`] loads no watchlist symbol and warns, never a partial set.
//! - Held symbols on no watchlist load exit-only ([`InstrumentSnapshot::load_held`]).
//!
//! Warnings are returned typed for the caller to log once; this crate has no logger.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::path::Path;

use bazaar_core::clock::Clock;
use bazaar_core::config::{self, MAX_SYMBOLS_PER_WATCHLIST, WatchlistsConfig};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::InstrumentRepo;
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_paper::executor::SpecSource;
use bazaar_paper::fill::{InstrumentSpec, SpecFreshness};
use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::commands::instruments_state;

/// Most distinct watchlist symbols loaded; more is "load nothing" (and a warning).
pub const MAX_SPECS: usize = MAX_SYMBOLS_PER_WATCHLIST;

/// Most held symbols off the watchlists loaded; more loads none of them (and a warning).
pub const MAX_HELD: usize = MAX_SYMBOLS_PER_WATCHLIST;

/// Read-only specs by trading symbol.
#[derive(Debug, Clone, Default)]
pub struct InstrumentSnapshot {
    specs: HashMap<String, InstrumentSpec>,
    /// The IST date freshness was judged on; `Fresh` holds on that date only (RISK-320-3).
    checked_on: Option<NaiveDate>,
}

impl InstrumentSnapshot {
    /// A snapshot with no instruments: every order is refused.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Number of instruments with a spec.
    #[must_use]
    pub fn len(&self) -> usize {
        self.specs.len()
    }

    /// True when no instrument has a spec.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    /// Build the snapshot for the symbols of every watchlist in `config_dir`. Never fails: any
    /// problem gives fewer (or no) specs plus a warning line for the caller to log.
    pub async fn load<R: InstrumentRepo>(
        repo: &R,
        config_dir: &Path,
        clock: &dyn Clock,
    ) -> (Self, Vec<String>) {
        let (snap, warnings) = Self::load_held(repo, config_dir, clock, &[]).await;
        (snap, warnings.iter().map(ToString::to_string).collect())
    }

    /// As [`Self::load`], plus the `held` symbols (RISK-320-1): a held symbol on no watchlist,
    /// or on any watchlist when the watchlists are unreadable or too many, loads exit-only. Held
    /// symbols have their own limit ([`MAX_HELD`]) and pass the same row checks.
    pub async fn load_held<R: InstrumentRepo>(
        repo: &R,
        config_dir: &Path,
        clock: &dyn Clock,
        held: &[String],
    ) -> (Self, Vec<SpecWarning>) {
        // Read before the freshness check: a date change in between can only mark specs stale.
        let checked_on = clock.now_ist().date_naive();
        let mut warnings = Vec::new();
        // AC-97: only a dated but stale master (an import refused or skipped) still loads its
        // stored rows, marked stale so they serve exits only; any other category (or a renamed
        // one) loads none.
        let freshness = match instruments_state(repo, config_dir, clock).await {
            Ok(()) => SpecFreshness::Fresh,
            Err("stale") => {
                warnings.push(SpecWarning::MasterStale);
                SpecFreshness::Stale
            }
            Err(cat) => {
                warnings.push(SpecWarning::MasterUnavailable(cat));
                return (Self::empty(), warnings);
            }
        };
        let watched: BTreeSet<String> = match config::load::<WatchlistsConfig>(config_dir) {
            Err(_) => {
                warnings.push(SpecWarning::WatchlistsUnreadable);
                BTreeSet::new()
            }
            Ok(lists) => lists
                .watchlist
                .into_iter()
                .flat_map(|w| w.symbols)
                .collect(),
        };
        let watched = if watched.len() > MAX_SPECS {
            warnings.push(SpecWarning::TooManyWatchlistSymbols);
            BTreeSet::new()
        } else {
            watched
        };
        let mut off: BTreeSet<&str> = held.iter().map(String::as_str).collect();
        off.retain(|h| !watched.contains(*h));
        if off.len() > MAX_HELD {
            warnings.push(SpecWarning::TooManyHeldSymbols);
            off.clear();
        }
        let exit_only = match freshness {
            SpecFreshness::Fresh => SpecFreshness::ExitOnly,
            other => other,
        };
        let todo = (watched.iter().map(|s| (s.as_str(), freshness)))
            .chain(off.into_iter().map(|s| (s, exit_only)));
        let mut specs = HashMap::new();
        let (mut skipped, mut store_errors) = (0_usize, Vec::new());
        for (sym, f) in todo {
            match spec_for(repo, sym, f).await {
                Ok(Some(spec)) => {
                    specs.insert(sym.to_owned(), spec);
                }
                Ok(None) => skipped += 1,
                Err(()) => store_errors.push(sym.to_owned()),
            }
        }
        if !store_errors.is_empty() {
            // RISK-320-2: startup logs these names (`SpecWarning::log_fields`), so a symbol that
            // cannot be exited is named there. They are config or held symbols, never store text.
            warnings.push(SpecWarning::StoreReadFailed(store_errors));
        }
        if skipped > 0 {
            warnings.push(SpecWarning::NoUsableSpec(skipped));
        }
        let checked_on = Some(checked_on);
        (Self { specs, checked_on }, warnings)
    }
}

/// One load warning (RISK-320-2). `Display` is the text `load` returns; the caller logs
/// [`SpecWarning::log_fields`] instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpecWarning {
    MasterStale,
    /// A fixed category from `instruments_state`.
    MasterUnavailable(&'static str),
    WatchlistsUnreadable,
    TooManyWatchlistSymbols,
    TooManyHeldSymbols,
    /// The symbols whose stored row could not be read.
    StoreReadFailed(Vec<String>),
    /// How many symbols have no usable NSE equity spec.
    NoUsableSpec(usize),
}

/// What startup logs for one warning: fixed texts, a count and symbol names. Never store error
/// text or paths (SEC-320-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFields {
    pub category: &'static str,
    pub message: &'static str,
    /// The `instruments_state` category for `master_unavailable`, else empty.
    pub reason: &'static str,
    pub count: usize,
    pub symbols: String,
}

impl SpecWarning {
    /// The fields to log for this warning.
    #[must_use]
    pub fn log_fields(&self) -> LogFields {
        let (category, message) = match self {
            Self::MasterStale => (
                "master_stale",
                "instrument master stale: entries refused, exits only",
            ),
            Self::MasterUnavailable(_) => (
                "master_unavailable",
                "instrument master unavailable: every order refused",
            ),
            Self::WatchlistsUnreadable => (
                "watchlists_unreadable",
                "watchlist symbols not loaded: their orders are refused",
            ),
            Self::TooManyWatchlistSymbols => (
                "too_many_watchlist_symbols",
                "watchlist symbols not loaded: their orders are refused",
            ),
            Self::TooManyHeldSymbols => (
                "too_many_held_symbols",
                "held symbols off the watchlists not loaded: their exits are refused",
            ),
            Self::StoreReadFailed(_) => (
                "store_read_failed",
                "instrument store read failed: these symbols are refused",
            ),
            Self::NoUsableSpec(_) => (
                "no_usable_spec",
                "symbols without a usable NSE equity spec are refused",
            ),
        };
        let (reason, count, symbols) = match self {
            Self::MasterUnavailable(cat) => (*cat, 0, String::new()),
            Self::StoreReadFailed(s) => ("", s.len(), s.join(",")),
            Self::NoUsableSpec(n) => ("", *n, String::new()),
            _ => ("", 0, String::new()),
        };
        LogFields {
            category,
            message,
            reason,
            count,
            symbols,
        }
    }
}

impl fmt::Display for SpecWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MasterStale => f.write_str(
                "instrument master stale: stored specs serve reduce_only exits only, entries are refused",
            ),
            Self::MasterUnavailable(cat) => {
                write!(f, "instrument specs unavailable: master {cat}")
            }
            Self::WatchlistsUnreadable => {
                f.write_str("instrument specs unavailable: watchlists unreadable")
            }
            Self::TooManyWatchlistSymbols => write!(
                f,
                "instrument specs unavailable: more than {MAX_SPECS} watchlist symbols"
            ),
            Self::TooManyHeldSymbols => write!(
                f,
                "held symbols not loaded: more than {MAX_HELD} off the watchlists"
            ),
            Self::StoreReadFailed(s) => write!(
                f,
                "instrument store read failed for {} watchlist symbol(s) ({}); they will be refused",
                s.len(),
                s.join(", ")
            ),
            Self::NoUsableSpec(n) => write!(
                f,
                "{n} watchlist symbol(s) have no usable NSE equity spec and will be refused"
            ),
        }
    }
}

/// The spec of one symbol: `Ok(None)` for anything but a valid NSE `EQ` cash instrument, `Err`
/// when the store could not be read (the symbol still gets no spec).
async fn spec_for<R: InstrumentRepo>(
    repo: &R,
    symbol: &str,
    freshness: SpecFreshness,
) -> Result<Option<InstrumentSpec>, ()> {
    let Some(row) = repo.get(&Exchange::Nse, symbol).await.map_err(|_| ())? else {
        return Ok(None);
    };
    let kind = if repo.is_cash_fno(symbol).await.map_err(|_| ())? {
        InstrumentKind::CashFno
    } else {
        InstrumentKind::CashNonFno
    };
    Ok(map_row(&row, symbol, kind, freshness))
}

/// The same checks on a fresh and a stale master: the stale mark never revives a rejected row.
fn map_row(
    row: &Instrument,
    symbol: &str,
    kind: InstrumentKind,
    freshness: SpecFreshness,
) -> Option<InstrumentSpec> {
    let equity = row.exchange == Exchange::Nse
        && row.instrument_type == InstrumentType::Equity
        && row.tradingsymbol == symbol
        && row.expiry.is_none()
        && row.strike.is_none();
    if !(equity && row.lot_size > 0 && row.tick_size > Decimal::ZERO) {
        return None;
    }
    Some(InstrumentSpec {
        segment: Segment::Equity,
        kind,
        lot_size: row.lot_size,
        tick_size: row.tick_size,
        freeze_qty: None,
        freshness,
    })
}

impl SpecSource for InstrumentSnapshot {
    fn spec(&self, symbol: &str) -> Option<InstrumentSpec> {
        self.specs.get(symbol).cloned()
    }

    /// On any date but the one freshness was judged on, a fresh spec counts as stale.
    fn spec_on(&self, symbol: &str, today: NaiveDate) -> Option<InstrumentSpec> {
        let mut spec = self.spec(symbol)?;
        if spec.freshness == SpecFreshness::Fresh && self.checked_on != Some(today) {
            spec.freshness = SpecFreshness::Stale;
        }
        Some(spec)
    }
}

#[cfg(test)]
mod tests;
