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
    dead_code
)]

mod bhavcopy_support;
#[path = "../../data/tests/common/bhavcopy_kit.rs"]
mod kit;

use bazaar_cli::commands::bhavcopy_fetch; // assumed
use bazaar_data::bhavcopy::BhavcopyClient;
use kit::{CSV, Member, day, zip};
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
        let report = outcome.unwrap_or_else(|e| panic!("status {status}: expected Ok, got {e}"));
        assert!(!report.from_disk.contains(&d)); // a refused file is not "read from disk"
        assert!(
            report.downloaded.is_empty(),
            "damaged file kept, not downloaded: {report:?}"
        );
        assert_eq!(report.refused_kept.len(), 1, "{report:?}");
        let text = report
            .refused_kept // assumed
            .iter()
            .map(|p| p.display().to_string())
            .collect::<String>();
        assert!(text.contains(&zip_name(d)), "names the file: {text}");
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
    assert!(!r.from_disk.contains(&d), "{r:?}");
    assert!(r.downloaded.is_empty(), "{r:?}");
    assert_eq!(r.refused_kept.len(), 1, "{r:?}");
    assert!(refused_names(r).contains(&zip_name(d)), "{r:?}");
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
    assert!(
        refused_names(&r).contains(&zip_name(d)),
        "named in refused_kept: {r:?}"
    );
    assert_eq!(r.refused_kept.len(), 1);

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
        assert_eq!(r.refused_kept.len(), 1, "{r:?}");
        assert!(
            refused_names(&r).contains(&zip_name(d)),
            "named in refused_kept: {r:?}"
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
