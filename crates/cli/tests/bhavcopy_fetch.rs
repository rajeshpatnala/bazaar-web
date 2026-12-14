//! Slice 11b acceptance (AC-116, AC-128, AC-129): the HUMAN-ONLY bhavcopy command over the 11a2
//! download, and the kept-file folder `<data_dir>/bhavcopy/<yyyy>/`. Temp dirs and a wiremock
//! server on 127.0.0.1 only; the real binary is run only with arguments that fail before any
//! request. Written before the code: names marked "assumed" are listed in the shared test list.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, unreachable_pub, dead_code)]

#[path = "../../data/tests/common/bhavcopy_kit.rs"]
mod kit;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use bazaar_cli::commands::{bhavcopy_fetch, newest_kept_bhavcopy_date}; // assumed
use bazaar_core::config::NseSection;
use bazaar_core::testutil::fixture_path;
use bazaar_data::bhavcopy::BhavcopyClient;
use chrono::NaiveDate;
use kit::{CSV, Member, day, zip};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn entry(d: NaiveDate) -> String {
    format!("BhavCopy_NSE_CM_0_0_0_{}_F_0000.csv", d.format("%Y%m%d"))
}

/// The exchange's zip name for a day, the name the kept file must carry.
fn zip_name(d: NaiveDate) -> String {
    format!("{}.zip", entry(d))
}

/// A valid day file; deflate form, so a re-zip by the code could not be byte-identical.
fn day_zip(d: NaiveDate) -> Vec<u8> {
    let csv = CSV.replace("2026-03-05", &d.to_string());
    let name = entry(d);
    zip(&[Member {
        name: &name,
        data: csv.as_bytes(),
        declared: None,
        deflate: true,
    }])
}

fn kept_path(data: &Path, d: NaiveDate) -> PathBuf {
    data.join("bhavcopy")
        .join(d.format("%Y").to_string())
        .join(zip_name(d))
}

async fn serve(server: &MockServer, d: NaiveDate, status: u16, body: Vec<u8>) {
    Mock::given(method("GET"))
        .and(path(format!("/{}", zip_name(d))))
        .respond_with(ResponseTemplate::new(status).set_body_bytes(body))
        .mount(server)
        .await;
}

fn nse(server: &MockServer) -> NseSection {
    NseSection {
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        bhavcopy_url_template: format!(
            "{}/BhavCopy_NSE_CM_0_0_0_{{yyyymmdd}}_F_0000.csv.zip",
            server.uri()
        ),
        banlist_url_template: "https://127.0.0.1/ban_{ddmmyyyy}.csv".to_owned(),
        request_timeout_secs: 1,
        max_download_bytes: 1 << 20,
    }
}

/// Assumed: a loopback-http client behind a `test-util` feature of bazaar-data.
fn client(server: &MockServer) -> BhavcopyClient {
    BhavcopyClient::for_loopback(&nse(server)).unwrap()
}

fn config_dir() -> PathBuf {
    fixture_path("config") // 2026-03-03 is a holiday here
}

async fn requests(server: &MockServer) -> Vec<String> {
    let mut v: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| r.url.path().to_owned())
        .collect();
    v.sort();
    v
}

/// Every file under `dir`, relative, sorted: proves "no file and no temp file left".
fn tree(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, at: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(at) else { return };
        for e in rd {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.push(p.strip_prefix(base).unwrap().display().to_string());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

// ---- AC-129: kept file ----------------------------------------------------------------------

#[tokio::test]
async fn bhavcopy_kept_file_is_atomic_and_byte_identical() {
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let d = day(2026, 3, 5);
    let sent = day_zip(d);
    serve(&server, d, 200, sent.clone()).await;

    let report = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d)
        .await
        .unwrap();

    // The exchange's bytes and file name, under the year folder, and nothing else (no .tmp).
    assert_eq!(std::fs::read(kept_path(data.path(), d)).unwrap(), sent);
    assert_eq!(tree(data.path()), [format!("bhavcopy/2026/{}", zip_name(d))]);
    assert_eq!(report.downloaded, [d]);
    assert!(report.from_disk.is_empty());
}

#[tokio::test]
async fn bhavcopy_kept_file_is_atomic_leaves_nothing_when_parse_fails() {
    // A zip that downloads fine but does not parse: no file under the real name and no *.tmp
    // either, for each refusal class.
    let d = day(2026, 3, 5);
    let wrong_date = zip(&[Member::stored(
        &entry(d),
        CSV.replace("2026-03-05", "2026-03-04").as_bytes(),
    )]);
    let not_a_zip = b"PK-not-really".to_vec();
    let no_rows = zip(&[Member::stored(&entry(d), CSV.lines().next().unwrap().as_bytes())]);
    for body in [wrong_date, not_a_zip, no_rows] {
        let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
        serve(&server, d, 200, body).await;
        let err = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d)
            .await
            .unwrap_err();
        assert_eq!(err.step(), "download"); // assumed accessor
        assert!(tree(data.path()).is_empty(), "left: {:?}", tree(data.path()));
    }
}

#[tokio::test]
async fn bhavcopy_range_downloads_only_missing_days() {
    // Mon 2 .. Fri 6 March 2026: Tue 3 is a holiday in the fixture calendar, so the trading days
    // are 2, 4, 5, 6. Day 4 is kept from an earlier run; 2, 5 and 6 are missing.
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let (d2, d4, d5, d6) = (day(2026, 3, 2), day(2026, 3, 4), day(2026, 3, 5), day(2026, 3, 6));
    for d in [d2, d4, d5, d6] {
        serve(&server, d, 200, day_zip(d)).await;
    }
    bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d4, d4)
        .await
        .unwrap();
    let kept4 = std::fs::read(kept_path(data.path(), d4)).unwrap();
    server.reset().await; // forget the request count and the mocks
    for d in [d2, d5, d6] {
        serve(&server, d, 200, day_zip(d)).await;
    }

    let report = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d2, d6)
        .await
        .unwrap();

    // Only the three missing trading days were requested: not 4 (kept), not 3 (holiday).
    assert_eq!(
        requests(&server).await,
        [d2, d5, d6].map(|d| format!("/{}", zip_name(d)))
    );
    assert_eq!(report.downloaded, [d2, d5, d6]);
    assert_eq!(report.from_disk, [d4]);
    assert_eq!(std::fs::read(kept_path(data.path(), d4)).unwrap(), kept4);

    // A second run over the same range reads everything from disk: 0 requests.
    server.reset().await;
    let again = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d2, d6)
        .await
        .unwrap();
    assert!(requests(&server).await.is_empty());
    assert!(again.downloaded.is_empty());
    assert_eq!(again.from_disk, [d2, d4, d5, d6]);
}

#[tokio::test]
async fn bhavcopy_refused_redownload_keeps_existing_file() {
    // A kept file that fails the re-check (here: damaged bytes) is reported by name, the day
    // counts as missing, and the file is never overwritten or deleted, whatever the server then
    // does: not found, refused zip, or even a perfectly good file.
    let d = day(2026, 3, 5);
    let damaged = b"damaged kept file".to_vec();
    let answers = [(404, Vec::new()), (200, b"not a zip".to_vec()), (200, day_zip(d))];
    for (status, body) in answers {
        let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
        let file = kept_path(data.path(), d);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &damaged).unwrap();
        serve(&server, d, status, body).await;

        let outcome = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d).await;

        assert_eq!(std::fs::read(&file).unwrap(), damaged, "status {status}");
        assert_eq!(tree(data.path()), [format!("bhavcopy/2026/{}", zip_name(d))]);
        let text = match outcome {
            Ok(report) => {
                assert!(!report.from_disk.contains(&d)); // a refused file is not "read from disk"
                report
                    .refused_kept // assumed
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<String>()
            }
            Err(e) => e.to_string(),
        };
        assert!(text.contains(&zip_name(d)), "names the file: {text}");
    }
}

// ---- AC-128 / AC-116: failures -----------------------------------------------------------------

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
        ("bad zip", Some(ResponseTemplate::new(200).set_body_bytes(b"junk".to_vec()))),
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
        assert!(text.contains("download") && text.contains("2026-03-05"), "{label}: {text}");
        assert!(!kept_path(data.path(), d5).exists(), "{label}");
        assert_eq!(tree(data.path()), before, "{label}: nothing new written");
        assert_eq!(newest_kept_bhavcopy_date(data.path()).unwrap(), Some(d4), "{label}"); // assumed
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
    assert_eq!(std::fs::read(kept_path(data.path(), d4)).unwrap(), day_zip(d4));
    assert!(!kept_path(data.path(), d5).exists());
    assert!(!kept_path(data.path(), d6).exists());
    assert_eq!(newest_kept_bhavcopy_date(data.path()).unwrap(), Some(d4));
}

// ---- AC-116: the real binary, arguments only (no request can happen) ---------------------------

/// The subcommand name `fetch-bhavcopy` and flags `--from`/`--to` are assumed.
fn run(data: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .arg("--config-dir")
        .arg(fixture_path("config"))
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
        assert!(tree(data.path()).is_empty(), "{args:?}: wrote {:?}", tree(data.path()));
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
