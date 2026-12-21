//! `check-connections`: SQLite, `DuckDB` and instrument-master freshness.

use std::path::Path;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::clock::Clock;
use bazaar_core::config::{self, CalendarConfig, DataConfig};
use bazaar_core::ports::InstrumentRepo;
use bazaar_core::segment::Segment;
use bazaar_store::{DuckStore, SqliteStore};

use crate::data_lock::DataDirLock;

use super::{CANDLES_DIR, CommandError, DB_FILE, ensure_data_dir, repo_label};

/// Result of `check-connections`: the lines to print and whether everything is OK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub lines: Vec<String>,
    pub ok: bool,
}

/// Check the SQLite store, the `DuckDB` candle store (engine and Parquet reader load) and the freshness of the instrument master against the calendar's
/// last trading day on or before today. A placeholder or uncovered calendar is never fresh.
pub async fn check_connections(
    config_dir: &Path,
    data_dir: &Path,
    clock: &dyn Clock,
) -> CheckReport {
    let mut lines = Vec::new();
    // The lock is held to the end of the function: no check beside a running server (AC-35).
    let mut _lock = None;
    let store = match ensure_data_dir(data_dir) {
        Ok(()) => match DataDirLock::acquire(data_dir) {
            Ok(l) => {
                _lock = Some(l);
                SqliteStore::open(&data_dir.join(DB_FILE))
                    .await
                    .map_err(repo_label)
            }
            Err(e) => Err(CommandError::Lock(e)),
        },
        Err(e) => Err(e),
    };
    let store = match store {
        Ok(s) if s.ping().await.is_ok() => {
            lines.push("OK sqlite".to_owned());
            Some(s)
        }
        Ok(_) => {
            lines.push("FAILED sqlite unavailable".to_owned());
            None
        }
        Err(e) => {
            lines.push(format!("FAILED sqlite {}", error_label(e)));
            None
        }
    };
    // The candle store: the engine starts and the Parquet reader loads (no data file is touched).
    let duck = match DuckStore::new(data_dir.join(CANDLES_DIR)) {
        Ok(d) => d.ping().await.map_err(repo_label),
        Err(e) => Err(repo_label(e)),
    };
    lines.push(match duck {
        Ok(()) => "OK duckdb".to_owned(),
        Err(e) => format!("FAILED duckdb {}", error_label(e)),
    });
    let instruments = match store {
        Some(s) => instruments_state(&s, config_dir, clock).await,
        None => Err("no_store"),
    };
    lines.push(match instruments {
        Ok(()) => "OK instruments".to_owned(),
        Err(cat) => format!("FAILED instruments {cat}"),
    });
    if let Some(line) = unverified_line(config_dir) {
        lines.push(line);
    }
    let ok = lines.iter().all(|l| l.starts_with("OK"));
    CheckReport { lines, ok }
}

/// `data.toml: UNVERIFIED keys: ...` while the file lists keys not yet checked against the
/// provider docs (key names only). Not an `OK` line, so the run is not reported as all OK.
fn unverified_line(config_dir: &Path) -> Option<String> {
    let cfg: DataConfig = config::load(config_dir).ok()?;
    if cfg.unverified.is_empty() {
        return None;
    }
    Some(format!(
        "data.toml: UNVERIFIED keys: {}",
        cfg.unverified.join(", ")
    ))
}

fn error_label(e: CommandError) -> &'static str {
    match e {
        CommandError::Store(c) => c,
        CommandError::Lock(crate::data_lock::LockError::Held) => {
            "data_dir_locked (another Bazaar process is running; stop it first)"
        }
        CommandError::Lock(crate::data_lock::LockError::Io(_)) => {
            "data_dir_lock_unavailable (check the data folder is writable)"
        }
        _ => "unavailable",
    }
}

/// Freshness of the instrument master against the calendar's last trading day on or before today.
/// The ONE rule: `check-connections` reports it and the paper spec snapshot (`specs.rs`) is only
/// built while it holds. It is checked once, at load time: a long-running process keeps its
/// snapshot until restart. The error is a short safe category.
pub(crate) async fn instruments_state<R: InstrumentRepo>(
    store: &R,
    config_dir: &Path,
    clock: &dyn Clock,
) -> Result<(), &'static str> {
    let cfg: CalendarConfig = config::load(config_dir).map_err(|_| "calendar_unreadable")?;
    if cfg.placeholder {
        return Err("calendar_placeholder");
    }
    let calendar = MarketCalendar::from_config(&cfg);
    let today = clock.now_ist().date_naive();
    let tomorrow = today.succ_opt().ok_or("calendar_out_of_range")?;
    let last_trading = calendar
        .prev_trading_day(tomorrow, Segment::Equity)
        .map_err(|_| "calendar_out_of_range")?;
    match store
        .last_fetched_on()
        .await
        .map_err(bazaar_core::ports::RepoError::safe_reason)?
    {
        None => Err("empty"),
        Some(fetched) if fetched >= last_trading => Ok(()),
        Some(_) => Err("stale"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir_with(data: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("data.toml"), data).unwrap();
        d
    }

    #[test]
    fn unverified_keys_are_listed_by_name() {
        let d = dir_with(
            "schema_version = 1\nplaceholder = true\nsource = \"x\"\nunverified = [\"kite.api_base\", \"nse\"]\n",
        );
        let line = unverified_line(d.path()).unwrap();
        assert!(line.starts_with("data.toml: UNVERIFIED keys: "), "{line}");
        assert_eq!(line, "data.toml: UNVERIFIED keys: kite.api_base, nse");
    }

    #[test]
    fn no_line_when_nothing_is_unverified() {
        let d = dir_with("schema_version = 1\nplaceholder = true\nsource = \"x\"\n");
        assert!(unverified_line(d.path()).is_none());
    }
}
