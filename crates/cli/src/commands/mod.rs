//! Offline subcommands, one file each: `import-instruments`, `check-connections`,
//! `history-checkpoint` and `backtest`, which stores one `NotAssessed` run.
//!
//! No secret is touched, and no network except `bhavcopy_fetch`, which asks only hosts in
//! `nse.allowed_hosts`. Failures are reported as short categories only (no
//! paths, SQL or file contents). Time comes from the `Clock` passed in.

mod audit_anchor;
mod backtest;
mod bhavcopy_cmd;
mod bhavcopy_fetch;
pub mod bhavcopy_kept;
mod candle_fetch;
mod check_connections;
mod import_instruments;
mod refresh_instruments;

use std::path::Path;

use bazaar_core::instrument::RejectReason;
use thiserror::Error;

pub use audit_anchor::{AdoptOutcome, AnchorReport, audit_anchor_adopt, audit_anchor_status};
pub use backtest::{BacktestArgs, BacktestCmdError, CliRegimes, RegimesError, backtest};
pub use bhavcopy_cmd::{fetch_bhavcopy_cmd, fetch_bhavcopy_with_client};
pub use bhavcopy_fetch::bhavcopy_fetch;
pub use bhavcopy_kept::{FetchError, FetchReport, newest_kept_bhavcopy_date};
pub use candle_fetch::{
    CandleArgs, CandleCmdError, CandleDeps, CandleMode, CandlePlan, CandleRunner, CandleSetupError,
    CandleStep, candle_exit_code, candle_fetch, candle_master, fetch_candles_cmd,
    format_candle_report, plan_candle_run, refuse_unverified_auction, run_candle_plan,
};
pub(crate) use check_connections::instruments_state;
pub use check_connections::{CheckReport, check_connections};
pub use import_instruments::{ImportSummary, import_instruments};
pub use refresh_instruments::{refresh_instruments_cmd, refresh_with_client};

/// File name of the SQLite database inside the data directory.
pub const DB_FILE: &str = "bazaar.sqlite";

/// Directory of Parquet candle files inside the data directory (read through `DuckDB`).
pub const CANDLES_DIR: &str = "candles";

/// A failed command, with a safe category label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CommandError {
    /// The data directory could not be created or secured.
    #[error("data directory unavailable")]
    DataDir,
    /// There is no database in the data directory (nothing is created).
    #[error("no database in the data directory")]
    NoDatabase,
    /// The input file could not be read.
    #[error("input file unreadable")]
    Unreadable,
    /// The input file is over the size limit.
    #[error("input file too large")]
    TooLarge,
    /// The CSV failed to parse (missing column, too many rows, no header).
    #[error("input could not be parsed")]
    Parse,
    /// The file held no valid row, so nothing was imported.
    #[error("no valid rows")]
    NoValidRows,
    /// One bad row refuses the whole file, since an import replaces the master. `row` counts
    /// data rows from 1.
    #[error("row {row} breaks the rule {reason:?}")]
    InvalidRow { row: u64, reason: RejectReason },
    /// A same-day re-import drops a symbol with no matching earlier snapshot.
    #[error("the file drops a symbol kept since an earlier import today; import it tomorrow")]
    RowsDroppedToday,
    /// The store failed; the label is the `RepoError` category.
    #[error("store error")]
    Store(&'static str),
    /// `accept-current` on an empty history with a checkpoint file: nothing is written.
    #[error("empty history with a history checkpoint")]
    EmptyHistory,
    /// The store failed after the adopt step, so the checkpoint may already be written.
    #[error("store error after writing")]
    AfterAdopt(&'static str),
    /// The data folder is locked by another process, or could not be locked (AC-35).
    #[error(transparent)]
    Lock(#[from] crate::data_lock::LockError),
}

/// Make sure `dir` exists. A directory this call creates (with its new parents) is owner-only
/// (0700 on unix); an existing, user-chosen directory is left exactly as it is.
pub(crate) fn ensure_data_dir(dir: &Path) -> Result<(), CommandError> {
    if dir.is_dir() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|_| CommandError::DataDir)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir).map_err(|_| CommandError::DataDir)?;
    Ok(())
}

pub(crate) fn repo_label(e: bazaar_core::ports::RepoError) -> CommandError {
    CommandError::Store(e.safe_reason())
}
