//! `candles` (HUMAN-RUN): fetch one symbol's candles through the data crate, or swap one whole
//! series after a corporate action. It never fetches or writes on its own: it only calls
//! `fetch_candles` and `replace_series`, and no request leaves before the checks pass.
//!
//! Exit codes (one per step, see [`candle_exit_code`]): 0 only for a clean run.

use std::path::Path;
use std::sync::Arc;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::Interval;
use bazaar_core::clock::Clock;
use bazaar_core::config::KiteSection;
use bazaar_core::ports::{CandleSink, CandleSource, TokenStore};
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

/// Everything the master can say about the symbol, as the caller loaded it.
pub type Master = [Row];

/// Run the command: credentials, login, instrument check, plan, then the one fetch.
/// The caller builds the client and the store; nothing here reads the environment.
///
/// # Errors
/// [`CandleCmdError`] naming the first step that failed; nothing later ran.
#[allow(clippy::too_many_arguments)] // the caller's pieces, each one a different thing
pub async fn candle_fetch<S: CandleSource + CandleSink>(
    client: &KiteClient,
    config: &KiteSection,
    calendar: &MarketCalendar,
    secrets_dir: &Path,
    clock: Arc<dyn Clock>,
    store: &S,
    master: &Master,
    args: &CandleArgs<'_>,
) -> Result<CandleReport, CandleCmdError> {
    let keys = read_credentials(secrets_dir).map_err(|_| CandleCmdError::Credentials)?;
    let held = FileTokenStore::new(secrets_dir.to_path_buf(), Arc::clone(&clock))
        .load()
        .await;
    let session = match held {
        Ok(Some(t)) if t.is_valid_at(clock.now_ist()) => t,
        _ => return Err(CandleCmdError::Login),
    };
    // Instrument check and arguments: both before any request.
    let plan = plan_candle_run(master, args)?;
    let access_token = session.secret();
    let credentials = KiteCredentials {
        api_key: keys.api_key(),
        access_token,
    };
    let run = match plan.mode {
        CandleMode::Append => {
            fetch_candles(
                client,
                config,
                credentials,
                calendar,
                &*clock,
                store,
                &plan.request,
            )
            .await
        }
        CandleMode::ReplaceSeries => {
            replace_series(
                client,
                config,
                credentials,
                calendar,
                &*clock,
                store,
                &plan.request,
            )
            .await
        }
    };
    run.map_err(CandleCmdError::Fetch)
}

/// The steps, in the order they run. A failure names the first one that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CandleStep {
    Arguments,
    Credentials,
    Login,
    Instrument,
    Fetch,
}

impl CandleStep {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Arguments => "arguments",
            Self::Credentials => "credentials",
            Self::Login => "login",
            Self::Instrument => "instrument",
            Self::Fetch => "fetch",
        }
    }
}

/// A failed run. Carries no typed value and no secret: only a flag name or the fetch error.
#[derive(Debug, Error)]
pub enum CandleCmdError {
    #[error("bad argument {0}")]
    Args(&'static str),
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
            Self::Credentials => CandleStep::Credentials,
            Self::Login => CandleStep::Login,
            Self::Instrument => CandleStep::Instrument,
            Self::Fetch(_) => CandleStep::Fetch,
        }
    }
}

use bazaar_core::instrument::{Exchange, Instrument as Row};
use bazaar_core::segment::{InstrumentKind, Segment};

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

/// Check the arguments, then the symbol against `master`. Arguments come first, so a bad
/// argument is named even with an empty master. Pure: nothing is sent.
///
/// # Errors
/// `Args` for a malformed value, `Instrument` for a symbol the master does not list as NSE equity.
pub fn plan_candle_run(
    master: &Master,
    args: &CandleArgs<'_>,
) -> Result<CandlePlan, CandleCmdError> {
    let bad = CandleCmdError::Args;
    let symbol = args.symbol;
    let well_formed = !symbol.is_empty()
        && symbol.len() <= 32
        && symbol
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b"_-&".contains(&b));
    if !well_formed {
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

/// 0 only when every closed bar of the range is stored and nothing is missing. A gap, or a run
/// that stored nothing, is 7: the owner must look. Each failed step has its own code (2 to 6).
#[must_use]
pub fn candle_exit_code(result: &Result<CandleReport, CandleCmdError>) -> u8 {
    match result {
        Ok(r) if r.gaps.is_empty() && r.stored > 0 => 0,
        Ok(_) => 7,
        Err(e) => match e.step() {
            CandleStep::Arguments => 2,
            CandleStep::Credentials => 3,
            CandleStep::Login => 4,
            CandleStep::Instrument => 5,
            CandleStep::Fetch => 6,
        },
    }
}

/// One line for the owner: what was stored (or replaced), or the step that failed.
#[must_use]
pub fn candle_summary(
    args: &CandleArgs<'_>,
    result: &Result<CandleReport, CandleCmdError>,
) -> String {
    match result {
        Ok(r) => format!(
            "{} {} {}: {} bars, {} forming and {} auction skipped, {} gaps",
            if args.replace_series {
                "replaced"
            } else {
                "stored"
            },
            args.symbol,
            args.interval,
            r.stored,
            r.skipped_forming,
            r.skipped_auction,
            r.gaps.len()
        ),
        Err(e) => format!("failed at step {}: {e}", e.step().name()),
    }
}
