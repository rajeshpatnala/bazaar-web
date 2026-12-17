//! Slice 11b acceptance (AC-116, AC-128): the HUMAN-ONLY `fetch-bhavcopy` command over the
//! library download: failure steps, the newest kept day, exit codes of the real binary (arguments
//! and kept files only, so no request can happen). Helpers are shared in `bhavcopy_support`.
#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    unreachable_pub,
    dead_code
)]

mod bhavcopy_support;
#[path = "../../data/tests/common/bhavcopy_kit.rs"]
mod kit;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use bazaar_cli::commands::{bhavcopy_fetch, newest_kept_bhavcopy_date};
use bazaar_core::testutil::fixture_path;
use kit::day;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use bhavcopy_support::*;

#[tokio::test]
async fn bhavcopy_download_failure_marks_prices_stale_and_gate_refuses() {
    // The newest kept day is 4 March; the asked day 5 March fails in every way the download can.
    // Nothing new is kept, the command names the step and the date, and the newest kept date stays
    // 4 March (the true age that `staleness.bhavcopy_max_age_days` is measured from).
    let (d4, d5) = (day(2026, 3, 4), day(2026, 3, 5));
    let slow = ResponseTemplate::new(200)
        .set_delay(Duration::from_secs(3))
        .set_body_bytes(day_zip(d5));
    let cases: Vec<(&str, Option<ResponseTemplate>)> = vec![
        ("not published", Some(ResponseTemplate::new(404))),
        ("status", Some(ResponseTemplate::new(503))),
        ("timeout", Some(slow)),
        (
            "bad zip",
            Some(ResponseTemplate::new(200).set_body_bytes(b"junk".to_vec())),
        ),
        ("transport", None), // the mock server is dropped: connection refused
    ];
    for (label, answer) in cases {
        let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
        serve(&server, d4, 200, day_zip(d4)).await;
        bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d4, d4)
            .await
            .unwrap();
        let before = tree(data.path());
        let asking = client(&server);
        match answer {
            Some(a) => {
                Mock::given(method("GET"))
                    .and(path(format!("/{}", zip_name(d5))))
                    .respond_with(a)
                    .mount(&server)
                    .await;
            }
            None => drop(server),
        }

        let err = bhavcopy_fetch(&asking, &config_dir(), data.path(), d5, d5)
            .await
            .unwrap_err();

        let text = err.to_string();
        assert_eq!(err.step(), "download", "{label}");
        assert!(
            text.contains("download") && text.contains("2026-03-05"),
            "{label}: {text}"
        );
        assert!(!kept_path(data.path(), d5).exists(), "{label}");
        assert_eq!(tree(data.path()), before, "{label}: nothing new written");
        assert_eq!(
            newest_kept_bhavcopy_date(data.path()).unwrap(),
            Some(d4),
            "{label}"
        ); // assumed
    }
}

#[tokio::test]
async fn bhavcopy_cli_exit_codes_range_stops_at_first_failure_and_keeps_earlier_days() {
    // Days 4 ok, 5 not published, 6 would be fine: the command fails naming day 5, never skips
    // ahead to 6, and the day already kept (4) stays whole (a kept day is never rolled back).
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let (d4, d5, d6) = (day(2026, 3, 4), day(2026, 3, 5), day(2026, 3, 6));
    serve(&server, d4, 200, day_zip(d4)).await;
    serve(&server, d5, 404, Vec::new()).await;
    serve(&server, d6, 200, day_zip(d6)).await;

    let err = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d4, d6)
        .await
        .unwrap_err();

    assert!(err.to_string().contains("2026-03-05"), "{err}");
    assert_eq!(
        std::fs::read(kept_path(data.path(), d4)).unwrap(),
        day_zip(d4)
    );
    assert!(!kept_path(data.path(), d5).exists());
    assert!(!kept_path(data.path(), d6).exists());
    assert_eq!(newest_kept_bhavcopy_date(data.path()).unwrap(), Some(d4));
}
// ---- AC-116: the real binary, arguments only (no request can happen) ---------------------------

/// The subcommand name `fetch-bhavcopy` and flags `--from`/`--to` are assumed.
fn run(data: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .arg("--config-dir")
        .arg(fixture_path("config_bhavcopy"))
        .arg("--data-dir")
        .arg(data)
        .arg("fetch-bhavcopy")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn bhavcopy_cli_exit_codes() {
    let bad: [&[&str]; 5] = [
        &[],                                                        // missing --from
        &["--from", "not-a-date"],                                  // malformed
        &["--from", "2026-02-30"],                                  // not a real date
        &["--from", "2026-03-06", "--to", "2026-03-02"],            // out of order
        &["--from", "2026-03-05", "--to", "2026-03-05", "--extra"], // unknown flag
    ];
    for args in bad {
        let data = tempfile::tempdir().unwrap();
        let out = run(data.path(), args);
        assert!(!out.status.success(), "{args:?} was accepted");
        assert!(out.stdout.is_empty(), "{args:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(!err.trim().is_empty(), "{args:?}: silent failure");
        // Arguments are refused before the data folder is touched: nothing written.
        assert!(
            tree(data.path()).is_empty(),
            "{args:?}: wrote {:?}",
            tree(data.path())
        );
    }
}

#[test]
fn bhavcopy_cli_exit_codes_names_the_arguments_step_for_a_range_in_the_wrong_order() {
    let data = tempfile::tempdir().unwrap();
    let out = run(data.path(), &["--from", "2026-03-06", "--to", "2026-03-02"]);
    assert!(!out.status.success());
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("arguments"), "step not named: {err}"); // assumed step label
}

// ---- RISK-354-1 (owner Q285, binding on 11b): a damaged kept day is a non-zero exit -------------

type Damage = fn(&Path, &Path);

fn damage_rows_for_another_day(file: &Path, _root: &Path) {
    std::fs::write(file, day_zip(day(2026, 3, 4))).unwrap();
}

#[cfg(unix)]
fn damage_symlink(file: &Path, root: &Path) {
    let target = root.join("other.zip");
    std::fs::write(&target, day_zip(day(2026, 3, 4))).unwrap();
    std::os::unix::fs::symlink(&target, file).unwrap();
}

#[cfg(not(unix))]
fn damage_symlink(file: &Path, _root: &Path) {
    std::fs::write(file, b"not a zip").unwrap();
}

fn damage_over_the_size_cap(file: &Path, _root: &Path) {
    // A sparse file well above any plausible nse.max_download_bytes (32 MiB shipped).
    let f = std::fs::File::create(file).unwrap();
    f.set_len(256 * 1024 * 1024).unwrap();
}

#[test]
fn bhavcopy_cli_refused_kept_exits_nonzero_naming_the_day() {
    // 4..6 March with good kept files for 4 and 6 and a damaged kept file for 5 March, so no
    // request is needed for any day (the real binary has no mock server). The command must
    // never exit 0 with day 5 missing behind a newer kept day 6.
    let (d4, d5, d6) = (day(2026, 3, 4), day(2026, 3, 5), day(2026, 3, 6));
    let damages: [(&str, Damage); 3] = [
        ("rows for another day", damage_rows_for_another_day),
        ("symlink", damage_symlink),
        ("over the size cap", damage_over_the_size_cap),
    ];
    for (label, damage) in damages {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        for d in [d4, d6] {
            let f = kept_path(&data, d);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, day_zip(d)).unwrap();
        }
        let file = kept_path(&data, d5);
        damage(&file, root.path());
        let size = |p: &Path| std::fs::symlink_metadata(p).unwrap().len();
        let before = (tree(&data), size(&file));

        let out = run(&data, &["--from", "2026-03-04", "--to", "2026-03-06"]);

        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(
            out.status.code(),
            Some(1),
            "{label}: must fail, stderr: {err}"
        );
        assert!(err.contains("2026-03-05"), "{label}: names the day: {err}");
        assert!(
            err.contains(&zip_name(d5)),
            "{label}: names the kept file: {err}"
        );
        assert_eq!(
            (tree(&data), size(&file)),
            before,
            "{label}: nothing added or deleted"
        );
        assert_eq!(
            std::fs::read(kept_path(&data, d4)).unwrap(),
            day_zip(d4),
            "{label}"
        );
        assert_eq!(
            std::fs::read(kept_path(&data, d6)).unwrap(),
            day_zip(d6),
            "{label}"
        );
    }
}
