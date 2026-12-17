//! Slice 11b acceptance (AC-116, AC-128, AC-129): the HUMAN-ONLY bhavcopy command over the 11a2
//! download, and the kept-file folder `<data_dir>/bhavcopy/<yyyy>/`. Temp dirs and a wiremock
//! server on 127.0.0.1 only; the real binary is run only with arguments that fail before any
//! request. Written before the code: names marked "assumed" are listed in the shared test list.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::format_push_string,
    clippy::semicolon_if_nothing_returned,
    unreachable_pub,
    dead_code
)]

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
    fixture_path("config_bhavcopy") // 2026-03-03 (Holi) is the only holiday here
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
        let Ok(rd) = std::fs::read_dir(at) else {
            return;
        };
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
    assert_eq!(
        tree(data.path()),
        [format!("bhavcopy/2026/{}", zip_name(d))]
    );
    assert_eq!(report.downloaded, [d]);
    assert!(report.from_disk.is_empty());
    assert!(report.refused_kept.is_empty(), "{report:?}");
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
    let no_rows = zip(&[Member::stored(
        &entry(d),
        CSV.lines().next().unwrap().as_bytes(),
    )]);
    for body in [wrong_date, not_a_zip, no_rows] {
        let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
        serve(&server, d, 200, body).await;
        let err = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d)
            .await
            .unwrap_err();
        assert_eq!(err.step(), "download"); // assumed accessor
        assert!(
            tree(data.path()).is_empty(),
            "left: {:?}",
            tree(data.path())
        );
    }
}

#[tokio::test]
async fn bhavcopy_range_downloads_only_missing_days() {
    // Mon 2 .. Fri 6 March 2026: Tue 3 is a holiday in the fixture calendar, so the trading days
    // are 2, 4, 5, 6. Day 4 is kept from an earlier run; 2, 5 and 6 are missing.
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let (d2, d4, d5, d6) = (
        day(2026, 3, 2),
        day(2026, 3, 4),
        day(2026, 3, 5),
        day(2026, 3, 6),
    );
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
    assert!(report.refused_kept.is_empty(), "{report:?}");
    assert_eq!(std::fs::read(kept_path(data.path(), d4)).unwrap(), kept4);

    // A second run over the same range reads everything from disk: 0 requests.
    server.reset().await;
    let again = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d2, d6)
        .await
        .unwrap();
    assert!(requests(&server).await.is_empty());
    assert!(again.downloaded.is_empty());
    assert_eq!(again.from_disk, [d2, d4, d5, d6]);
    assert!(again.refused_kept.is_empty(), "{again:?}");
}

#[tokio::test]
async fn bhavcopy_refused_redownload_keeps_existing_file() {
    // A kept file that fails the re-check (here: damaged bytes) is reported by name, the day
    // counts as missing, and the file is never overwritten or deleted, whatever the server then
    // does: not found, refused zip, or even a perfectly good file.
    let d = day(2026, 3, 5);
    let damaged = b"damaged kept file".to_vec();
    let answers = [
        (404, Vec::new()),
        (200, b"not a zip".to_vec()),
        (200, day_zip(d)),
    ];
    for (status, body) in answers {
        let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
        let file = kept_path(data.path(), d);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &damaged).unwrap();
        serve(&server, d, status, body).await;

        let outcome = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d).await;

        assert_eq!(std::fs::read(&file).unwrap(), damaged, "status {status}");
        assert_eq!(
            tree(data.path()),
            [format!("bhavcopy/2026/{}", zip_name(d))]
        );
        let text = match outcome {
            Ok(report) => {
                assert!(!report.from_disk.contains(&d)); // a refused file is not "read from disk"
                assert!(
                    report.downloaded.is_empty(),
                    "damaged file kept, not downloaded: {report:?}"
                );
                assert_eq!(report.refused_kept.len(), 1, "{report:?}");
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

// ---- security: paths, hosts, no overwrite (added after the security reviewer's list) -----------

#[tokio::test]
async fn bhavcopy_kept_path_no_traversal() {
    // The kept path comes only from data_dir, the asked year and a name built from the date:
    // never from the server's zip entry name or Content-Disposition. Nothing lands outside
    // data_dir/bhavcopy/<yyyy>/, and a symlinked year folder is refused.
    let d = day(2026, 3, 5);
    for name in ["../evil.csv", "/tmp/evil.csv", "..\\evil.csv"] {
        let (server, root) = (MockServer::start().await, tempfile::tempdir().unwrap());
        let (data, outside) = (root.path().join("data"), root.path().join("outside"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let body = zip(&[Member::stored(name, CSV.as_bytes())]);
        Mock::given(method("GET"))
            .and(path(format!("/{}", zip_name(d))))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header(
                        "Content-Disposition",
                        "attachment; filename=\"../../evil.zip\"",
                    )
                    .set_body_bytes(body),
            )
            .mount(&server)
            .await;
        let _ = bhavcopy_fetch(&client(&server), &config_dir(), &data, d, d).await;
        assert!(tree(&outside).is_empty(), "{name}: wrote outside");
        let files = tree(root.path());
        assert!(
            files.iter().all(|f| f.starts_with("data/bhavcopy/2026/")),
            "{name}: {files:?}"
        );
    }
    #[cfg(unix)]
    {
        let (server, root) = (MockServer::start().await, tempfile::tempdir().unwrap());
        let (data, outside) = (root.path().join("data"), root.path().join("outside"));
        std::fs::create_dir_all(data.join("bhavcopy")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, data.join("bhavcopy").join("2026")).unwrap();
        serve(&server, d, 200, day_zip(d)).await;
        let outcome = bhavcopy_fetch(&client(&server), &config_dir(), &data, d, d).await;
        assert!(
            tree(&outside).is_empty(),
            "wrote through the symlinked year folder"
        );
        let err = outcome.unwrap_err();
        assert_eq!(err.step(), "keep"); // assumed label
        assert!(
            err.to_string().contains("path"),
            "names the path rule: {err}"
        ); // assumed wording
    }
}

#[tokio::test]
async fn bhavcopy_cli_host_allow_list() {
    // Each case: a refusal that names the rule, 0 requests reach the mock, nothing is kept.
    let d = day(2026, 3, 5);
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    serve(&server, d, 200, day_zip(d)).await;
    let uri = server.uri(); // http://127.0.0.1:PORT
    let file = "BhavCopy_NSE_CM_0_0_0_{yyyymmdd}_F_0000.csv.zip";
    let cases = [
        (
            "off-list host",
            "archive.example.test",
            uri.replace("http://", "https://"),
            "nse.allowed_hosts",
        ),
        ("plain http", "127.0.0.1", uri.clone(), "https"),
        (
            "user info",
            "127.0.0.1",
            uri.replace("http://", "https://user:pw@"),
            "login",
        ),
    ];
    for (label, host, base, rule) in cases {
        let mut cfg = nse(&server);
        cfg.allowed_hosts = vec![host.to_owned()];
        cfg.bhavcopy_url_template = format!("{base}/{file}");
        // The public client (https only, no port), as the real command builds it.
        let strict = BhavcopyClient::new(&cfg).unwrap();
        let err = bhavcopy_fetch(&strict, &config_dir(), data.path(), d, d)
            .await
            .unwrap_err();
        assert!(err.to_string().contains(rule), "{label}: {err}");
        assert!(
            requests(&server).await.is_empty(),
            "{label}: a request went out"
        );
        assert!(tree(data.path()).is_empty(), "{label}");
    }
}

#[tokio::test]
async fn bhavcopy_cli_host_allow_list_redirect_off_the_list_is_not_followed() {
    let d = day(2026, 3, 5);
    let (server, other) = (MockServer::start().await, MockServer::start().await);
    let data = tempfile::tempdir().unwrap();
    serve(&other, d, 200, day_zip(d)).await;
    let target = format!("{}/{}", other.uri(), zip_name(d));
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", target))
        .mount(&server)
        .await;
    let err = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d)
        .await
        .unwrap_err();
    assert_eq!(err.step(), "download");
    assert!(
        requests(&other).await.is_empty(),
        "the redirect target was contacted"
    );
    assert!(tree(data.path()).is_empty());
}

#[tokio::test]
async fn bhavcopy_kept_file_is_atomic_failure_between_write_and_rename_leaves_no_real_name() {
    // Make the rename fail: a directory already sits under the real name. The tmp file must be
    // cleaned up, the directory untouched, and no file appears under the real name.
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let d = day(2026, 3, 5);
    serve(&server, d, 200, day_zip(d)).await;
    let real = kept_path(data.path(), d);
    std::fs::create_dir_all(&real).unwrap();
    let _ = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d).await;
    assert!(real.is_dir());
    assert!(
        tree(data.path()).is_empty(),
        "left: {:?}",
        tree(data.path())
    );
}

#[cfg(unix)]
#[tokio::test]
async fn bhavcopy_refused_redownload_keeps_existing_file_tmp_and_symlink_at_target() {
    let d = day(2026, 3, 5);
    // A pre-existing temp file is not overwritten (the command uses another temp name or stops).
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    serve(&server, d, 200, day_zip(d)).await;
    let real = kept_path(data.path(), d);
    std::fs::create_dir_all(real.parent().unwrap()).unwrap();
    let tmp = real.with_extension("zip.tmp");
    std::fs::write(&tmp, b"someone else's temp file").unwrap();
    let outcome = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d).await;
    if let Ok(r) = &outcome {
        // The stray temp file is never counted as a kept day.
        assert!(r.from_disk.is_empty(), "{r:?}");
        assert!(r.refused_kept.is_empty(), "{r:?}");
        assert_eq!(r.downloaded, [d], "{r:?}");
    }
    assert_eq!(std::fs::read(&tmp).unwrap(), b"someone else's temp file");
    if real.exists() {
        assert_eq!(std::fs::read(&real).unwrap(), day_zip(d)); // whole file or none
    }

    // A symlink at the target: the file it points at is never written through or replaced.
    let (server, root) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let data = root.path().join("data");
    serve(&server, d, 200, day_zip(d)).await;
    let precious = root.path().join("precious.txt");
    std::fs::write(&precious, b"precious").unwrap();
    let real = kept_path(&data, d);
    std::fs::create_dir_all(real.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&precious, &real).unwrap();
    let outcome = bhavcopy_fetch(&client(&server), &config_dir(), &data, d, d).await;
    if let Ok(r) = &outcome {
        // The symlinked file is not read as 5 March prices; it is named as refused.
        assert!(!r.from_disk.contains(&d), "{r:?}");
        assert!(r.downloaded.is_empty(), "{r:?}");
        assert_eq!(r.refused_kept.len(), 1, "{r:?}");
        assert!(refused_names(r).contains(&zip_name(d)), "{r:?}");
    }
    assert_eq!(std::fs::read(&precious).unwrap(), b"precious");
    assert!(
        std::fs::symlink_metadata(&real)
            .unwrap()
            .file_type()
            .is_symlink(),
        "target replaced"
    );
}

// ---- security reviewer's lines: size cap, unzip bounds, whole-download timeout, no secrets -----

fn client_with(server: &MockServer, edit: impl FnOnce(&mut NseSection)) -> BhavcopyClient {
    let mut cfg = nse(server);
    edit(&mut cfg);
    BhavcopyClient::for_loopback(&cfg).unwrap()
}

#[tokio::test]
async fn bhavcopy_download_over_size_cap_refused() {
    // The cap comes from config (`max_download_bytes`). One byte over is cut off and refused
    // naming the size rule; exactly the cap is accepted (a rule half right fails one of the two).
    // Mock replies always carry a length; the chunked (no length) case needs a raw-socket
    // server and is listed as not testable here (shared list, discussion).
    let d = day(2026, 3, 5);
    let sent = day_zip(d);
    let cap = sent.len() as u64;

    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    serve(&server, d, 200, sent.clone()).await;
    let over = client_with(&server, |c| c.max_download_bytes = cap - 1);
    let err = bhavcopy_fetch(&over, &config_dir(), data.path(), d, d)
        .await
        .unwrap_err();
    assert_eq!(err.step(), "download");
    assert!(
        err.to_string()
            .contains(&format!("larger than {} bytes", cap - 1)),
        "{err}"
    );
    assert!(
        tree(data.path()).is_empty(),
        "left: {:?}",
        tree(data.path())
    );

    let exact = client_with(&server, |c| c.max_download_bytes = cap);
    let ok = bhavcopy_fetch(&exact, &config_dir(), data.path(), d, d)
        .await
        .unwrap();
    assert_eq!(ok.downloaded, [d], "{ok:?}");
    assert!(ok.from_disk.is_empty(), "{ok:?}");
    assert!(ok.refused_kept.is_empty(), "{ok:?}");
    assert_eq!(std::fs::read(kept_path(data.path(), d)).unwrap(), sent);
}

#[tokio::test]
async fn bhavcopy_unzip_bounded() {
    // A tiny zip that claims to expand hugely, and one with several entries: each refused by the
    // zip check naming its own rule, before parse, and nothing is kept.
    let d = day(2026, 3, 5);
    let name = entry(d);
    let bomb = zip(&[Member {
        name: &name,
        data: CSV.as_bytes(),
        declared: Some(1 << 30), // 1 GiB claimed, far over the unzip cap
        deflate: true,
    }]);
    let many = zip(&[
        Member::stored(&name, CSV.as_bytes()),
        Member::stored("second.csv", CSV.as_bytes()),
        Member::stored("third.csv", CSV.as_bytes()),
    ]);
    for (label, body, rule) in [
        ("zip bomb", bomb, "unzips to more than"),
        ("many entries", many, "more than 1 entry"),
    ] {
        let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
        serve(&server, d, 200, body).await;
        let err = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d)
            .await
            .unwrap_err();
        assert_eq!(err.step(), "download", "{label}");
        assert!(err.to_string().contains(rule), "{label}: {err}");
        assert!(
            tree(data.path()).is_empty(),
            "{label}: left {:?}",
            tree(data.path())
        );
    }
}

#[tokio::test]
async fn bhavcopy_timeout_covers_whole_download() {
    // The configured timeout (1 s) is a total: a reply held back for 4 s is cut at about 1 s and
    // reported as the timeout rule, nothing kept. A longer configured timeout lets the same
    // reply through, so the limit comes from config and not a literal. (wiremock delays the whole
    // reply; a header-then-drip body needs a raw-socket server: see the shared list.)
    let d = day(2026, 3, 5);
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    Mock::given(method("GET"))
        .and(path(format!("/{}", zip_name(d))))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(day_zip(d))
                .set_delay(Duration::from_secs(4)),
        )
        .mount(&server)
        .await;
    let started = std::time::Instant::now();
    let err = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d)
        .await
        .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "waited {:?}",
        started.elapsed()
    );
    assert_eq!(err.step(), "download");
    assert!(
        err.to_string().contains("took longer than 1 seconds"),
        "{err}"
    );
    assert!(tree(data.path()).is_empty());

    // A longer configured timeout (8 s) lets the same 4 s reply through: the limit is config.
    let longer = client_with(&server, |c| c.request_timeout_secs = 8);
    let ok = bhavcopy_fetch(&longer, &config_dir(), data.path(), d, d)
        .await
        .unwrap();
    assert_eq!(ok.downloaded, [d], "{ok:?}");
    assert!(ok.from_disk.is_empty(), "{ok:?}");
    assert!(ok.refused_kept.is_empty(), "{ok:?}");
}

#[tokio::test]
async fn bhavcopy_fetch_errors_hold_no_secrets() {
    // The address carries a query token, the replies carry Set-Cookie and a secret-looking
    // body. Display and Debug of every error and of the report show none of them, and no cookie
    // is sent back on the next request.
    const TOKEN: &str = "TOKENVALUE-9f3a";
    const COOKIE: &str = "COOKIEVALUE-77b1";
    let d = day(2026, 3, 5);
    let with_secret_url = |server: &MockServer| {
        client_with(server, |c| {
            c.bhavcopy_url_template.push_str(&format!("?token={TOKEN}"))
        })
    };
    let leaks =
        |text: &str| text.contains(TOKEN) || text.contains(COOKIE) || text.contains("hunter2");

    let answers = [
        (404, Vec::new()),
        (500, COOKIE.as_bytes().to_vec()),
        (200, b"not a zip".to_vec()),
    ];
    for (status, body) in answers {
        let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
        Mock::given(method("GET"))
            .and(path(format!("/{}", zip_name(d))))
            .respond_with(
                ResponseTemplate::new(status)
                    .insert_header("Set-Cookie", format!("sess={COOKIE}"))
                    .set_body_bytes(body),
            )
            .mount(&server)
            .await;
        let err = bhavcopy_fetch(&with_secret_url(&server), &config_dir(), data.path(), d, d)
            .await
            .unwrap_err();
        let (shown, debug) = (err.to_string(), format!("{err:?}"));
        assert!(
            !leaks(&shown) && !leaks(&debug),
            "status {status}: {shown} / {debug}"
        );
    }

    // Off-list address with user info and a password: refused without echoing the password.
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let mut cfg = nse(&server);
    cfg.bhavcopy_url_template = format!(
        "{}/{{yyyymmdd}}.zip?token={TOKEN}",
        server.uri().replace("http://", "https://user:hunter2@")
    );
    let strict = BhavcopyClient::new(&cfg).unwrap();
    let err = bhavcopy_fetch(&strict, &config_dir(), data.path(), d, d)
        .await
        .unwrap_err();
    let (shown, debug) = (err.to_string(), format!("{err:?}"));
    assert!(!leaks(&shown) && !leaks(&debug), "{shown} / {debug}");

    // Good replies that set a cookie: the report shows no secret and the second request has no
    // Cookie header (no cookie store).
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let (d4, d5) = (day(2026, 3, 4), day(2026, 3, 5));
    for x in [d4, d5] {
        Mock::given(method("GET"))
            .and(path(format!("/{}", zip_name(x))))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Set-Cookie", format!("sess={COOKIE}"))
                    .set_body_bytes(day_zip(x)),
            )
            .mount(&server)
            .await;
    }
    let report = bhavcopy_fetch(
        &with_secret_url(&server),
        &config_dir(),
        data.path(),
        d4,
        d5,
    )
    .await
    .unwrap();
    assert_eq!(report.downloaded, [d4, d5], "{report:?}");
    assert!(report.from_disk.is_empty(), "{report:?}");
    assert!(report.refused_kept.is_empty(), "{report:?}");
    assert!(!leaks(&format!("{report:?}")));
    for r in server.received_requests().await.unwrap() {
        assert!(r.headers.get("cookie").is_none(), "a cookie was sent back");
    }
}

// ---- risk-guardian's lines (AC-129): other-day files, failures, no partial success ---------------

fn refused_names(report: &impl std::fmt::Debug) -> String {
    format!("{report:?}")
}

#[tokio::test]
async fn bhavcopy_kept_file_for_another_day_is_refused_on_read() {
    let d = day(2026, 3, 5);
    let other = day(2026, 3, 4);

    // (a) a valid zip of 4 March sitting under the 5 March kept name.
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let file = kept_path(data.path(), d);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let wrong = day_zip(other);
    std::fs::write(&file, &wrong).unwrap();
    serve(&server, d, 200, day_zip(d)).await;
    let outcome = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d).await;
    assert_eq!(std::fs::read(&file).unwrap(), wrong, "never overwritten");
    match outcome {
        Ok(r) => {
            assert!(!r.from_disk.contains(&d), "4 March prices read as 5 March");
            assert!(
                r.downloaded.is_empty(),
                "the day counts as missing, not downloaded over it"
            );
            assert!(
                refused_names(&r).contains(&zip_name(d)),
                "named in refused_kept: {r:?}"
            );
            assert_eq!(r.refused_kept.len(), 1);
        }
        Err(e) => assert!(e.to_string().contains(&zip_name(d)), "names the file: {e}"),
    }

    // (b) a symlink at the 5 March name pointing at a valid zip of 4 March.
    #[cfg(unix)]
    {
        let (server, root) = (MockServer::start().await, tempfile::tempdir().unwrap());
        let data = root.path().join("data");
        let target = root.path().join("other.zip");
        std::fs::write(&target, day_zip(other)).unwrap();
        let file = kept_path(&data, d);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &file).unwrap();
        serve(&server, d, 200, day_zip(d)).await;
        let outcome = bhavcopy_fetch(&client(&server), &config_dir(), &data, d, d).await;
        assert_eq!(std::fs::read(&target).unwrap(), day_zip(other));
        assert!(
            std::fs::symlink_metadata(&file)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        match outcome {
            Ok(r) => {
                assert!(!r.from_disk.contains(&d));
                assert!(r.downloaded.is_empty());
                assert_eq!(r.refused_kept.len(), 1, "{r:?}");
                assert!(
                    refused_names(&r).contains(&zip_name(d)),
                    "named in refused_kept: {r:?}"
                );
            }
            Err(e) => assert!(e.to_string().contains(&zip_name(d)), "names the file: {e}"),
        }
    }
}

#[tokio::test]
async fn bhavcopy_fetch_download_failure_keeps_nothing_and_names_the_day() {
    let d = day(2026, 3, 5);
    let earlier = day(2026, 3, 4);
    // Cases: 404, 503, timeout (reply delayed past request_timeout_secs), refused connection.
    for case in ["404", "503", "timeout", "refused"] {
        let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
        // An earlier day is already kept; it must not be copied or renamed to the 5 March name.
        std::fs::create_dir_all(kept_path(data.path(), earlier).parent().unwrap()).unwrap();
        std::fs::write(kept_path(data.path(), earlier), day_zip(earlier)).unwrap();
        let before = tree(data.path());
        let c = match case {
            "404" | "503" => {
                serve(&server, d, case.parse().unwrap(), Vec::new()).await;
                client(&server)
            }
            "timeout" => {
                Mock::given(method("GET"))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_bytes(day_zip(d))
                            .set_delay(Duration::from_secs(4)),
                    )
                    .mount(&server)
                    .await;
                client(&server)
            }
            _ => {
                let cfg = nse(&server);
                drop(server); // nothing listens on the port any more
                BhavcopyClient::for_loopback(&cfg).unwrap()
            }
        };
        let cfg_dir = config_dir();
        let run = bhavcopy_fetch(&c, &cfg_dir, data.path(), d, d);
        let err = tokio::time::timeout(Duration::from_secs(20), run)
            .await
            .unwrap_or_else(|_| panic!("{case}: not bounded"))
            .expect_err(&format!("{case}: must be Err, never Ok"));
        assert_eq!(err.step(), "download", "{case}: {err}");
        assert!(
            err.to_string().contains("2026-03-05"),
            "{case}: names the day: {err}"
        );
        assert_eq!(tree(data.path()), before, "{case}: tree changed");
        assert!(!kept_path(data.path(), d).exists(), "{case}");
    }
}

#[tokio::test]
async fn bhavcopy_fetch_range_failure_is_an_error_not_a_partial_success() {
    // 4..6 March; 5 answers 404. Day 4 is fetched first and stays; day 6 is never requested.
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let (d4, d5, d6) = (day(2026, 3, 4), day(2026, 3, 5), day(2026, 3, 6));
    serve(&server, d4, 200, day_zip(d4)).await;
    serve(&server, d5, 404, Vec::new()).await;
    serve(&server, d6, 200, day_zip(d6)).await;

    let err = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d4, d6)
        .await
        .expect_err("a missing middle day must be an error, never a partial Ok");
    assert_eq!(err.step(), "download");
    assert!(err.to_string().contains("2026-03-05"), "{err}");

    assert!(
        !requests(&server)
            .await
            .contains(&format!("/{}", zip_name(d6))),
        "6 requested"
    );
    assert!(!kept_path(data.path(), d5).exists());
    assert!(
        !kept_path(data.path(), d6).exists(),
        "a hole behind a newer kept day"
    );
    assert_eq!(
        std::fs::read(kept_path(data.path(), d4)).unwrap(),
        day_zip(d4)
    );
    assert_eq!(
        tree(data.path()),
        [format!("bhavcopy/2026/{}", zip_name(d4))]
    );
}

#[tokio::test]
async fn bhavcopy_fetch_ignores_stray_tmp_and_wrong_year_folder_file() {
    let d = day(2026, 3, 5);
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    serve(&server, d, 200, day_zip(d)).await;
    // A leftover .tmp in the right year folder, and the day file in the wrong year folder.
    let real = kept_path(data.path(), d);
    std::fs::create_dir_all(real.parent().unwrap()).unwrap();
    std::fs::write(real.with_extension("zip.tmp"), day_zip(d)).unwrap();
    let wrong_year = data.path().join("bhavcopy/2025").join(zip_name(d));
    std::fs::create_dir_all(wrong_year.parent().unwrap()).unwrap();
    std::fs::write(&wrong_year, day_zip(d)).unwrap();

    let report = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d)
        .await
        .unwrap();

    // All three fields together: the day was downloaded, nothing was read from disk or refused.
    assert_eq!(report.downloaded, [d]);
    assert!(report.from_disk.is_empty(), "{report:?}");
    assert!(report.refused_kept.is_empty(), "{report:?}");
    assert_eq!(requests(&server).await, [format!("/{}", zip_name(d))]);
    assert_eq!(std::fs::read(&real).unwrap(), day_zip(d));
    assert_eq!(
        std::fs::read(&wrong_year).unwrap(),
        day_zip(d),
        "wrong-year file untouched"
    );
}

#[tokio::test]
async fn bhavcopy_range_year_boundary() {
    // 2025-12-30 (Tue) .. 2026-01-02 (Fri), all trading days in the copied fixture calendar once
    // it covers 2025 too. Each day is kept under the folder of its own year.
    let cfg = tempfile::tempdir().unwrap();
    for e in std::fs::read_dir(config_dir()).unwrap() {
        let p = e.unwrap().path();
        std::fs::copy(&p, cfg.path().join(p.file_name().unwrap())).unwrap();
    }
    let cal = cfg.path().join("calendar.toml");
    let text = std::fs::read_to_string(&cal).unwrap();
    assert!(text.contains("covered_years = [2026]"));
    std::fs::write(
        &cal,
        text.replace("covered_years = [2026]", "covered_years = [2025, 2026]"),
    )
    .unwrap();

    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let days = [
        day(2025, 12, 30),
        day(2025, 12, 31),
        day(2026, 1, 1),
        day(2026, 1, 2),
    ];
    for d in days {
        serve(&server, d, 200, day_zip(d)).await;
    }

    let report = bhavcopy_fetch(&client(&server), cfg.path(), data.path(), days[0], days[3])
        .await
        .unwrap();

    assert_eq!(report.downloaded, days);
    assert!(report.from_disk.is_empty(), "{report:?}");
    assert!(report.refused_kept.is_empty(), "{report:?}");
    let mut want: Vec<String> = days
        .iter()
        .map(|d| format!("bhavcopy/{}/{}", d.format("%Y"), zip_name(*d)))
        .collect();
    want.sort();
    assert_eq!(tree(data.path()), want);
    for d in days {
        assert_eq!(
            std::fs::read(kept_path(data.path(), d)).unwrap(),
            day_zip(d)
        );
    }

    // A second run reads all four from disk, each from its own year folder: 0 requests.
    server.reset().await;
    let again = bhavcopy_fetch(&client(&server), cfg.path(), data.path(), days[0], days[3])
        .await
        .unwrap();
    assert!(requests(&server).await.is_empty());
    assert!(again.downloaded.is_empty(), "{again:?}");
    assert_eq!(again.from_disk, days);
    assert!(again.refused_kept.is_empty(), "{again:?}");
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
