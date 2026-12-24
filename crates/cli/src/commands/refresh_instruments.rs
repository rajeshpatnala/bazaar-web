//! `refresh-instruments` (HUMAN-ONLY): download Kite's instrument list and replace the master
//! through the data crate's `refresh_instruments`. It adds no check of its own: it loads the
//! config, the key files and the stored login, takes the data-folder lock, and calls the
//! refresh. Any refusal names its step and leaves the master and its snapshots untouched (the
//! data folder, its lock file and an empty store may be created once the login step has passed). The host, keys and token cannot be
//! given as arguments: they come from `data.toml` and the secrets folder only.

use std::path::Path;
use std::sync::Arc;

use bazaar_core::clock::Clock;
use bazaar_core::config::{DataConfig, load};
use bazaar_core::ports::TokenStore;
use bazaar_data::instruments::{ParseLimits, RefreshError, refresh_instruments};
use bazaar_data::kite::{KiteClient, KiteCredentials, KiteError};
use bazaar_data::secrets::{FileTokenStore, read_credentials};
use chrono::DateTime;
use chrono_tz::Tz;

use super::{DB_FILE, ensure_data_dir};
use crate::data_lock::DataDirLock;

/// The login check's one reading of "now", handed to the token store as an owned clock.
struct Frozen(DateTime<Tz>);

impl Clock for Frozen {
    fn now_ist(&self) -> DateTime<Tz> {
        self.0
    }
}

/// A refusal: the exit code, the step word and a short, secret-free reason.
fn refused(code: u8, step: &str, why: impl std::fmt::Display) -> (u8, String) {
    (code, format!("refresh-instruments: {step}: {why}"))
}

/// Run the refresh. Returns the exit code (0 only on success) and the line to print; prints
/// nothing itself. Codes: 2 config, 3 credentials, 4 login, 5 `same_day`, 1 any other refusal.
pub async fn refresh_instruments_cmd(
    config_dir: &Path,
    data_dir: &Path,
    secrets_dir: &Path,
    clock: &dyn Clock,
) -> (u8, String) {
    let Some(kite) = load::<DataConfig>(config_dir).ok().and_then(|d| d.kite) else {
        return refused(2, "config", "data.toml unreadable or has no kite section");
    };
    let Ok(client) = KiteClient::new(&kite) else {
        return refused(2, "config", "kite client settings invalid");
    };
    refresh_with_client(&client, data_dir, secrets_dir, clock).await
}

/// The steps after the config: [`refresh_instruments_cmd`] with the client already built, so a
/// test can hand in a loopback one.
pub async fn refresh_with_client(
    client: &KiteClient,
    data_dir: &Path,
    secrets_dir: &Path,
    clock: &dyn Clock,
) -> (u8, String) {
    let Ok(keys) = read_credentials(secrets_dir) else {
        return refused(3, "credentials", "key files missing, blank or not private");
    };
    // The login is checked here, without a request; the client reads the same session itself.
    let now = clock.now_ist();
    let held = FileTokenStore::new(secrets_dir.to_path_buf(), Arc::new(Frozen(now)))
        .load()
        .await;
    let session = match held {
        Ok(Some(t)) if t.is_valid_at(now) => t,
        _ => return refused(4, "login", "no valid login; log in again"),
    };
    if ensure_data_dir(data_dir).is_err() {
        return refused(1, "store", "data folder unavailable");
    }
    let lock = match DataDirLock::acquire(data_dir) {
        Ok(l) => l,
        Err(e) => return refused(1, "lock", e),
    };
    let Ok(store) = crate::data_lock::open_store_under(&lock, &data_dir.join(DB_FILE)).await else {
        return refused(1, "store", "store unavailable");
    };
    let credentials = KiteCredentials {
        api_key: keys.api_key(),
        access_token: session.secret(),
    };
    match refresh_instruments(client, credentials, &store, clock, &ParseLimits::default()).await {
        Ok(report) => (0, format!("refresh-instruments: ok: {report}")),
        Err(e) => refusal_for(&e),
    }
}

/// The exit code and line for a refused refresh: `same_day` is 5, a login the broker rejected
/// during the download is 4 (as when no login is stored), anything else is 1.
fn refusal_for(e: &RefreshError) -> (u8, String) {
    match e {
        RefreshError::SameDay(_) => refused(5, "same_day", e),
        RefreshError::Download {
            error: KiteError::LoginRequired,
        } => refused(4, "login", "the broker rejected the login; log in again"),
        _ => refused(1, "refresh", e),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use bazaar_core::ports::RepoError;
    use bazaar_core::testutil::FakeClock;
    use chrono::TimeZone;
    use chrono_tz::Asia::Kolkata;

    use super::*;

    /// Download errors map to exit codes: a rejected login is 4 (step `login`), the same day is
    /// 5, a rate limit or any other download failure is 1 (step `refresh`).
    #[test]
    fn download_errors_map_to_exit_codes() {
        let day = chrono::NaiveDate::from_ymd_opt(2031, 1, 6).unwrap();
        let download = |error| RefreshError::Download { error };
        for (e, code, step) in [
            (download(KiteError::LoginRequired), 4, "login"),
            (download(KiteError::RateLimited), 1, "refresh"),
            (download(KiteError::Timeout), 1, "refresh"),
            (RefreshError::Interrupted, 1, "refresh"),
            (RefreshError::SameDay(day), 5, "same_day"),
        ] {
            let (got, text) = refusal_for(&e);
            assert_eq!(got, code, "{text}");
            assert!(
                text.starts_with(&format!("refresh-instruments: {step}")),
                "{text}"
            );
        }
    }

    /// The store refusals print only a category (no path, SQL or row text).
    #[test]
    fn store_refusal_text_has_no_path() {
        for e in [
            RefreshError::StoreRefused("duplicate day"),
            RefreshError::StoreWrite(RepoError::Unavailable),
            RefreshError::StoreWrite(RepoError::Conflict),
        ] {
            let (code, text) = refusal_for(&e);
            assert_eq!(code, 1, "{text}");
            assert!(text.starts_with("refresh-instruments: refresh"), "{text}");
            assert!(!text.contains('/') && !text.contains(".db"), "{text}");
        }
    }

    /// A blank key file and a key file that is a symlink both stop at `credentials` (exit 3),
    /// before any login read, lock or store; nothing is created in the data folder.
    #[tokio::test]
    async fn blank_or_symlinked_key_file_stops_at_credentials() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config");
        std::fs::create_dir(&config).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/data.toml"),
            config.join("data.toml"),
        )
        .unwrap();
        let data = tmp.path().join("data");
        let now = FakeClock::at(Kolkata.with_ymd_and_hms(2031, 1, 6, 18, 0, 0).unwrap());
        for symlinked in [false, true] {
            let dir = tmp.path().join(format!("secrets{symlinked}"));
            std::fs::create_dir(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            let real = tmp.path().join(format!("real{symlinked}"));
            std::fs::write(&real, if symlinked { "KEY" } else { "\n" }).unwrap();
            std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
            if symlinked {
                symlink(&real, dir.join("kite_api_key")).unwrap();
            } else {
                std::fs::rename(&real, dir.join("kite_api_key")).unwrap();
            }
            std::fs::write(dir.join("kite_api_secret"), "S").unwrap();
            std::fs::set_permissions(
                dir.join("kite_api_secret"),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
            let (code, text) = refresh_instruments_cmd(&config, &data, &dir, &now).await;
            assert_eq!(code, 3, "symlinked={symlinked}: {text}");
            assert!(
                text.starts_with("refresh-instruments: credentials"),
                "{text}"
            );
            assert!(!data.exists(), "a refusal created the data folder");
        }
    }
}
