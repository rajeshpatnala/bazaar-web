//! LIVE slice 5, AC-51, AC-52, AC-54: the real binary, only on paths that refuse.
//!
//! No test here may reach the hidden prompt: a prompt would read the developer's own terminal.
//! Every child runs in a temp directory, with a cleared environment, with stdin piped, in its own
//! process group (a background group cannot read the terminal) and under a time limit.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const COMMAND: &str = "set-secret";
const SENTINEL: &str = "SENTINEL-8f3a1c-never-print";
const OLD: &str = "old-value-kept";
/// The only variables a child inherits. Linux CI finds libduckdb through the loader path, and a
/// coverage build without `LLVM_PROFILE_FILE` drops its profile into the child's directory.
const INHERITED: [&str; 3] = [
    "LD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH",
    "LLVM_PROFILE_FILE",
];

/// A temp working directory with a seeded `secrets/kite_api_secret`.
fn workdir() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let file = dir.join("kite_api_secret");
    fs::write(&file, OLD).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    tmp
}

/// Runs the command with the sentinel offered on stdin and in the environment.
fn run(tmp: &tempfile::TempDir, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .arg(COMMAND)
        .arg("--secrets-dir")
        .arg(tmp.path().join("secrets"))
        .args(args)
        .current_dir(tmp.path())
        .env_clear()
        .envs(
            INHERITED
                .iter()
                .filter_map(|k| Some((k, std::env::var_os(k)?))),
        )
        .env("RUST_LOG", "trace")
        .env("KITE_API_KEY", SENTINEL)
        .env("KITE_API_SECRET", SENTINEL)
        .env("kite_api_key", SENTINEL)
        .env("kite_api_secret", SENTINEL)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    // The child may exit without reading, so a broken pipe is expected.
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{SENTINEL}\n").as_bytes())
        .ok();
    let pid = child.id().to_string();
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || done.send(child.wait_with_output()));
    let Ok(output) = finished.recv_timeout(Duration::from_secs(20)) else {
        Command::new("/bin/kill")
            .args(["-KILL", &pid])
            .status()
            .unwrap();
        panic!("the command waited for input instead of refusing: {args:?}");
    };
    output.unwrap()
}

/// Non-zero exit, the sentinel on neither stream, and only the seeded file, unchanged.
fn assert_refused(tmp: &tempfile::TempDir, o: &Output) -> String {
    let stdout = String::from_utf8_lossy(&o.stdout);
    let stderr = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!o.status.success(), "{stdout}{stderr}");
    assert!(!stdout.contains("SENTINEL"), "stdout echoes: {stdout}");
    assert!(!stderr.contains("SENTINEL"), "stderr echoes: {stderr}");
    let list = |dir: &std::path::Path| -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    };
    assert_eq!(list(tmp.path()), ["secrets"]);
    let dir = tmp.path().join("secrets");
    assert_eq!(list(&dir), ["kite_api_secret"]);
    assert_eq!(
        fs::read_to_string(dir.join("kite_api_secret")).unwrap(),
        OLD
    );
    stderr
}

/// AC-52: both listed names get as far as the terminal check; stdin and the environment are
/// never a source for the value.
#[test]
fn set_secret_refuses_empty_or_no_tty_binary_ac52() {
    for name in ["kite_api_key", "kite_api_secret"] {
        let tmp = workdir();
        let o = run(&tmp, &[name]);
        let err = assert_refused(&tmp, &o);
        assert!(err.contains("no terminal"), "{name}: {err}");
    }
}

/// AC-51, AC-54: an unlisted name is refused by that rule, and is not repeated back (it may be a
/// secret typed in the wrong place).
#[test]
fn set_secret_refuses_unlisted_name_binary_ac51() {
    for name in [SENTINEL, "kite_token", "../SENTINEL"] {
        let tmp = workdir();
        let o = run(&tmp, &[name]);
        let err = assert_refused(&tmp, &o);
        assert!(err.contains("not an allowed name"), "{err}");
        assert!(!err.contains("no terminal"), "reached the prompt: {err}");
    }
}

/// AC-52, AC-54: a value on the command line is a refused argument, never used and never echoed.
#[test]
fn set_secret_ignores_argv_and_env_ac52_ac54() {
    let flag = format!("--value={SENTINEL}");
    let long = format!("--{SENTINEL}");
    for args in [
        &["kite_api_secret", SENTINEL][..],
        &["kite_api_secret", flag.as_str()],
        &["kite_api_secret", "--value", SENTINEL],
        &["kite_api_secret", long.as_str()],
        &["kite_api_secret", "--", SENTINEL],
        &[flag.as_str(), "kite_api_secret"],
    ] {
        let tmp = workdir();
        let o = run(&tmp, args);
        let err = assert_refused(&tmp, &o);
        assert!(err.contains("argument"), "{args:?}: {err}");
        assert!(!err.contains("no terminal"), "argument ignored: {err}");
    }
}
