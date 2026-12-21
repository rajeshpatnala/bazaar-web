//! `bazaar-server` binary: `serve` (loopback only) and `openapi`.

use std::{
    future::IntoFuture as _,
    io::Write as _,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Context as _;
use bazaar_cli::commands::DB_FILE;
use bazaar_core::{
    calendar::MarketCalendar,
    clock::{Clock, SystemClock},
    config::{Config, DataConfig},
    ports::RepoError,
};
use bazaar_data::secrets::SECRETS_DIR;
use bazaar_server::{
    app,
    kite::KiteAuth,
    runtime,
    security::{Security, ensure_loopback, loopback_addr},
    state::AppState,
};
use clap::{Parser, Subcommand};

/// How often the tick driver runs its clock pass (expiry, square-off, alarms).
const DRIVER_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// Default port (matches `.env.example` and the Kite redirect URL).
const DEFAULT_PORT: u16 = 8787;
/// Fixed UI directory (SEC-22-1): never taken from a request, header or environment value.
const WEB_DIST: &str = "web/dist";

#[derive(Parser)]
#[command(name = "bazaar-server", version, about = "Bazaar server")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the `OpenAPI` document (needs no config, secrets, data dir or socket).
    Openapi,
    /// Start the server on 127.0.0.1 and print the one-time launch URL.
    Serve {
        /// Loopback port (overrides `BAZAAR_PORT`; default 8787). The host is never configurable.
        #[arg(long)]
        port: Option<u16>,
    },
}

/// Port: `--port`, else `BAZAAR_PORT`, else the default. Port 0 is rejected (the Host/Origin
/// allowlist and launch URL are built from the port, so an OS-picked port would never match).
fn resolve_port(flag: Option<u16>, env: Option<&str>) -> anyhow::Result<u16> {
    let port = match (flag, env) {
        (Some(p), _) => p,
        (None, Some(s)) => s
            .trim()
            .parse::<u16>()
            .context("BAZAAR_PORT must be a port number")?,
        (None, None) => DEFAULT_PORT,
    };
    anyhow::ensure!(port != 0, "port 0 is not allowed");
    Ok(port)
}

/// The bind address: loopback only, asserted before any socket is opened.
fn bind_addr(port: u16) -> anyhow::Result<SocketAddr> {
    Ok(ensure_loopback(loopback_addr(port))?)
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// Best-effort browser open; failure is ignored (the URL is printed anyway).
fn open_browser(url: &str) {
    let tool = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let child = std::process::Command::new(tool)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        // Reap the opener so it never lingers as a zombie.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            tracing::info!("shutdown signal received");
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutdown signal received");
}

/// What the owner should do after a failed start, where there is a known next step. It points at
/// the check only, never at accepting the current history.
fn startup_hint(e: &runtime::StartError) -> Option<&'static str> {
    matches!(e, runtime::StartError::Store(RepoError::Corrupt)).then_some(
        "Saved data or activity history failed a check; nothing was served. \
         Run `bazaar-cli history-checkpoint verify` with --data-dir set to the server's data \
         folder, if you changed it.",
    )
}

/// A failed start as the process error: the cause, any hint, then what was being done.
fn startup_error(e: runtime::StartError) -> anyhow::Error {
    let hint = startup_hint(&e);
    let mut err = anyhow::Error::new(e);
    if let Some(h) = hint {
        err = err.context(h);
    }
    err.context("starting the order pipeline")
}

#[allow(clippy::too_many_lines)] // one linear startup sequence; each step must fail before the bind
async fn serve(
    port_flag: Option<u16>,
    lock_out: &mut Option<bazaar_cli::data_lock::DataDirLock>,
) -> anyhow::Result<()> {
    // Dev fallback file: absent is fine, malformed is an error.
    match dotenvy::dotenv() {
        Ok(_) => {}
        Err(e) if e.not_found() => {}
        Err(e) => return Err(anyhow::Error::new(e).context("reading dotenv fallback")),
    }
    init_tracing();
    let port = resolve_port(port_flag, std::env::var("BAZAAR_PORT").ok().as_deref())?;
    let config_dir = std::env::var_os("BAZAAR_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("config"), PathBuf::from);
    let config = Config::load(&config_dir).context("loading config")?;
    let dev = cfg!(debug_assertions);
    let addr = bind_addr(port)?;
    let security = Security::new(port, dev)?;
    let clock: Arc<SystemClock> = Arc::new(SystemClock);
    let data_dir = std::env::var_os("BAZAAR_DATA_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("data"), PathBuf::from);
    // SEC-138-1: a directory we create is owner-only (0700); a pre-existing one is never
    // chmod-ed, only warned about. The store restricts the database files to 0600.
    let existed = data_dir.exists();
    std::fs::create_dir_all(&data_dir).context("creating the data directory")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if existed {
            let mode = std::fs::metadata(&data_dir)
                .context("reading the data directory permissions")?
                .permissions()
                .mode();
            if mode & 0o077 != 0 {
                tracing::warn!(
                    mode = format!("{:o}", mode & 0o777),
                    "data directory is group/world accessible"
                );
            }
        } else {
            std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700))
                .context("restricting the data directory")?;
        }
    }
    #[cfg(not(unix))]
    let _ = existed;
    let data_dir = std::fs::canonicalize(&data_dir).context("resolving the data directory")?;
    tracing::info!(data_dir = %data_dir.display(), "using data directory");
    let risk_toml =
        std::fs::read_to_string(config_dir.join("risk.toml")).context("reading risk.toml")?;
    // RISK-138-4: the pipeline and the app state must agree on the execution mode.
    let pipeline_mode =
        bazaar_core::config::parse_str::<bazaar_core::config::RiskConfig>(&risk_toml)
            .context("parsing risk.toml")?
            .mode
            .execution_mode;
    anyhow::ensure!(
        pipeline_mode == config.risk.mode.execution_mode,
        "execution mode differs between the pipeline and the loaded config"
    );
    let calendar = MarketCalendar::from_config(&config.calendar);
    // Store open, build, reload once, spawn. Any error exits non-zero BEFORE the port is bound
    // (RISK-133-3): nothing is served on a failed start.
    let mut rt = runtime::start(
        &data_dir.join(DB_FILE),
        &risk_toml,
        &config_dir,
        clock.clone(),
        calendar,
    )
    .await
    .map_err(startup_error)?;
    // RISK-414-2: the data-folder lock outlives the tokio runtime (see `main`).
    *lock_out = rt.take_lock();
    tracing::info!(report = ?rt.report, "pipeline reloaded");
    // Restored before the bind, so the first request already sees the login.
    let kite = configured_kite_login(&config.data, Path::new(SECRETS_DIR), clock.clone()).await;
    let state = AppState::new(
        security.clone(),
        clock,
        config.risk.mode.execution_mode,
        PathBuf::from(WEB_DIST),
    )
    .with_pipeline(rt.handle.clone(), rt.kill_switch.clone())
    .with_pending(rt.pending.clone())
    .with_decision_replays(rt.store.clone(), rt.replay_retention_secs);
    let state = match kite {
        Some(kite) => state.with_kite(kite),
        None => state,
    };
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding {addr}"))?;
    tracing::info!(%addr, mode = ?config.risk.mode.execution_mode, "listening");
    if let Some(url) = security.launch_url(port, dev) {
        // Printed once to stdout, never through tracing (it carries the token).
        writeln!(std::io::stdout().lock(), "Open Bazaar: {url}")?;
        open_browser(&url);
    }
    // The tick driver (clock work, approval expiry, square-off alarm) stops after the server
    // drains, so a final pass runs before exit.
    let cancel = tokio_util::sync::CancellationToken::new();
    // `driver` stays alive here: the quote feed slice calls `driver.on_tick` (F10 HARD CONDITION).
    let driver = Arc::new(
        runtime::Driver::new(
            rt.paper.clone(),
            rt.handle.clone(),
            state.alarms.clone(),
            state.clock.clone(),
            rt.marks.clone(),
        )
        .with_anchor(rt.store.clone()),
    );
    let mut driver_task = tokio::spawn(driver.clone().run(DRIVER_EVERY, cancel.clone()));
    let serve = axum::serve(listener, app::build(state))
        .with_graceful_shutdown(shutdown_signal())
        .into_future();
    // RISK-142-1: if the driver ends or panics first, serving stops (fail closed), loudly.
    // The result is kept, not `?`-returned, so stop and the checkpoint flush below always run.
    let served = runtime::serve_while_driven(serve, &mut driver_task)
        .await
        .inspect_err(|e| tracing::error!(error = %e, "stopping the server"));
    // `shutdown` stops the driver only if serving ended on its own (a dead driver's handle must
    // not be polled again, RISK-175-1) and always flushes the history checkpoint: the detached
    // write may still be queued (bounded by the store's own timeout). Flush failure is loud, not
    // fatal.
    let served = runtime::shutdown(
        served,
        &cancel,
        &mut driver_task,
        runtime::STOP_WAIT,
        async {
            if let Err(e) = rt.store.anchor_flush().await {
                tracing::error!(error = %e, "history checkpoint not written at shutdown; check free disk space and data folder permissions");
            }
        },
    )
    .await;
    served??;
    Ok(())
}

/// The Kite login when `[kite]` and the key files allow one; a missing table never fails a start.
async fn configured_kite_login(
    data: &DataConfig,
    secrets_dir: &Path,
    clock: Arc<dyn Clock>,
) -> Option<Arc<dyn KiteAuth>> {
    let section = data
        .kite()
        .inspect_err(|error| tracing::warn!(%error, "kite not configured"))
        .ok()?;
    runtime::kite_login(secrets_dir, section, clock).await
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Openapi => {
            let json = bazaar_server::openapi::document().to_pretty_json()?;
            writeln!(std::io::stdout().lock(), "{json}")?;
            Ok(())
        }
        Command::Serve { port } => {
            // Declared first so a panic in `serve` unwinds the runtime before the lock.
            let mut lock = None;
            let tokio_rt = tokio::runtime::Runtime::new().context("starting the async runtime")?;
            let out = tokio_rt.block_on(serve(port, &mut lock));
            // The lock is freed last: after every task on the runtime has stopped.
            drop(tokio_rt);
            drop(lock);
            out
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn bind_is_loopback_only() {
        let a = bind_addr(8787).unwrap();
        assert_eq!(a.to_string(), "127.0.0.1:8787");
        assert!(a.ip().is_loopback());
    }

    #[test]
    fn port_resolution_order_and_zero() {
        assert_eq!(resolve_port(None, None).unwrap(), 8787);
        assert_eq!(resolve_port(None, Some(" 9000 ")).unwrap(), 9000);
        assert_eq!(resolve_port(Some(9100), Some("9000")).unwrap(), 9100);
        assert!(resolve_port(None, Some("abc")).is_err());
        assert!(resolve_port(None, Some("70000")).is_err());
        assert!(resolve_port(None, Some("0")).is_err());
        assert!(resolve_port(Some(0), None).is_err());
    }

    const HINT: &str = "Saved data or activity history failed a check; nothing was served. \
                        Run `bazaar-cli history-checkpoint verify` with --data-dir set to the \
                        server's data folder, if you changed it.";

    #[test]
    fn a_corrupt_store_at_start_gets_the_verify_hint_only() {
        let e = runtime::StartError::Store(RepoError::Corrupt);
        assert_eq!(startup_hint(&e), Some(HINT));
        assert!(!HINT.contains("accept"));
        let chain: Vec<String> = startup_error(e).chain().map(ToString::to_string).collect();
        assert_eq!(
            chain,
            [
                "starting the order pipeline",
                HINT,
                "store: stored data is corrupt",
                "stored data is corrupt"
            ]
        );
    }

    #[test]
    fn other_start_errors_get_no_hint() {
        use runtime::StartError;
        for e in [
            StartError::Store(RepoError::Unavailable),
            StartError::Store(RepoError::Schema),
            StartError::Store(RepoError::Conflict),
            StartError::Store(RepoError::TooLarge),
            StartError::Store(RepoError::Other),
            StartError::Config("x".into()),
            StartError::Paper("x".into()),
        ] {
            assert_eq!(startup_hint(&e), None, "{e:?}");
        }
        let chain = startup_error(StartError::Config("x".into()))
            .chain()
            .count();
        assert_eq!(chain, 2, "context and cause, no hint");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_unusable_kite_table_means_not_configured() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let chmod = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        chmod(dir.path(), 0o700);
        for name in ["kite_api_key", "kite_api_secret"] {
            std::fs::write(dir.path().join(name), "made-up").unwrap();
            chmod(&dir.path().join(name), 0o600);
        }
        let good: DataConfig =
            bazaar_core::config::parse_str(include_str!("../../../config/data.toml")).unwrap();
        let wired = async |data: &DataConfig| {
            configured_kite_login(data, dir.path(), Arc::new(SystemClock))
                .await
                .is_some()
        };
        assert!(wired(&good).await, "control");

        let mut no_table = good.clone();
        no_table.kite = None;
        assert!(!wired(&no_table).await, "no [kite] table");

        // Refused by `KiteClient::new`, then by `KiteLogin::new`.
        let mut no_timeout = good.clone();
        no_timeout.kite.as_mut().unwrap().request_timeout_secs = 0;
        assert!(!wired(&no_timeout).await, "client refused");
        let mut bad_page = good.clone();
        bad_page.kite.as_mut().unwrap().login_url = "https://example.com/login".to_owned();
        assert!(!wired(&bad_page).await, "login refused");
    }

    #[test]
    fn cli_parses_both_subcommands() {
        assert!(Cli::try_parse_from(["bazaar-server", "openapi"]).is_ok());
        assert!(Cli::try_parse_from(["bazaar-server", "serve"]).is_ok());
        assert!(Cli::try_parse_from(["bazaar-server", "serve", "--port", "9000"]).is_ok());
        assert!(Cli::try_parse_from(["bazaar-server", "serve", "--host", "0.0.0.0"]).is_err());
    }
}
