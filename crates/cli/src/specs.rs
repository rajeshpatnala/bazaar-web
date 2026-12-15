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
//! - More symbols than [`MAX_SPECS`] gives an empty snapshot and a warning, never a partial one.
//! - [`InstrumentSnapshot::load_held`] also loads every held paper symbol (AC-119): exit-only
//!   when off every watchlist or gone from the current master. With the positions unreadable, a
//!   watchlist symbol gone from the master is loaded that way too (AC-511).
//! - A symbol is in the master only when its row is dated the latest import day (AC-505): no row,
//!   or one dated older or newer, is dropped: no spec, named in [`SpecWarning::NotInMaster`].
//!
//! Warnings are returned typed for the caller to log once; this crate has no logger.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::path::Path;

use bazaar_core::clock::Clock;
use bazaar_core::config::{self, MAX_SYMBOLS_PER_WATCHLIST, WatchlistsConfig};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{InstrumentHistoryRepo, InstrumentRepo, RepoError};
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_paper::executor::SpecSource;
use bazaar_paper::fill::{InstrumentSpec, SpecFreshness};
use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::commands::instruments_state;

/// Most distinct watchlist symbols loaded; more is "load nothing" (and a warning).
pub const MAX_SPECS: usize = MAX_SYMBOLS_PER_WATCHLIST;

/// Most held symbols loaded: the first ones in symbol order; the rest are named (AC-119).
pub const MAX_HELD: usize = MAX_SYMBOLS_PER_WATCHLIST;

/// Most names in one `held_no_spec` warning (one log line); more names give more lines
/// (SEC-327-1).
pub const HELD_NAMES_PER_LINE: usize = 20;

/// Longest held symbol named in a warning, as the paper ledger stores it.
const MAX_HELD_NAME: usize = 64;

/// The open paper positions handed to [`InstrumentSnapshot::load_held`] (AC-119).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldSymbols {
    /// The net open symbols, in any order; a repeat loads once.
    Read(Vec<String>),
    /// The positions could not be read: said at start, the watchlist specs still load, every one
    /// exit-only (RISK-327-1), also for a watchlist symbol gone from the master (AC-511).
    Unreadable,
}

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
        let (snap, warnings) = Self::load_typed(repo, config_dir, clock).await;
        (snap, warnings.iter().map(ToString::to_string).collect())
    }

    /// As [`Self::load`], with typed warnings for the caller to log (RISK-320-2).
    pub async fn load_typed<R: InstrumentRepo>(
        repo: &R,
        config_dir: &Path,
        clock: &dyn Clock,
    ) -> (Self, Vec<SpecWarning>) {
        let (snap, mut warnings, dropped, _) = Self::load_listed(repo, config_dir, clock).await;
        warn_not_in_master(&mut warnings, dropped);
        (snap, warnings)
    }

    /// [`Self::load_typed`] without the [`SpecWarning::NotInMaster`] line, also returning the
    /// watchlist symbols dropped from the master (none when nothing was looked up) and the latest
    /// import date (`None` when the master is unavailable).
    async fn load_listed<R: InstrumentRepo>(
        repo: &R,
        config_dir: &Path,
        clock: &dyn Clock,
    ) -> (Self, Vec<SpecWarning>, Vec<String>, Option<NaiveDate>) {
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
                return (Self::empty(), warnings, Vec::new(), None);
            }
        };
        // AC-505: read again, never defaulted: a failed or empty read is an unavailable master.
        let master_on = match repo.last_fetched_on().await {
            Ok(Some(on)) => on,
            read => {
                let cat = read.map_or_else(RepoError::safe_reason, |_| "empty");
                warnings.push(SpecWarning::MasterUnavailable(cat));
                return (Self::empty(), warnings, Vec::new(), None);
            }
        };
        let Ok(lists) = config::load::<WatchlistsConfig>(config_dir) else {
            warnings.push(SpecWarning::WatchlistsUnreadable);
            return (Self::empty(), warnings, Vec::new(), Some(master_on));
        };
        let symbols: BTreeSet<&str> = lists
            .watchlist
            .iter()
            .flat_map(|w| w.symbols.iter().map(String::as_str))
            .collect();
        if symbols.len() > MAX_SPECS {
            warnings.push(SpecWarning::TooManyWatchlistSymbols);
            return (Self::empty(), warnings, Vec::new(), Some(master_on));
        }
        let mut specs = HashMap::new();
        let (mut skipped, mut store_errors) = (0_usize, Vec::new());
        let mut absent = Vec::new();
        for sym in symbols {
            match spec_for(repo, sym, freshness, master_on).await {
                Ok(Listed::Spec(spec)) => {
                    specs.insert(sym.to_owned(), spec);
                }
                Ok(Listed::Unusable) => skipped += 1,
                Ok(Listed::Absent) => absent.push(sym.to_owned()),
                Err(()) => store_errors.push(sym.to_owned()),
            }
        }
        if !store_errors.is_empty() {
            // RISK-320-2: startup logs these names (`SpecWarning::log_fields`), so a symbol that
            // cannot be exited is named there. They are watchlist config symbols, never store text.
            warnings.push(SpecWarning::StoreReadFailed(store_errors));
        }
        if skipped > 0 {
            warnings.push(SpecWarning::NoUsableSpec(skipped));
        }
        let checked_on = Some(checked_on);
        (
            Self { specs, checked_on },
            warnings,
            absent,
            Some(master_on),
        )
    }

    /// As [`Self::load_typed`], plus a spec for every `held` symbol (AC-119, RISK-320-1), also
    /// when the watchlists are unreadable or over [`MAX_SPECS`]. Its latest snapshot on or before
    /// the IST date decides: in the current master and loaded from a watchlist, that normal spec;
    /// otherwise (off every watchlist, or gone from the master) that row through the same
    /// `map_row` checks, marked `ExitOnly`. A symbol left without a spec is named in
    /// [`SpecWarning::HeldNoSpec`], never given an older row; an unavailable master loads none.
    pub async fn load_held<R: InstrumentRepo + InstrumentHistoryRepo>(
        repo: &R,
        config_dir: &Path,
        clock: &dyn Clock,
        held: HeldSymbols,
    ) -> (Self, Vec<SpecWarning>) {
        let today = clock.now_ist().date_naive();
        let (mut snap, mut warnings, absent, master_on) =
            Self::load_listed(repo, config_dir, clock).await;
        let HeldSymbols::Read(held) = held else {
            // RISK-327-1: with the positions unknown, no entry anywhere; loaded specs serve exits.
            for spec in snap.specs.values_mut() {
                spec.freshness = SpecFreshness::ExitOnly;
            }
            warnings.push(SpecWarning::HeldPositionsUnreadable);
            let given = (snap.load_dropped(repo, absent, master_on, today, &mut warnings)).await;
            // CR-332-1, CR-372-2: a dropped symbol given an exit-only spec counts as refused for
            // entry; one left without a spec is named in `WatchedNoSpec` only, never counted twice.
            count_unusable(&mut warnings, given);
            return (snap, warnings);
        };
        // Held names are stored text: one failing the ledger's symbol rule is counted, never shown.
        let (ok, bad): (BTreeSet<String>, BTreeSet<String>) =
            held.into_iter().partition(|s| held_name_ok(s));
        // AC-505: a dropped symbol that is held takes the held path below instead.
        let dropped: Vec<String> = (absent.into_iter())
            .filter(|s| !ok.contains(s) && !bad.contains(s))
            .collect();
        for b in &bad {
            snap.specs.remove(b);
        }
        // A held symbol whose master row could not be read gets no spec (AC-119), not a fallback.
        let read_failed = read_failed(&warnings);
        let mut missed = Vec::new();
        for (i, sym) in ok.into_iter().enumerate() {
            let spec = match master_on {
                Some(_) if read_failed.contains(&sym) => None,
                Some(on) if i < MAX_HELD => held_spec(repo, &snap, &sym, on, today).await,
                _ => None,
            };
            if let Some(spec) = spec {
                snap.specs.insert(sym, spec);
            } else {
                snap.specs.remove(&sym);
                missed.push(sym);
            }
        }
        warn_no_spec(&mut warnings, &missed, bad.len(), SpecWarning::HeldNoSpec);
        warn_not_in_master(&mut warnings, dropped);
        (snap, warnings)
    }

    /// AC-511: with the positions unknown, any watchlist symbol may be held, so one gone from the
    /// master (`absent`) gets the exit-only spec a held symbol would. One left without a spec, or
    /// whose master row could not be read, is named in [`SpecWarning::WatchedNoSpec`]. Returns how
    /// many were given a spec.
    async fn load_dropped<R: InstrumentRepo + InstrumentHistoryRepo>(
        &mut self,
        repo: &R,
        absent: Vec<String>,
        master_on: Option<NaiveDate>,
        today: NaiveDate,
        warnings: &mut Vec<SpecWarning>,
    ) -> usize {
        let failed = read_failed(warnings);
        let (ok, bad): (BTreeSet<String>, BTreeSet<String>) = (absent.into_iter())
            .chain(failed.iter().cloned())
            .partition(|s| held_name_ok(s));
        let (mut missed, mut given) = (Vec::new(), 0);
        for sym in ok {
            let spec = match master_on {
                Some(on) if !failed.contains(&sym) => held_spec(repo, self, &sym, on, today).await,
                _ => None,
            };
            if let Some(spec) = spec {
                self.specs.insert(sym, spec);
                given += 1;
            } else {
                missed.push(sym);
            }
        }
        warn_no_spec(warnings, &missed, bad.len(), SpecWarning::WatchedNoSpec);
        given
    }
}

/// The watchlist symbols whose master row could not be read.
fn read_failed(warnings: &[SpecWarning]) -> Vec<String> {
    (warnings.iter())
        .filter_map(|w| match w {
            SpecWarning::StoreReadFailed(s) => Some(s.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

/// Adds `n` symbols to the [`SpecWarning::NoUsableSpec`] count, pushing it if there is none.
fn count_unusable(warnings: &mut Vec<SpecWarning>, n: usize) {
    match warnings.iter_mut().find_map(|w| match w {
        SpecWarning::NoUsableSpec(k) => Some(k),
        _ => None,
    }) {
        Some(k) => *k += n,
        None if n > 0 => warnings.push(SpecWarning::NoUsableSpec(n)),
        None => {}
    }
}

/// AC-505: names the watchlist symbols dropped from the master; one failing the ledger symbol
/// rule is only counted.
fn warn_not_in_master(warnings: &mut Vec<SpecWarning>, dropped: Vec<String>) {
    let (ok, bad): (Vec<String>, Vec<String>) = dropped.into_iter().partition(|s| held_name_ok(s));
    warn_no_spec(warnings, &ok, bad.len(), SpecWarning::NotInMaster);
}

/// Names the symbols left without a spec; `bad` more have names that are never shown.
/// SEC-327-1: every other name is logged, at most [`HELD_NAMES_PER_LINE`] per line.
fn warn_no_spec(
    warnings: &mut Vec<SpecWarning>,
    missed: &[String],
    bad: usize,
    warning: fn(Vec<String>, usize) -> SpecWarning,
) {
    if missed.is_empty() && bad == 0 {
        return;
    }
    let mut lines = missed.chunks(HELD_NAMES_PER_LINE);
    let first = lines.next().unwrap_or_default().to_vec();
    warnings.push(warning(first, bad));
    warnings.extend(lines.map(|c| warning(c.to_vec(), 0)));
}

/// The ledger's symbol rule: 1 to 64 bytes of `A-Z`, `0-9`, `_`, `-`, `&` (no comma, so the
/// comma-joined warning field stays unambiguous).
fn held_name_ok(s: &str) -> bool {
    (1..=MAX_HELD_NAME).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b"_-&".contains(&b))
}

/// One held symbol's spec (see [`InstrumentSnapshot::load_held`]); `None` on a read error, no
/// snapshot or a row `map_row` rejects. Unless the latest snapshot is the current master's,
/// lot and tick come from that snapshot and the kind (cash F&O or not) from today's master.
async fn held_spec<R: InstrumentRepo + InstrumentHistoryRepo>(
    repo: &R,
    snap: &InstrumentSnapshot,
    symbol: &str,
    master_on: NaiveDate,
    today: NaiveDate,
) -> Option<InstrumentSpec> {
    let rows = repo.snapshots_between(&Exchange::Nse, symbol, today, today);
    let rows = rows.await.ok()?;
    let last = rows.last()?;
    if last.fetched_on == master_on
        && let Some(spec) = snap.specs.get(symbol)
    {
        return Some(spec.clone());
    }
    let kind = if repo.is_cash_fno(symbol).await.ok()? {
        InstrumentKind::CashFno
    } else {
        InstrumentKind::CashNonFno
    };
    map_row(&last.instrument, symbol, kind, SpecFreshness::ExitOnly)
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
    /// The symbols whose stored row could not be read.
    StoreReadFailed(Vec<String>),
    /// How many symbols have no usable NSE equity spec.
    NoUsableSpec(usize),
    /// AC-119: the open positions could not be read.
    HeldPositionsUnreadable,
    /// AC-119: held symbols without a spec, so their exits are refused: the names that pass the
    /// ledger symbol rule, and how many others.
    HeldNoSpec(Vec<String>, usize),
    /// AC-511: as [`Self::HeldNoSpec`], for watchlist symbols when the positions are unknown, so
    /// none of them is known to be held.
    WatchedNoSpec(Vec<String>, usize),
    /// AC-505: watchlist symbols dropped from the master and not held, so refused: the names that
    /// pass the ledger symbol rule, and how many others.
    NotInMaster(Vec<String>, usize),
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
            Self::StoreReadFailed(_) => (
                "store_read_failed",
                "instrument store read failed: these symbols are refused",
            ),
            Self::NoUsableSpec(_) => (
                "no_usable_spec",
                "symbols without a usable NSE equity spec are refused for entry",
            ),
            Self::HeldPositionsUnreadable => (
                "held_positions_unreadable",
                "open paper positions could not be read: entries are refused, loaded specs serve exits only",
            ),
            Self::HeldNoSpec(..) => (
                "held_no_spec",
                "held symbols without a spec: their exits are refused",
            ),
            Self::WatchedNoSpec(..) => (
                "watched_no_spec",
                "watchlist symbols without a spec: refused for entry, and for exit if held",
            ),
            Self::NotInMaster(..) => (
                "not_in_master",
                "watchlist symbols not in the latest instrument import: their orders are refused",
            ),
        };
        let (reason, count, symbols) = match self {
            Self::MasterUnavailable(cat) => (*cat, 0, String::new()),
            Self::StoreReadFailed(s) => ("", s.len(), s.join(",")),
            Self::HeldNoSpec(s, others)
            | Self::WatchedNoSpec(s, others)
            | Self::NotInMaster(s, others) => ("", s.len() + others, s.join(",")),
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
            Self::StoreReadFailed(s) => write!(
                f,
                "instrument store read failed for {} watchlist symbol(s) ({}); they will be refused",
                s.len(),
                s.join(", ")
            ),
            Self::NoUsableSpec(n) => write!(
                f,
                "{n} watchlist symbol(s) have no usable NSE equity spec and will be refused for entry"
            ),
            Self::HeldPositionsUnreadable => {
                f.write_str(
                    "open paper positions could not be read: entries are refused, loaded specs serve exits only",
                )
            }
            Self::HeldNoSpec(s, others) => write!(
                f,
                "{} held symbol(s) have no spec, so their exits will be refused ({}; {others} unnamed)",
                s.len() + others,
                s.join(", ")
            ),
            Self::WatchedNoSpec(s, others) => write!(
                f,
                "{} watchlist symbol(s) have no spec: refused for entry, and for exit if held ({}; {others} unnamed)",
                s.len() + others,
                s.join(", ")
            ),
            Self::NotInMaster(s, others) => write!(
                f,
                "{} watchlist symbol(s) are not in the latest instrument import and will be refused ({}; {others} unnamed)",
                s.len() + others,
                s.join(", ")
            ),
        }
    }
}

/// What the master says about one watchlist symbol.
enum Listed {
    Spec(InstrumentSpec),
    /// A row that is not a valid NSE `EQ` cash instrument.
    Unusable,
    /// Dropped (AC-505): no row, or one not dated the latest import day.
    Absent,
}

/// The spec of one symbol; `Err` when the store could not be read (the symbol still gets no spec).
async fn spec_for<R: InstrumentRepo>(
    repo: &R,
    symbol: &str,
    freshness: SpecFreshness,
    master_on: NaiveDate,
) -> Result<Listed, ()> {
    // AC-505: dated the latest import day only; an older or newer row is dropped.
    let row = match repo
        .get_dated(&Exchange::Nse, symbol)
        .await
        .map_err(|_| ())?
    {
        Some(dated) if dated.fetched_on == master_on => dated.instrument,
        _ => return Ok(Listed::Absent),
    };
    let kind = if repo.is_cash_fno(symbol).await.map_err(|_| ())? {
        InstrumentKind::CashFno
    } else {
        InstrumentKind::CashNonFno
    };
    Ok(map_row(&row, symbol, kind, freshness).map_or(Listed::Unusable, Listed::Spec))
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
