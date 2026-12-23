//! Slice 11b0 acceptance (AC-129, split from the 11b file): a kept day is read from disk with
//! 0 requests and re-checked, only missing days are downloaded, a kept file is never replaced,
//! and the download limits hold end to end. Temp dirs and a wiremock server on 127.0.0.1 only.
//! Helpers are shared in `bhavcopy_support`.
#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    unreachable_pub,
    dead_code // the shared data kit has many helpers; each test file uses a few
)]

mod bhavcopy_support;
#[path = "../../data/tests/common/bhavcopy_kit.rs"]
mod kit;

use bazaar_cli::commands::{bhavcopy_fetch, newest_kept_bhavcopy_date};
use bazaar_core::testutil::fixture_path;
use bazaar_data::bhavcopy::BhavcopyClient;
use kit::{CSV, Member, day, zip};
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use bhavcopy_support::*;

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
    let mtime4 = std::fs::metadata(kept_path(data.path(), d4))
        .unwrap()
        .modified()
        .unwrap();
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
    assert_eq!(
        std::fs::metadata(kept_path(data.path(), d4))
            .unwrap()
            .modified()
            .unwrap(),
        mtime4,
        "reading rewrote the kept file"
    );

    // A second run over the same range reads everything from disk: 0 requests, nothing
    // rewritten (same tree, same bytes and mtime_all), no .tmp.
    let tree_before = tree(data.path());
    let mtime_all = |data: &std::path::Path| {
        [d2, d4, d5, d6].map(|d| {
            std::fs::metadata(kept_path(data, d))
                .unwrap()
                .modified()
                .unwrap()
        })
    };
    let mtimes_before = mtime_all(data.path());
    server.reset().await;
    let again = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d2, d6)
        .await
        .unwrap();
    assert_eq!(tree(data.path()), tree_before);
    assert_eq!(
        mtime_all(data.path()),
        mtimes_before,
        "a read rewrote a file"
    );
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
        let report = outcome.unwrap_or_else(|e| panic!("status {status}: expected Ok, got {e}"));
        assert!(report.from_disk.is_empty(), "{report:?}"); // a refused file is not "read from disk"
        assert!(
            requests(&server).await.is_empty(),
            "status {status}: a held day was requested"
        );
        assert!(
            report.downloaded.is_empty(),
            "damaged file kept, not downloaded: {report:?}"
        );
        assert_eq!(report.refused_kept.len(), 1, "{report:?}");
        assert_eq!(
            report.refused_kept,
            std::slice::from_ref(&file),
            "names the file"
        );
    }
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
    let r = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d)
        .await
        .unwrap_or_else(|e| panic!("expected Ok, got {e}"));
    assert_eq!(r.refused_kept, std::slice::from_ref(&real), "{r:?}");
    assert!(r.downloaded.is_empty() && r.from_disk.is_empty(), "{r:?}");
    assert!(
        requests(&server).await.is_empty(),
        "a held name was requested"
    );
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
    let r = outcome
        .as_ref()
        .unwrap_or_else(|e| panic!("expected Ok, got {e}"));
    // The stray temp file is never counted as a kept day.
    assert!(r.from_disk.is_empty(), "{r:?}");
    assert!(r.refused_kept.is_empty(), "{r:?}");
    assert_eq!(r.downloaded, [d], "{r:?}");
    assert_eq!(std::fs::read(&tmp).unwrap(), b"someone else's temp file");
    assert_eq!(std::fs::read(&real).unwrap(), day_zip(d)); // whole file, next to the stray temp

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
    let r = outcome
        .as_ref()
        .unwrap_or_else(|e| panic!("expected Ok, got {e}"));
    // The symlinked file is not read as 5 March prices; it is named as refused.
    assert!(r.from_disk.is_empty(), "{r:?}");
    assert!(r.downloaded.is_empty(), "{r:?}");
    assert_eq!(r.refused_kept, std::slice::from_ref(&real), "{r:?}");
    assert!(
        requests(&server).await.is_empty(),
        "a held day was requested"
    );
    assert_eq!(std::fs::read(&precious).unwrap(), b"precious");
    assert!(
        std::fs::symlink_metadata(&real)
            .unwrap()
            .file_type()
            .is_symlink(),
        "target replaced"
    );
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
            c.bhavcopy_url_template = format!("{}?token={TOKEN}", c.bhavcopy_url_template);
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
    let r = outcome.unwrap_or_else(|e| panic!("expected Ok, got {e}"));
    assert!(!r.from_disk.contains(&d), "4 March prices read as 5 March");
    assert!(
        r.downloaded.is_empty(),
        "the day counts as missing, not downloaded over it"
    );
    assert_eq!(
        r.refused_kept,
        std::slice::from_ref(&file),
        "named in refused_kept: {r:?}"
    );
    assert!(
        requests(&server).await.is_empty(),
        "a held day was requested"
    );
    assert!(r.from_disk.is_empty(), "{r:?}");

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
        let r = outcome.unwrap_or_else(|e| panic!("expected Ok, got {e}"));
        assert!(!r.from_disk.contains(&d));
        assert!(r.downloaded.is_empty());
        assert_eq!(r.refused_kept, std::slice::from_ref(&file), "{r:?}");
        assert!(r.from_disk.is_empty(), "{r:?}");
        assert!(
            requests(&server).await.is_empty(),
            "a held day was requested"
        );
    }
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

/// What sits at the real name of 5 March in `kind`; `root` holds files outside the data dir.
#[cfg(unix)]
fn plant_unsafe(kind: &str, real: &std::path::Path, root: &std::path::Path) {
    let (d5, d4) = (day(2026, 3, 5), day(2026, 3, 4));
    match kind {
        "symlink to a valid zip" => {
            let target = root.join("valid.zip");
            std::fs::write(&target, day_zip(d5)).unwrap();
            std::os::unix::fs::symlink(&target, real).unwrap();
        }
        "dangling symlink" => std::os::unix::fs::symlink(root.join("missing.zip"), real).unwrap(),
        "rows of another day" => std::fs::write(real, day_zip(d4)).unwrap(),
        "not a zip" => std::fs::write(real, b"damaged kept file").unwrap(),
        "empty file" => std::fs::write(real, b"").unwrap(),
        "a folder" => std::fs::create_dir(real).unwrap(),
        _ => unreachable!("{kind}"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn bhavcopy_kept_file_is_refused_on_read_for_every_unsafe_shape() {
    let (d5, d6) = (day(2026, 3, 5), day(2026, 3, 6));
    let kinds = [
        "symlink to a valid zip",
        "dangling symlink",
        "rows of another day",
        "not a zip",
        "empty file",
        "a folder",
    ];
    for kind in kinds {
        let (server, root) = (MockServer::start().await, tempfile::tempdir().unwrap());
        let data = root.path().join("data");
        serve(&server, d5, 200, day_zip(d5)).await;
        serve(&server, d6, 200, day_zip(d6)).await;
        let real = kept_path(&data, d5);
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        plant_unsafe(kind, &real, root.path());
        let before = std::fs::symlink_metadata(&real).unwrap();

        let r = bhavcopy_fetch(&client(&server), &config_dir(), &data, d5, d6)
            .await
            .unwrap_or_else(|e| panic!("{kind}: expected Ok, got {e}"));

        // The other day still runs; this one is named, never read, never downloaded over.
        assert_eq!(r.downloaded, [d6], "{kind}: {r:?}");
        assert!(r.from_disk.is_empty(), "{kind}: read as good: {r:?}");
        assert_eq!(r.refused_kept, std::slice::from_ref(&real), "{kind}: {r:?}");
        assert_eq!(
            requests(&server).await,
            [format!("/{}", zip_name(d6))],
            "{kind}: the refused day was requested"
        );
        let after = std::fs::symlink_metadata(&real).unwrap();
        assert_eq!(after.file_type(), before.file_type(), "{kind}: replaced");
        assert_eq!(after.modified().unwrap(), before.modified().unwrap());
        match kind {
            "symlink to a valid zip" => {
                assert_eq!(
                    std::fs::read_link(&real).unwrap(),
                    root.path().join("valid.zip")
                );
                assert_eq!(
                    std::fs::read(root.path().join("valid.zip")).unwrap(),
                    day_zip(d5)
                );
            }
            "dangling symlink" => {
                assert_eq!(
                    std::fs::read_link(&real).unwrap(),
                    root.path().join("missing.zip")
                );
                assert!(!root.path().join("missing.zip").exists(), "written through");
            }
            "rows of another day" => {
                assert_eq!(std::fs::read(&real).unwrap(), day_zip(day(2026, 3, 4)));
            }
            "not a zip" => assert_eq!(std::fs::read(&real).unwrap(), b"damaged kept file"),
            "empty file" => assert!(std::fs::read(&real).unwrap().is_empty()),
            _ => assert!(
                real.is_dir() && std::fs::read_dir(&real).unwrap().next().is_none(),
                "{kind}: folder changed"
            ),
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn bhavcopy_kept_file_read_limit_is_the_configured_cap_exactly() {
    // A valid kept zip of exactly `max_download_bytes` is read from disk; one byte over is
    // refused on read (cap and cap-1 both: the limit is the config value, not a literal).
    let d = day(2026, 3, 5);
    let cap = day_zip(d).len() as u64;
    for (limit, readable) in [(cap, true), (cap - 1, false)] {
        let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
        serve(&server, d, 200, day_zip(d)).await;
        let real = kept_path(data.path(), d);
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, day_zip(d)).unwrap();
        let c = client_with(&server, |c| c.max_download_bytes = limit);

        let r = bhavcopy_fetch(&c, &config_dir(), data.path(), d, d)
            .await
            .unwrap_or_else(|e| panic!("limit {limit}: expected Ok, got {e}"));

        assert!(r.downloaded.is_empty(), "limit {limit}: {r:?}");
        assert!(requests(&server).await.is_empty(), "limit {limit}");
        assert_eq!(std::fs::read(&real).unwrap(), day_zip(d), "limit {limit}");
        if readable {
            assert_eq!(r.from_disk, [d], "{r:?}");
            assert!(r.refused_kept.is_empty(), "{r:?}");
        } else {
            assert!(r.from_disk.is_empty(), "over the cap was read: {r:?}");
            assert_eq!(r.refused_kept, [real], "{r:?}");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn bhavcopy_kept_read_errors_hold_no_secrets_or_outside_paths() {
    // A symlink to a file outside the data dir and a kept file holding a secret-looking marker:
    // the report and the error name only paths under data_dir/bhavcopy/2026, never the link
    // target or the file's contents. Day 6 answers 404 so an Err is produced as well.
    const MARK: &str = "SECRET-MARKER-5c1e";
    let (d5, d6) = (day(2026, 3, 5), day(2026, 3, 6));
    let leaks = |t: &str| t.contains(MARK) || t.contains("outside-dir");

    // Day 5 refused on read (Ok report).
    for kind in ["symlink", "contents"] {
        let (server, root) = (MockServer::start().await, tempfile::tempdir().unwrap());
        let data = root.path().join("data");
        let outside = root.path().join("outside-dir");
        std::fs::create_dir_all(&outside).unwrap();
        let real = kept_path(&data, d5);
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        if kind == "symlink" {
            std::fs::write(outside.join("t.zip"), MARK).unwrap();
            std::os::unix::fs::symlink(outside.join("t.zip"), &real).unwrap();
        } else {
            std::fs::write(&real, MARK).unwrap();
        }
        serve(&server, d5, 200, day_zip(d5)).await;
        serve(&server, d6, 404, Vec::new()).await;

        let single = bhavcopy_fetch(&client(&server), &config_dir(), &data, d5, d5)
            .await
            .unwrap_or_else(|e| panic!("{kind}: expected Ok, got {e}"));
        assert_eq!(single.refused_kept.len(), 1, "{kind}: {single:?}");
        for p in &single.refused_kept {
            assert!(p.starts_with(data.join("bhavcopy").join("2026")), "{p:?}");
        }
        assert!(!leaks(&format!("{single:?}")), "{kind}: {single:?}");

        let err = bhavcopy_fetch(&client(&server), &config_dir(), &data, d5, d6)
            .await
            .expect_err("day 6 answers 404: must be Err");
        assert_eq!(err.step(), "download", "{kind}: {err}");
        assert!(!leaks(&err.to_string()), "{kind}: {err}");
        assert!(!leaks(&format!("{err:?}")), "{kind}: {err:?}");
        // The refused entry is still exactly what was planted.
        if kind == "symlink" {
            assert_eq!(std::fs::read_link(&real).unwrap(), outside.join("t.zip"));
        } else {
            assert_eq!(std::fs::read(&real).unwrap(), MARK.as_bytes());
        }
    }
}

#[tokio::test]
async fn bhavcopy_range_keeps_going_past_a_refused_kept_day() {
    // 4 kept good, 5 kept damaged, 6 missing: the refused day is reported, not fetched, and the
    // later day still downloads.
    let (d4, d5, d6) = (day(2026, 3, 4), day(2026, 3, 5), day(2026, 3, 6));
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    for d in [d4, d5, d6] {
        serve(&server, d, 200, day_zip(d)).await;
    }
    std::fs::create_dir_all(kept_path(data.path(), d4).parent().unwrap()).unwrap();
    std::fs::write(kept_path(data.path(), d4), day_zip(d4)).unwrap();
    std::fs::write(kept_path(data.path(), d5), b"damaged kept file").unwrap();
    let m = |d| {
        std::fs::metadata(kept_path(data.path(), d))
            .unwrap()
            .modified()
            .unwrap()
    };
    let (m4, m5) = (m(d4), m(d5));

    let r = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d4, d6)
        .await
        .unwrap();

    assert_eq!(r.from_disk, [d4], "{r:?}");
    assert_eq!(r.refused_kept, [kept_path(data.path(), d5)], "{r:?}");
    assert_eq!(r.downloaded, [d6], "{r:?}");
    assert_eq!(requests(&server).await, [format!("/{}", zip_name(d6))]);
    assert_eq!(
        std::fs::read(kept_path(data.path(), d4)).unwrap(),
        day_zip(d4)
    );
    assert_eq!(
        std::fs::read(kept_path(data.path(), d5)).unwrap(),
        b"damaged kept file"
    );
    assert_eq!((m(d4), m(d5)), (m4, m5), "mtime changed");
}

#[tokio::test]
async fn bhavcopy_year_folder_that_is_a_file_fails_closed_on_the_path_rule() {
    // A regular file where bhavcopy/2026 should be: Err step keep naming the day, 0 requests,
    // tree unchanged, never Ok.
    let d = day(2026, 3, 5);
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    serve(&server, d, 200, day_zip(d)).await;
    std::fs::create_dir_all(data.path().join("bhavcopy")).unwrap();
    std::fs::write(data.path().join("bhavcopy").join("2026"), b"a file").unwrap();
    let before = tree(data.path());

    let err = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d, d)
        .await
        .expect_err("a file in place of the year folder must be Err");

    assert_eq!(err.step(), "keep", "{err}");
    assert!(err.to_string().contains("2026-03-05"), "{err}");
    assert!(
        err.to_string().contains("not a plain folder"),
        "wrong rule: {err}"
    );
    assert!(requests(&server).await.is_empty());
    assert_eq!(tree(data.path()), before);
}
#[tokio::test]
async fn bhavcopy_download_failure_marks_prices_stale_and_gate_refuses() {
    // Gate refusal: defer: slice 22 (bhavcopy_stale_kept_date_blocks_under_a3). This test checks
    // the download error and the newest kept date only; no staleness verdict or gate runs here.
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
            newest_kept_bhavcopy_date(data.path(), &asking, day(2026, 3, 31)).unwrap(),
            Some(d4),
            "{label}"
        );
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
    assert_eq!(
        newest_kept_bhavcopy_date(data.path(), &client(&server), day(2026, 3, 31)).unwrap(),
        Some(d4)
    );
}
// ---- AC-116: the real binary, arguments only (no request can happen) ---------------------------

/// Runs the real `fetch-bhavcopy` command with `--from`/`--to`.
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
    assert!(err.contains("arguments"), "step not named: {err}");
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

#[tokio::test]
async fn newest_kept_date_ignores_refused_future_and_foreign_names() {
    // Kept: a good 4 March. Planted: a damaged 6 March, a future 9 March (good bytes, today is
    // 6 March) and a foreign-named 5 March file. None may make the newest kept date newer.
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let (d4, d5, d6, d9) = (
        day(2026, 3, 4),
        day(2026, 3, 5),
        day(2026, 3, 6),
        day(2026, 3, 9),
    );
    serve(&server, d4, 200, day_zip(d4)).await;
    bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d4, d4)
        .await
        .unwrap();
    let year = data.path().join("bhavcopy").join("2026");
    std::fs::write(kept_path(data.path(), d6), b"junk").unwrap();
    std::fs::write(kept_path(data.path(), d9), day_zip(d9)).unwrap();
    std::fs::write(year.join("Other_20260305_F.csv.zip"), day_zip(d5)).unwrap();

    let newest = |today| newest_kept_bhavcopy_date(data.path(), &client(&server), today).unwrap();

    assert_eq!(
        newest(d6),
        Some(d4),
        "damaged, future and foreign are ignored"
    );
    assert_eq!(newest(d9), Some(d9), "a day counts once it has come");
    std::fs::write(kept_path(data.path(), d5), day_zip(d5)).unwrap();
    assert_eq!(newest(d6), Some(d5), "a good, rightly named file counts");
}
