//! LIVE slice 7b rig: a temp secrets directory with made-up values, a fake clock, and the start
//! function `main` uses. Never `secrets/`, never Kite.
//!
//! Needs from the slice: `bazaar_server::runtime::kite_login(&Path, &KiteSection,
//! Arc<dyn Clock>) -> Option<Arc<dyn KiteAuth>>` (async); `None` = not configured.

#![allow(dead_code, unreachable_pub, clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bazaar_core::config::{DataConfig, KiteSection, parse_str};
use bazaar_core::testutil::FakeClock;
use bazaar_server::{kite::KiteAuth, runtime};
use chrono::TimeZone;
use chrono_tz::{Asia::Kolkata, Tz};

use crate::common::TestApp;

pub const KEY: &str = "KEYcanary7f3a9qLm";
pub const SECRET: &str = "SECcanary2b8d4zNp";
pub const TOKEN: &str = "TOKcanary9c1e6xRs";

pub const KEY_FILE: &str = "kite_api_key";
pub const SECRET_FILE: &str = "kite_api_secret";
pub const TOKEN_FILE: &str = "kite_token";

pub const LOGIN_URL: &str = "/api/v1/kite/login-url";
pub const STATUS: &str = "/api/v1/kite/status";
pub const CALLBACK: &str = "/api/v1/kite/callback?request_token=abc123&state=nope";

pub fn ist(d: u32, h: u32, mi: u32) -> chrono::DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 1, d, h, mi, 0).unwrap()
}

/// 5 Jan 2026 10:00 IST: in the past for the wall clock, so a token judged by the wrong clock
/// shows up as expired.
pub fn clock() -> Arc<FakeClock> {
    Arc::new(FakeClock::at(ist(5, 10, 0)))
}

pub fn config() -> KiteSection {
    parse_str::<DataConfig>(include_str!("../../../../config/data.toml"))
        .unwrap()
        .kite
        .unwrap()
}

pub async fn start(dir: &Path, clock: &Arc<FakeClock>) -> Option<Arc<dyn KiteAuth>> {
    runtime::kite_login(dir, &config(), clock.clone()).await
}

/// The real router, with the login attached when start produced one (as `main` does).
pub fn app(kite: Option<Arc<dyn KiteAuth>>, clock: &Arc<FakeClock>) -> TestApp {
    let clock = clock.clone();
    TestApp::with_state(false, move |mut s| {
        s.clock = clock;
        match kite {
            Some(k) => s.with_kite(k),
            None => s,
        }
    })
}

pub fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// `<tmp>/secrets`, 0700, with both key files 0600.
pub struct Dir {
    pub path: PathBuf,
    tmp: tempfile::TempDir,
}

impl Dir {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("secrets");
        fs::create_dir(&path).unwrap();
        chmod(&path, 0o700);
        let dir = Self { path, tmp };
        // One trailing newline, as an editor leaves it.
        dir.write(KEY_FILE, &format!("{KEY}\n"));
        dir.write(SECRET_FILE, &format!("{SECRET}\n"));
        dir
    }

    pub fn write(&self, name: &str, content: &str) {
        let file = self.path.join(name);
        fs::write(&file, content).unwrap();
        chmod(&file, 0o600);
    }

    pub fn token(&self, expires_at: chrono::DateTime<Tz>) {
        let body = serde_json::json!({
            "version": 1,
            "access_token": TOKEN,
            "expires_at": expires_at.to_rfc3339(),
        });
        self.write(TOKEN_FILE, &body.to_string());
    }

    fn mode_of(&self, name: &str, mode: u32) {
        chmod(&self.path.join(name), mode);
    }

    fn remove(&self, name: &str) {
        fs::remove_file(self.path.join(name)).unwrap();
    }

    /// Everything a write, create, delete or chmod would change. Permissions are widened to look
    /// inside and then put back.
    pub fn snapshot(&self) -> Vec<String> {
        let Ok(meta) = fs::symlink_metadata(&self.path) else {
            return vec!["no directory".to_owned()];
        };
        let dir_mode = meta.mode() & 0o7777;
        chmod(&self.path, 0o700);
        let mut out = vec![format!("dir {dir_mode:o}")];
        for entry in fs::read_dir(&self.path).unwrap() {
            let path = entry.unwrap().path();
            let m = fs::symlink_metadata(&path).unwrap();
            let mode = m.mode() & 0o7777;
            let bytes = if m.file_type().is_symlink() {
                Vec::new()
            } else {
                chmod(&path, 0o600);
                let bytes = fs::read(&path).unwrap();
                chmod(&path, mode);
                bytes
            };
            out.push(format!(
                "{} {mode:o} ino={} mtime={}.{} {bytes:?}",
                path.file_name().unwrap().display(),
                m.ino(),
                m.mtime(),
                m.mtime_nsec()
            ));
        }
        chmod(&self.path, dir_mode);
        out.sort();
        out
    }
}

impl Drop for Dir {
    /// So the temp dir can be removed after an unreadable case.
    fn drop(&mut self) {
        if self.path.is_dir() {
            let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o700));
        }
    }
}

/// Breaks something in a good directory.
pub type Prepare = fn(&Dir);

/// One way the key files or their directory can be unusable.
pub struct Bad {
    pub name: &'static str,
    pub broken: fn(&Dir),
    /// The file the log must name; a fault of the directory is reported under the key file.
    pub file: &'static str,
    /// The rule the log must name, lower case without `_` (`file_mode` and `FileMode` match).
    pub rule: &'static str,
}

fn bad(name: &'static str, file: &'static str, rule: &'static str, broken: fn(&Dir)) -> Bad {
    Bad {
        name,
        broken,
        file,
        rule,
    }
}

pub fn bad_cases() -> Vec<Bad> {
    const K: &str = KEY_FILE;
    const S: &str = SECRET_FILE;
    vec![
        bad("key missing", K, "missing", |d| d.remove(KEY_FILE)),
        bad("secret missing", S, "missing", |d| d.remove(SECRET_FILE)),
        bad("both missing", K, "missing", |d| {
            d.remove(KEY_FILE);
            d.remove(SECRET_FILE);
        }),
        bad("key empty", K, "blank", |d| d.write(KEY_FILE, "")),
        bad("key only spaces", K, "blank", |d| {
            d.write(KEY_FILE, "   \n");
        }),
        bad("secret empty", S, "blank", |d| d.write(SECRET_FILE, "")),
        bad("secret only a newline", S, "blank", |d| {
            d.write(SECRET_FILE, "\n");
        }),
        bad("key group readable", K, "filemode", |d| {
            d.mode_of(KEY_FILE, 0o640);
        }),
        bad("key world readable", K, "filemode", |d| {
            d.mode_of(KEY_FILE, 0o604);
        }),
        bad("secret group readable", S, "filemode", |d| {
            d.mode_of(SECRET_FILE, 0o640);
        }),
        bad("secret world readable", S, "filemode", |d| {
            d.mode_of(SECRET_FILE, 0o604);
        }),
        bad("key unreadable", K, "unreadable", |d| {
            d.mode_of(KEY_FILE, 0o000);
        }),
        bad("secret unreadable", S, "unreadable", |d| {
            d.mode_of(SECRET_FILE, 0o000);
        }),
        bad("key is a link", K, "symlink", |d| {
            let real = d.tmp.path().join("elsewhere");
            fs::rename(d.path.join(KEY_FILE), &real).unwrap();
            symlink(real, d.path.join(KEY_FILE)).unwrap();
        }),
        bad("directory missing", K, "missing", |d| {
            fs::remove_dir_all(&d.path).unwrap();
        }),
        bad("directory group readable", K, "dirmode", |d| {
            chmod(&d.path, 0o750);
        }),
        bad("directory world readable", K, "dirmode", |d| {
            chmod(&d.path, 0o705);
        }),
        bad("directory unreadable", K, "unreadable", |d| {
            chmod(&d.path, 0o000);
        }),
    ]
}
