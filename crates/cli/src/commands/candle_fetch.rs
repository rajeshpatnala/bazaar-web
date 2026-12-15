//! `fetch-candles` (HUMAN-RUN): fetch one symbol's candles through the data crate, or swap one whole
//! series after a corporate action. It never fetches or writes on its own: it only calls
//! `fetch_candles` and `replace_series`, and no request leaves before the checks pass.

use std::path::Path;
use std::sync::Arc;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::Interval;
use bazaar_core::clock::Clock;
use bazaar_core::config::{CalendarConfig, KiteSection, Phase};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{CandleSink, CandleSource, InstrumentRepo, TokenStore};
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_data::kite::{
    CandleFetchError, CandleReport, CandleRequest, KiteClient, KiteCredentials, fetch_candles,
    replace_series,
};
use bazaar_data::secrets::{FileTokenStore, read_credentials};
use chrono::NaiveDate;
use thiserror::Error;

/// What the owner typed, unchecked.
#[derive(Debug, Clone, Copy)]
pub struct CandleArgs<'a> {
    pub symbol: &'a str,
    /// Kite's name: `minute`, `5minute`, `day`, ...
    pub interval: &'a str,
    /// `YYYY-MM-DD`, both ends included.
    pub from: &'a str,
    pub to: &'a str,
    /// Swap the whole series of this symbol and interval; without it nothing is replaced.
    pub replace_series: bool,
}

/// What the caller builds: client, settings, calendar file, clock and store.
pub struct CandleDeps<'a, S> {
    pub client: &'a KiteClient,
    pub config: &'a KiteSection,
    pub calendar: &'a CalendarConfig,
    pub clock: Arc<dyn Clock>,
    pub store: &'a S,
}

impl<S> std::fmt::Debug for CandleDeps<'_, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CandleDeps").finish_non_exhaustive()
    }
}

/// Run the command: calendar, credentials, login, instrument check, plan, then the one fetch.
///
/// # Errors
/// [`CandleCmdError`] naming the first step that failed; nothing later ran.
#[allow(clippy::items_after_statements)] // the runner sits below the steps, so their order reads top-down
pub async fn candle_fetch<S: CandleSource + CandleSink>(
    deps: &CandleDeps<'_, S>,
    secrets_dir: &Path,
    master: &[Instrument],
    args: &CandleArgs<'_>,
) -> Result<CandleReport, CandleCmdError> {
    let (client, config, store, clock) = (deps.client, deps.config, deps.store, &deps.clock);
    if deps.calendar.placeholder {
        return Err(CandleCmdError::Calendar("calendar.toml is a placeholder"));
    }
    let calendar = MarketCalendar::from_config(deps.calendar);
    let keys = read_credentials(secrets_dir).map_err(|_| CandleCmdError::Credentials)?;
    let held = FileTokenStore::new(secrets_dir.to_path_buf(), Arc::clone(clock))
        .load()
        .await;
    let session = match held {
        Ok(Some(t)) if t.is_valid_at(clock.now_ist()) => t,
        _ => return Err(CandleCmdError::Login),
    };
    // Instrument check, before any request.
    let plan = plan_candle_run(master, args)?;
    refuse_unverified_auction(deps.calendar, &plan.request)?;
    let access_token = session.secret();
    let credentials = KiteCredentials {
        api_key: keys.api_key(),
        access_token,
    };
    let runner = KiteRunner {
        client,
        config,
        credentials,
        calendar: &calendar,
        clock: &**clock,
        store,
    };
    return run_candle_plan(&runner, &plan).await;

    /// The real calls; declared here so the step order above stays checkable in this body.
    struct KiteRunner<'a, S> {
        client: &'a KiteClient,
        config: &'a KiteSection,
        credentials: KiteCredentials<'a>,
        calendar: &'a MarketCalendar,
        clock: &'a dyn Clock,
        store: &'a S,
    }
    impl<S: CandleSource + CandleSink> CandleRunner for KiteRunner<'_, S> {
        async fn fetch(&self, request: &CandleRequest) -> Result<CandleReport, CandleFetchError> {
            fetch_candles(
                self.client,
                self.config,
                self.credentials,
                self.calendar,
                self.clock,
                self.store,
                request,
            )
            .await
        }
        async fn replace(&self, request: &CandleRequest) -> Result<CandleReport, CandleFetchError> {
            replace_series(
                self.client,
                self.config,
                self.credentials,
                self.calendar,
                self.clock,
                self.store,
                request,
            )
            .await
        }
    }
}

/// The two calls a checked plan can make, so tests fake them and no request is sent.
pub trait CandleRunner: Send + Sync {
    /// Append the missing bars (no flag).
    fn fetch(
        &self,
        request: &CandleRequest,
    ) -> impl std::future::Future<Output = Result<CandleReport, CandleFetchError>> + Send;
    /// Swap the whole series (only with `--replace-series`).
    fn replace(
        &self,
        request: &CandleRequest,
    ) -> impl std::future::Future<Output = Result<CandleReport, CandleFetchError>> + Send;
}

/// Make the one call the plan's mode names: never both, never the other one.
///
/// # Errors
/// `Fetch` carrying the runner's error.
pub async fn run_candle_plan<R: CandleRunner>(
    runner: &R,
    plan: &CandlePlan,
) -> Result<CandleReport, CandleCmdError> {
    let run = match plan.mode {
        CandleMode::Append => runner.fetch(&plan.request).await,
        CandleMode::ReplaceSeries => runner.replace(&plan.request).await,
    };
    run.map_err(CandleCmdError::Fetch)
}

/// The report in words: the counts are the report's own, and "replaced" is said only for a
/// replace run.
#[must_use]
pub fn format_candle_report(report: &CandleReport, mode: CandleMode) -> String {
    let verb = match mode {
        CandleMode::Append => "stored",
        CandleMode::ReplaceSeries => "replaced the series, stored",
    };
    format!(
        "{verb} {} bars; skipped {} forming, {} auction; {} gaps",
        report.stored,
        report.skipped_forming,
        report.skipped_auction,
        report.gaps.len()
    )
}

/// The steps, in the order they run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CandleStep {
    Arguments,
    /// `calendar.toml` is a placeholder, or the auction row is still unverified.
    Calendar,
    Credentials,
    Login,
    Instrument,
    Fetch,
}

/// A failed run. Carries no typed value and no secret: only a flag name or the fetch error.
#[derive(Debug, Error)]
pub enum CandleCmdError {
    #[error("bad argument {0}")]
    Args(&'static str),
    #[error("calendar: {0}")]
    Calendar(&'static str),
    #[error("the Kite key files are missing or not private")]
    Credentials,
    #[error("no valid Kite login; log in again")]
    Login,
    #[error("the symbol is not an NSE equity in the master")]
    Instrument,
    #[error("{0}")]
    Fetch(CandleFetchError),
}

impl CandleCmdError {
    #[must_use]
    pub const fn step(&self) -> CandleStep {
        match self {
            Self::Args(_) => CandleStep::Arguments,
            Self::Calendar(_) => CandleStep::Calendar,
            Self::Credentials => CandleStep::Credentials,
            Self::Login => CandleStep::Login,
            Self::Instrument => CandleStep::Instrument,
            Self::Fetch(_) => CandleStep::Fetch,
        }
    }
}

/// Append the missing bars, or swap the one whole series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandleMode {
    Append,
    ReplaceSeries,
}

/// A checked run: the mode and the request, built only from the master and valid arguments.
#[derive(Debug, Clone)]
pub struct CandlePlan {
    pub mode: CandleMode,
    pub request: CandleRequest,
}

/// Check the arguments first, then the symbol against `master`. Pure: nothing is sent.
///
/// # Errors
/// `Args` for a malformed value, `Instrument` for a symbol the master does not list as NSE equity.
pub fn plan_candle_run(
    master: &[Instrument],
    args: &CandleArgs<'_>,
) -> Result<CandlePlan, CandleCmdError> {
    let bad = CandleCmdError::Args;
    let symbol = args.symbol;
    if !symbol_well_formed(symbol) {
        return Err(bad("--symbol"));
    }
    let interval = interval_of(args.interval).ok_or(bad("--interval"))?;
    let day = |text: &str, flag| {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| CandleCmdError::Args(flag))
    };
    let (from, to) = (day(args.from, "--from")?, day(args.to, "--to")?);
    if from > to {
        return Err(bad("--from"));
    }
    let row = master
        .iter()
        .find(|r| {
            r.exchange == Exchange::Nse
                && r.instrument_type.as_str() == "EQ"
                && r.tradingsymbol == symbol
        })
        .ok_or(CandleCmdError::Instrument)?;
    // Cash F&O: the equity has futures or options listed under its name (as the store decides).
    let fno = master
        .iter()
        .any(|r| r.instrument_type.is_derivative() && r.name.trim().eq_ignore_ascii_case(symbol));
    let kind = if fno {
        InstrumentKind::CashFno
    } else {
        InstrumentKind::CashNonFno
    };
    let instrument_token = row.instrument_token;
    Ok(CandlePlan {
        mode: if args.replace_series {
            CandleMode::ReplaceSeries
        } else {
            CandleMode::Append
        },
        request: CandleRequest {
            instrument_token,
            symbol: row.tradingsymbol.clone(),
            interval,
            segment: Segment::Equity,
            kind,
            from,
            to,
        },
    })
}

/// A cash F&O request is refused while the closing-auction row that covers its range still
/// has an UNVERIFIED source (O16): the daily close method would rest on a guess.
///
/// # Errors
/// `Calendar` when such a row overlaps the request's dates.
pub fn refuse_unverified_auction(
    cfg: &CalendarConfig,
    request: &CandleRequest,
) -> Result<(), CandleCmdError> {
    let open = cfg.session.iter().any(|s| {
        s.segment == Segment::Equity
            && s.phase == Phase::ClosingAuction
            && s.applies_to.covers(request.kind)
            && s.effective_from <= request.to
            && s.effective_to.is_none_or(|t| t >= request.from)
            && s.source.to_ascii_uppercase().contains("UNVERIFIED")
    });
    if open && request.kind == InstrumentKind::CashFno {
        return Err(CandleCmdError::Calendar(
            "closing-auction row is unverified (O16)",
        ));
    }
    Ok(())
}

/// Upper-case letters, digits and `_-&`, 1 to 32 bytes: all that may reach the master lookup.
fn symbol_well_formed(symbol: &str) -> bool {
    !symbol.is_empty()
        && symbol.len() <= 32
        && symbol
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b"_-&".contains(&b))
}

fn interval_of(name: &str) -> Option<Interval> {
    Some(match name {
        "minute" => Interval::Min1,
        "3minute" => Interval::Min3,
        "5minute" => Interval::Min5,
        "10minute" => Interval::Min10,
        "15minute" => Interval::Min15,
        "30minute" => Interval::Min30,
        "60minute" => Interval::Min60,
        "day" => Interval::Day,
        _ => return None,
    })
}

/// 0 only when every closed bar of the range is stored and nothing is missing. A gap is 7;
/// a run that stored nothing new (no gap) is 8. Each failed step has its own code (2 to 6, calendar 9); a setup failure before any request is 1.
/// Code 1 is this command's own and sits outside the 2 to 9 table; clap's own usage errors
/// also exit 2, the same as a bad argument found here.
#[must_use]
pub fn candle_exit_code(result: &Result<CandleReport, CandleCmdError>) -> u8 {
    match result {
        Ok(r) if r.gaps.is_empty() && r.stored > 0 => 0,
        Ok(r) if r.gaps.is_empty() => 8,
        Ok(_) => 7,
        Err(e) => match e.step() {
            CandleStep::Arguments => 2,
            CandleStep::Credentials => 3,
            CandleStep::Login => 4,
            CandleStep::Instrument => 5,
            CandleStep::Fetch => 6,
            CandleStep::Calendar => 9,
        },
    }
}

/// Why the command could not even start: nothing was requested. Exit code 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("setup failed: {0}")]
pub struct CandleSetupError(pub &'static str);

/// The master rows the plan needs for one symbol: its NSE equity row and, when the master lists
/// derivatives under its name, one stand-in derivative row so the plan sees cash F&O. The
/// stand-in only marks the symbol as cash F&O for `plan_candle_run`; it is never stored or sent
/// (its lot size and expiry are not real). A malformed symbol never reaches the repo: no rows,
/// so the plan refuses it later, after the credential check.
///
/// # Errors
/// `CandleSetupError` when the master cannot be read.
pub async fn candle_master<R: InstrumentRepo>(
    repo: &R,
    symbol: &str,
) -> Result<Vec<Instrument>, CandleSetupError> {
    if !symbol_well_formed(symbol) {
        return Ok(Vec::new());
    }
    let err = |_| CandleSetupError("instrument master unreadable");
    let Some(eq) = repo.get(&Exchange::Nse, symbol).await.map_err(err)? else {
        return Ok(Vec::new());
    };
    let mut rows = vec![eq.clone()];
    if repo.is_cash_fno(&eq.tradingsymbol).await.map_err(err)? {
        rows.push(Instrument {
            exchange: Exchange::Nfo,
            instrument_type: InstrumentType::Future,
            name: eq.tradingsymbol.clone(), // a derivative's name is its underlying
            ..eq
        });
    }
    Ok(rows)
}

/// Load configs, the master and the store, then run the command; the exit code follows the
/// result alone. Prints nothing itself: returns the code and the line to print.
pub async fn fetch_candles_cmd(
    config_dir: &Path,
    data_dir: &Path,
    secrets_dir: &Path,
    args: &CandleArgs<'_>,
) -> (u8, String) {
    let setup = |e: CandleSetupError| (1, format!("not run: {e}"));
    let Ok(data) = bazaar_core::config::load::<bazaar_core::config::DataConfig>(config_dir) else {
        return setup(CandleSetupError("data.toml unreadable"));
    };
    let Ok(calendar) = bazaar_core::config::load::<CalendarConfig>(config_dir) else {
        return setup(CandleSetupError("calendar.toml unreadable"));
    };
    let Some(kite) = data.kite else {
        return setup(CandleSetupError("data.toml has no kite section"));
    };
    let Ok(client) = KiteClient::new(&kite) else {
        return setup(CandleSetupError("kite client unavailable"));
    };
    // Configs are read first: a run that stops on bad config never creates the store file.
    let Ok(store) = crate::compose::open_store(&data_dir.join(super::DB_FILE)).await else {
        return setup(CandleSetupError("store unavailable"));
    };
    let master = match candle_master(&store, args.symbol).await {
        Ok(m) => m,
        Err(e) => return setup(e),
    };
    let deps = CandleDeps {
        client: &client,
        config: &kite,
        calendar: &calendar,
        clock: Arc::new(bazaar_core::clock::SystemClock),
        store: &store,
    };
    let result = candle_fetch(&deps, secrets_dir, &master, args).await;
    let code = candle_exit_code(&result);
    // The mode that chose the call: the plan's own, not the flag read again.
    let mode = plan_candle_run(&master, args).map_or(CandleMode::Append, |p| p.mode);
    (code, candle_result_text(&result, mode))
}

/// The line to print. A failed fetch is not "not run": earlier chunks may already be stored.
#[must_use]
fn candle_result_text(
    result: &Result<CandleReport, CandleCmdError>,
    mode: CandleMode,
) -> String {
    match result {
        Ok(r) => format_candle_report(r, mode),
        Err(e) if e.step() == CandleStep::Fetch => {
            format!("stopped at fetch: {e} (earlier chunks may be stored)")
        }
        Err(e) => format!("not run: {e}"),
    }
}

#[cfg(test)]
mod tests;
