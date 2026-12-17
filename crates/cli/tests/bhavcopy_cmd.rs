//! Slice 11b command tests (AC-129): the command body over the loopback client: a successful
//! run, a download failure, the defaulted `--to`, and a special session on a weekend.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    unreachable_pub,
    dead_code
)]

mod bhavcopy_support;
#[path = "../../data/tests/common/bhavcopy_kit.rs"]
mod kit;

use bazaar_cli::commands::fetch_bhavcopy_with_client;
use bazaar_core::testutil::FakeClock;
use chrono::TimeZone;
use kit::day;
use wiremock::MockServer;

use bhavcopy_support::*;

fn clock_on(d: u32) -> FakeClock {
    FakeClock::at(
        chrono_tz::Asia::Kolkata
            .with_ymd_and_hms(2026, 3, d, 20, 0, 0)
            .unwrap(),
    )
}

#[tokio::test]
async fn command_success_download_failure_and_defaulted_to() {
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let (d4, d5) = (day(2026, 3, 4), day(2026, 3, 5));
    serve(&server, d4, 200, day_zip(d4)).await;
    let c = client(&server);
    let cfg = config_dir();
    let ok = fetch_bhavcopy_with_client(
        &c,
        &cfg,
        data.path(),
        ("2026-03-04", Some("2026-03-04")),
        &clock_on(5),
    )
    .await;
    assert_eq!(ok.0, 0, "{}", ok.1);
    assert!(ok.1.contains("1 downloaded, 0 already kept"), "{}", ok.1);

    // `--to` defaulted to today (the 5th), not published: exit 1, step and day named, the
    // note about today, and the earlier day stays kept.
    serve(&server, d5, 404, Vec::new()).await;
    let clock = clock_on(5);
    let run = |to| fetch_bhavcopy_with_client(&c, &cfg, data.path(), ("2026-03-04", to), &clock);
    let bad = run(None).await;
    assert_eq!(bad.0, 1);
    assert!(
        bad.1.contains("download") && bad.1.contains("2026-03-05"),
        "{}",
        bad.1
    );
    assert!(bad.1.contains("be published yet"), "{}", bad.1);
    assert!(kept_path(data.path(), d4).exists());
    assert!(!kept_path(data.path(), d5).exists());

    // An explicit `--to` that fails has no note about today.
    let given = run(Some("2026-03-05")).await;
    assert_eq!(given.0, 1);
    assert!(!given.1.contains("be published yet"), "{}", given.1);
}

#[tokio::test]
async fn command_keeps_a_special_session_on_a_weekend() {
    // Sat 2026-03-07 has a live budget session: the command asks for it; Sun 03-08 is out.
    let cfg = tempfile::tempdir().unwrap();
    let text = std::fs::read_to_string(config_dir().join("calendar.toml")).unwrap();
    let row = "\n[[special_session]]\ndate = \"2026-03-07\"\nsegments = [\"equity\"]\n\
        kind = \"budget\"\nstart = \"11:00\"\nend = \"12:00\"\nlive_data = true\n\
        source = \"synthetic fixture\"\nverified_on = \"2026-01-01\"\n";
    std::fs::write(cfg.path().join("calendar.toml"), text + row).unwrap();
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    for n in 6..=9 {
        let d = day(2026, 3, n);
        serve(&server, d, 200, day_zip(d)).await;
    }
    let out = fetch_bhavcopy_with_client(
        &client(&server),
        cfg.path(),
        data.path(),
        ("2026-03-06", Some("2026-03-09")),
        &clock_on(9),
    )
    .await;
    assert_eq!(out.0, 0, "{}", out.1);
    assert!(out.1.contains("3 downloaded"), "{}", out.1);
    assert!(kept_path(data.path(), day(2026, 3, 7)).exists());
    assert!(!kept_path(data.path(), day(2026, 3, 8)).exists());
}
