//! Slice 11b0b acceptance (AC-519, split from the 11b file): range download into the kept-file
//! folder `<data_dir>/bhavcopy/<yyyy>/`, atomic and byte-identical keeps, failures keep nothing,
//! path and host rules. Temp dirs and a wiremock server on 127.0.0.1 only. Helpers are shared in
//! `bhavcopy_support`.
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
use chrono::NaiveDate;
use kit::{CSV, Member, day, zip};
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use bhavcopy_support::*;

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
            tree_all(data.path()).is_empty(),
            "left: {:?}",
            tree_all(data.path())
        );
    }
}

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
        let err = bhavcopy_fetch(&client(&server), &config_dir(), &data, d, d)
            .await
            .expect_err(&format!("{name}: a hostile entry name must be refused"));
        assert_eq!(err.step(), "download", "{name}: {err}");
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
            err.to_string()
                .contains("path rule: kept folder is not a plain folder"),
            "names the path rule: {err}"
        );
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
            "host is not in nse.allowed_hosts",
        ),
        (
            "plain http",
            "127.0.0.1",
            uri.clone(),
            "only https is allowed",
        ),
        (
            "user info",
            "127.0.0.1",
            uri.replace("http://", "https://user:pw@"),
            "a login in the address is not allowed",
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
        assert_eq!(err.step(), "download", "{label}: {err}");
        assert!(err.to_string().contains(rule), "{label}: {err}");
        assert!(
            requests(&server).await.is_empty(),
            "{label}: a request went out"
        );
        assert!(tree_all(data.path()).is_empty(), "{label}");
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
    assert!(tree_all(data.path()).is_empty());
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

// ---- TEMPORARY (11b0b only): anything at a day's real name fails closed until 11b0 ------------
// Slice 11b0 replaces this behaviour with the re-checked read from disk; the 11b0 tester branch
// deletes both tests below (see the 11b0 list). Names are on the 11b0b list.

const KEPT: &str = "a file is already kept under this name";

#[cfg(unix)]
#[tokio::test]
async fn bhavcopy_fetch_fails_closed_on_existing_name() {
    // A valid zip, a corrupt file and a symlink to a valid zip of another day, each already at
    // the real name: Err step "keep" naming the day and the rule, no request, entry unchanged.
    let d = day(2026, 3, 5);
    let other = day(2026, 3, 4);
    for case in ["valid zip", "corrupt file", "symlink to another day"] {
        let (server, root) = (MockServer::start().await, tempfile::tempdir().unwrap());
        let data = root.path().join("data");
        serve(&server, d, 200, day_zip(d)).await;
        let real = kept_path(&data, d);
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        let elsewhere = root.path().join("elsewhere.zip");
        match case {
            "valid zip" => std::fs::write(&real, day_zip(d)).unwrap(),
            "corrupt file" => std::fs::write(&real, b"damaged kept file").unwrap(),
            _ => {
                std::fs::write(&elsewhere, day_zip(other)).unwrap();
                std::os::unix::fs::symlink(&elsewhere, &real).unwrap();
            }
        }
        let before = tree(&data);
        let mtime = std::fs::symlink_metadata(&real)
            .unwrap()
            .modified()
            .unwrap();

        let err = bhavcopy_fetch(&client(&server), &config_dir(), &data, d, d)
            .await
            .expect_err(&format!("{case}: must be Err, never Ok"));

        assert_eq!(err.step(), "keep", "{case}: {err}");
        assert!(err.to_string().contains("2026-03-05"), "{case}: {err}");
        assert!(err.to_string().contains(KEPT), "{case}: wrong rule: {err}");
        assert!(
            requests(&server).await.is_empty(),
            "{case}: a request went out"
        );
        assert_eq!(tree(&data), before, "{case}: tree changed");
        let after = std::fs::symlink_metadata(&real).unwrap();
        assert_eq!(after.modified().unwrap(), mtime, "{case}: touched");
        match case {
            "valid zip" => assert_eq!(std::fs::read(&real).unwrap(), day_zip(d)),
            "corrupt file" => assert_eq!(std::fs::read(&real).unwrap(), b"damaged kept file"),
            _ => {
                assert!(after.file_type().is_symlink(), "{case}: replaced");
                assert_eq!(std::fs::read_link(&real).unwrap(), elsewhere);
                assert_eq!(std::fs::read(&elsewhere).unwrap(), day_zip(other));
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn bhavcopy_fetch_fails_closed_on_dangling_symlink_at_name() {
    // A symlink whose target does not exist is still "something at the name": Err step "keep",
    // no request, the link untouched and its target never created.
    let d = day(2026, 3, 5);
    let (server, root) = (MockServer::start().await, tempfile::tempdir().unwrap());
    let data = root.path().join("data");
    serve(&server, d, 200, day_zip(d)).await;
    let real = kept_path(&data, d);
    std::fs::create_dir_all(real.parent().unwrap()).unwrap();
    let missing = root.path().join("missing.zip");
    std::os::unix::fs::symlink(&missing, &real).unwrap();

    let err = bhavcopy_fetch(&client(&server), &config_dir(), &data, d, d)
        .await
        .expect_err("a dangling link must be Err, never Ok");

    assert_eq!(err.step(), "keep", "{err}");
    assert!(err.to_string().contains("2026-03-05"), "{err}");
    assert!(err.to_string().contains(KEPT), "wrong rule: {err}");
    assert!(requests(&server).await.is_empty(), "a request went out");
    let meta = std::fs::symlink_metadata(&real).unwrap();
    assert!(meta.file_type().is_symlink(), "replaced");
    assert_eq!(std::fs::read_link(&real).unwrap(), missing);
    assert!(!missing.exists(), "written through the link");
}

#[tokio::test]
async fn bhavcopy_fetch_existing_name_fails_closed_until_recheck() {
    // A folder at the real name, and a range 4..6 with day 5 kept: Err naming 2026-03-05,
    // never Ok (so the day is never in from_disk unchecked); day 6 is neither requested nor
    // kept (no hole behind a newer kept day); day 4 stays byte-identical.
    let (d4, d5, d6) = (day(2026, 3, 4), day(2026, 3, 5), day(2026, 3, 6));

    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    serve(&server, d5, 200, day_zip(d5)).await;
    let real = kept_path(data.path(), d5);
    std::fs::create_dir_all(&real).unwrap();
    let before = tree(data.path());
    let err = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d5, d5)
        .await
        .expect_err("a folder at the real name must be Err");
    assert_eq!(err.step(), "keep", "{err}");
    assert!(err.to_string().contains("2026-03-05"), "{err}");
    assert!(err.to_string().contains(KEPT), "{err}");
    assert!(requests(&server).await.is_empty(), "a request went out");
    assert!(real.is_dir(), "folder replaced");
    assert_eq!(tree(data.path()), before);

    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    for d in [d4, d5, d6] {
        serve(&server, d, 200, day_zip(d)).await;
    }
    let kept5 = kept_path(data.path(), d5);
    std::fs::create_dir_all(kept5.parent().unwrap()).unwrap();
    std::fs::write(&kept5, day_zip(d5)).unwrap();
    let err = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), d4, d6)
        .await
        .expect_err("a kept day 5 must stop the range with Err, never Ok");
    assert_eq!(err.step(), "keep", "{err}");
    assert!(err.to_string().contains("2026-03-05"), "{err}");
    assert!(err.to_string().contains(KEPT), "{err}");
    let asked = requests(&server).await;
    assert!(
        !asked.contains(&format!("/{}", zip_name(d5))),
        "5 requested"
    );
    assert!(
        !asked.contains(&format!("/{}", zip_name(d6))),
        "6 requested"
    );
    assert!(
        !kept_path(data.path(), d6).exists(),
        "a hole behind a newer kept day"
    );
    assert_eq!(
        std::fs::read(&kept5).unwrap(),
        day_zip(d5),
        "day 5 replaced"
    );
    assert_eq!(
        std::fs::read(kept_path(data.path(), d4)).unwrap(),
        day_zip(d4)
    );
}

// ---- Data rules (quant-reviewer): which days are asked for, and what is refused up front ----

/// The fixture calendar copied into `dir` with `edit` applied to its text.
fn calendar_copy(dir: &std::path::Path, edit: impl FnOnce(String) -> String) {
    let text = std::fs::read_to_string(config_dir().join("calendar.toml")).unwrap();
    std::fs::write(dir.join("calendar.toml"), edit(text)).unwrap();
}

#[tokio::test]
async fn bhavcopy_fetch_requests_only_trading_days_of_the_config_calendar() {
    // Mon 2026-03-02 ..= Mon 2026-03-09, EVERY date served a valid zip, so a code that asks for
    // the holiday (03-03) or the weekend (03-07, 03-08) would happily keep them.
    let (from, to) = (day(2026, 3, 2), day(2026, 3, 9));
    let all: Vec<_> = (2..=9).map(|n| day(2026, 3, n)).collect();

    // Case 1: the fixture calendar (holiday 03-03).
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    for d in &all {
        serve(&server, *d, 200, day_zip(*d)).await;
    }
    let report = bhavcopy_fetch(&client(&server), &config_dir(), data.path(), from, to)
        .await
        .unwrap();
    let want: Vec<_> = [2, 4, 5, 6, 9].iter().map(|n| day(2026, 3, *n)).collect();
    assert_eq!(report.downloaded, want, "downloaded, in order");
    assert!(report.from_disk.is_empty(), "{report:?}");
    assert!(report.refused_kept.is_empty(), "{report:?}");
    let mut paths: Vec<_> = want.iter().map(|d| format!("/{}", zip_name(*d))).collect();
    paths.sort();
    assert_eq!(requests(&server).await, paths, "only those days requested");
    let mut files: Vec<_> = want
        .iter()
        .map(|d| format!("bhavcopy/2026/{}", zip_name(*d)))
        .collect();
    files.sort();
    assert_eq!(tree(data.path()), files);
    for d in &want {
        assert_eq!(
            std::fs::read(kept_path(data.path(), *d)).unwrap(),
            day_zip(*d),
            "{d}"
        );
    }

    // Case 2: the holiday moved to 03-05 in a copied config dir: the days follow the file.
    let cfg = tempfile::tempdir().unwrap();
    calendar_copy(cfg.path(), |t| t.replace("2026-03-03", "2026-03-05"));
    let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
    for d in &all {
        serve(&server, *d, 200, day_zip(*d)).await;
    }
    let report = bhavcopy_fetch(&client(&server), cfg.path(), data.path(), from, to)
        .await
        .unwrap();
    let want: Vec<_> = [2, 3, 4, 6, 9].iter().map(|n| day(2026, 3, *n)).collect();
    assert_eq!(
        report.downloaded, want,
        "calendar must come from config_dir"
    );
    let asked = requests(&server).await;
    assert!(asked.contains(&format!("/{}", zip_name(day(2026, 3, 3)))));
    assert!(!asked.contains(&format!("/{}", zip_name(day(2026, 3, 5)))));
    assert_eq!(asked.len(), 5, "{asked:?}");
}

#[tokio::test]
async fn bhavcopy_fetch_refuses_bad_arguments_and_calendar_before_any_request() {
    // Each case: every date served 200, yet no request, and nothing at all made under data_dir
    // (tree_all lists folders; `tree` skips empty ones).
    let ok_range = (day(2026, 3, 4), day(2026, 3, 5));
    let no_calendar = tempfile::tempdir().unwrap();
    let placeholder = tempfile::tempdir().unwrap();
    calendar_copy(placeholder.path(), |t| {
        t.replace("verified_on = \"2026-01-05\"\n", "placeholder = true\n")
    });
    let fixture = config_dir();
    let cases: [(&str, &std::path::Path, (NaiveDate, NaiveDate), &str); 4] = [
        (
            "from after to",
            &fixture,
            (day(2026, 3, 6), day(2026, 3, 5)),
            "arguments",
        ),
        ("no calendar.toml", no_calendar.path(), ok_range, "config"),
        (
            "placeholder calendar",
            placeholder.path(),
            ok_range,
            "config",
        ),
        (
            "year outside covered_years",
            &fixture,
            (day(2027, 1, 4), day(2027, 1, 5)),
            "config",
        ),
    ];
    for (case, cfg, (from, to), step) in cases {
        let (server, data) = (MockServer::start().await, tempfile::tempdir().unwrap());
        for n in 1..=31 {
            for (y, m) in [(2026, 3), (2027, 1)] {
                let d = day(y, m, n);
                serve(&server, d, 200, day_zip(d)).await;
            }
        }
        let res = bhavcopy_fetch(&client(&server), cfg, data.path(), from, to).await;
        let err = res.expect_err(&format!("{case}: must be Err, never an empty Ok"));
        assert_eq!(err.step(), step, "{case}: wrong rule: {err}");
        assert!(
            requests(&server).await.is_empty(),
            "{case}: a request went out"
        );
        assert!(
            tree_all(data.path()).is_empty(),
            "{case}: something was made: {:?}",
            tree_all(data.path())
        );
    }
}
