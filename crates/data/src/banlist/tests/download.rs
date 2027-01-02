//! Slice 12 acceptance tests for the ban list address and download (AC-1201, AC-1202,
//! AC-1206, AC-1207). Mock servers on 127.0.0.1 only; nothing is written anywhere.
//! Wire from `banlist/mod.rs` with `#[cfg(test)] #[path = "tests/download.rs"] mod acceptance;`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::items_after_statements,
    unreachable_pub,
    dead_code
)]

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use bazaar_core::config::NseSection;
use chrono::NaiveDate;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{BanListClient, BanListError, BanListFile, banlist_url};
use crate::bhavcopy::{BhavcopyError, bhavcopy_url};

const PATH: &str = "/ban_05032026.csv";
const BODY: &str = "Securities in Ban For the Trade Date 05-MAR-2026:\n1,ALPHA\n2,BRAVO\n";

fn day() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()
}

fn cfg(base: &str) -> NseSection {
    NseSection {
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        bhavcopy_url_template: format!("{base}/cm/{{yyyymmdd}}.zip"),
        banlist_url_template: format!("{base}/ban_{{ddmmyyyy}}.csv"),
        request_timeout_secs: 5,
        max_download_bytes: 1 << 20,
    }
}

fn prod(template: &str) -> NseSection {
    NseSection {
        allowed_hosts: vec!["nsearchives.nseindia.com".to_owned()],
        bhavcopy_url_template: "https://nsearchives.nseindia.com/cm/{yyyymmdd}.zip".to_owned(),
        banlist_url_template: template.to_owned(),
        request_timeout_secs: 5,
        max_download_bytes: 1 << 20,
    }
}

async fn serve(reply: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(PATH))
        .respond_with(reply)
        .mount(&server)
        .await;
    server
}

fn ok(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_bytes(body.as_bytes().to_vec())
}

async fn requests(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

async fn fetch(config: &NseSection) -> Result<BanListFile, BanListError> {
    BanListClient::for_loopback_test(config)?
        .download(day())
        .await
}

async fn failed(config: &NseSection) -> BanListError {
    fetch(config).await.expect_err("must fail")
}

/// Sends `reply`, then keeps the socket open for `hold`.
fn raw_server(reply: Vec<u8>, hold: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let _ = socket.read(&mut [0; 4096]);
        let _ = socket.write_all(&reply);
        thread::sleep(hold);
    });
    base
}

// ---- AC-1201 ----

#[test]
fn banlist_url_fills_trade_date() {
    let url = banlist_url(
        &prod("https://nsearchives.nseindia.com/content/fo/fo_secban_{ddmmyyyy}.csv"),
        day(),
    )
    .unwrap();
    assert_eq!(
        url.as_str(),
        "https://nsearchives.nseindia.com/content/fo/fo_secban_05032026.csv"
    );
    // Day and month are not swapped and single digits are padded.
    let other = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let url = banlist_url(&prod("https://nsearchives.nseindia.com/{ddmmyyyy}"), other).unwrap();
    assert_eq!(url.path(), "/01122026");
}

#[test]
fn banlist_url_refuses_other_hosts_and_schemes() {
    let cases = [
        "http://nsearchives.nseindia.com/{ddmmyyyy}.csv",
        "https://evil.example.com/{ddmmyyyy}.csv",
        "https://nsearchives.nseindia.com.evil.example.com/{ddmmyyyy}.csv",
        "https://user:pw@nsearchives.nseindia.com/{ddmmyyyy}.csv",
        "https://user@nsearchives.nseindia.com/{ddmmyyyy}.csv",
        "https://nsearchives.nseindia.com:8443/{ddmmyyyy}.csv",
        "ftp://nsearchives.nseindia.com/{ddmmyyyy}.csv",
        "not a web address {ddmmyyyy}",
    ];
    for template in cases {
        let e = banlist_url(&prod(template), day()).expect_err(template);
        assert!(
            matches!(e, BanListError::DisallowedUrl { .. }),
            "{template}: {e:?}"
        );
    }
    // Each rule names a different reason, so removing one guard changes the answer.
    let reason = |t: &str| match banlist_url(&prod(t), day()) {
        Err(BanListError::DisallowedUrl { reason }) => reason,
        other => panic!("{other:?}"),
    };
    let reasons = [
        reason(cases[0]),
        reason(cases[1]),
        reason(cases[3]),
        reason(cases[5]),
    ];
    for (i, a) in reasons.iter().enumerate() {
        for b in &reasons[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

#[tokio::test]
async fn banlist_url_refusal_sends_no_request() {
    let server = serve(ok(BODY)).await;
    let mut config = cfg(&server.uri());
    config.allowed_hosts = vec!["nsearchives.nseindia.com".to_owned()];
    let e = failed(&config).await;
    assert!(matches!(e, BanListError::DisallowedUrl { .. }), "{e:?}");
    assert_eq!(requests(&server).await, 0);
    // The production client refuses plain http before sending.
    let e = match BanListClient::new(&cfg(&server.uri())) {
        Err(e) => e,
        Ok(c) => c.download(day()).await.expect_err("http refused"),
    };
    assert!(matches!(e, BanListError::DisallowedUrl { .. }), "{e:?}");
    assert_eq!(requests(&server).await, 0);
}

/// Production sources of one module, tests left out.
fn sources(dir: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() && !path.ends_with("tests") {
                walk(&path, out);
            } else if path.extension().is_some_and(|x| x == "rs") {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(dir),
        &mut out,
    );
    out
}

#[test]
fn bhavcopy_and_banlist_share_one_address_check() {
    // Behaviour: the same bad host is refused with the same reason by both.
    let mut config = prod("https://evil.example.com/{ddmmyyyy}.csv");
    config.bhavcopy_url_template = "https://evil.example.com/{yyyymmdd}.zip".to_owned();
    let ban = match banlist_url(&config, day()) {
        Err(BanListError::DisallowedUrl { reason }) => reason,
        other => panic!("{other:?}"),
    };
    let bhav = match bhavcopy_url(&config, day()) {
        Err(BhavcopyError::DisallowedUrl { reason }) => reason,
        other => panic!("{other:?}"),
    };
    assert_eq!(ban, bhav);
    // Source: the check text lives once, in nse_archive.rs, and neither client copies it.
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/nse_archive.rs");
    let text = fs::read_to_string(&archive).expect("nse_archive.rs must exist");
    let checks = [
        "only https is allowed",
        "host is not in nse.allowed_hosts",
        "a login in the address",
    ];
    for check in checks {
        assert!(
            text.contains(check),
            "nse_archive.rs lacks the check: {check}"
        );
    }
    for dir in ["bhavcopy", "banlist"] {
        let files = sources(dir);
        assert!(!files.is_empty(), "test bug: no sources in {dir}");
        for file in files {
            let text = fs::read_to_string(&file).unwrap();
            for copy in checks {
                assert!(
                    !text.contains(copy),
                    "{} repeats the check: {copy}",
                    file.display()
                );
            }
        }
    }
}

// ---- AC-1202 ----

#[tokio::test]
async fn banlist_download_returns_symbols_with_one_plain_request() {
    let server = serve(ok(BODY)).await;
    let f = fetch(&cfg(&server.uri())).await.unwrap();
    assert_eq!(f.trade_date, day());
    assert_eq!(f.symbols, ["ALPHA", "BRAVO"]);
    let seen = server.received_requests().await.unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].url.path(), PATH);
    assert_eq!(seen[0].url.query(), None);
    for header in ["authorization", "cookie", "x-kite-version", "referer"] {
        assert!(!seen[0].headers.contains_key(header), "{header}");
    }
}

#[tokio::test]
async fn banlist_404_is_not_published_never_empty() {
    let server = serve(ResponseTemplate::new(404)).await;
    let e = failed(&cfg(&server.uri())).await;
    assert!(
        matches!(e, BanListError::NotPublished { date } if date == day()),
        "{e:?}"
    );
    assert_eq!(requests(&server).await, 1);
    // A 200 with an empty body is the parser's refusal, not an empty list.
    let server = serve(ok("")).await;
    let e = failed(&cfg(&server.uri())).await;
    assert!(matches!(e, BanListError::EmptyBody), "{e:?}");
}

#[tokio::test]
async fn banlist_other_status_is_status_and_not_retried() {
    for status in [204, 206, 403, 429, 500, 503] {
        let server =
            serve(ResponseTemplate::new(status).set_body_bytes(BODY.as_bytes().to_vec())).await;
        let e = failed(&cfg(&server.uri())).await;
        assert!(
            matches!(e, BanListError::Status(s) if s == status),
            "{status}: {e:?}"
        );
        assert_eq!(requests(&server).await, 1, "{status}: no retry");
    }
}

#[tokio::test]
async fn banlist_download_bounds_refuse() {
    // At the cap passes; one byte under the cap's need is refused.
    let server = serve(ok(BODY)).await;
    let mut config = cfg(&server.uri());
    config.max_download_bytes = BODY.len() as u64;
    fetch(&config).await.unwrap();
    config.max_download_bytes -= 1;
    let e = failed(&config).await;
    assert!(
        matches!(e, BanListError::DownloadTooLarge { max } if max == BODY.len() as u64 - 1),
        "{e:?}"
    );
    // A body that keeps arriving with no length: only a streaming cap answers TooLarge.
    let mut reply = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1000\r\n".to_vec();
    reply.extend(vec![b'a'; 0x1000]);
    reply.extend(b"\r\n");
    let mut config = cfg(&raw_server(reply, Duration::from_secs(10)));
    config.max_download_bytes = 1000;
    let e = failed(&config).await;
    assert!(
        matches!(e, BanListError::DownloadTooLarge { max: 1000 }),
        "{e:?}"
    );
    // A Content-Length over the cap is refused by the header alone.
    let head = b"HTTP/1.1 200 OK\r\nContent-Length: 999999\r\n\r\n".to_vec();
    let mut config = cfg(&raw_server(head, Duration::from_secs(10)));
    config.max_download_bytes = 1000;
    let e = failed(&config).await;
    assert!(
        matches!(e, BanListError::DownloadTooLarge { max: 1000 }),
        "{e:?}"
    );
}

#[tokio::test]
async fn banlist_redirect_not_followed() {
    let elsewhere = serve(ok(BODY)).await;
    let to = format!("{}{PATH}", elsewhere.uri());
    let server = serve(ResponseTemplate::new(302).insert_header("location", to.as_str())).await;
    let e = failed(&cfg(&server.uri())).await;
    assert!(matches!(e, BanListError::Status(302)), "{e:?}");
    assert_eq!(requests(&elsewhere).await, 0);
    assert_eq!(requests(&server).await, 1);
}

#[tokio::test]
async fn banlist_timeout_refuses() {
    let server = serve(ok(BODY).set_delay(Duration::from_secs(8))).await;
    let mut config = cfg(&server.uri());
    config.request_timeout_secs = 1;
    let e = failed(&config).await;
    assert!(matches!(e, BanListError::Timeout { secs: 1 }), "{e:?}");
    // No retry on timeout: the mock saw exactly one request.
    assert_eq!(requests(&server).await, 1);
    // A body that stalls after the headers times out too.
    let stalled = b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\nSec".to_vec();
    let mut config = cfg(&raw_server(stalled, Duration::from_secs(8)));
    config.request_timeout_secs = 1;
    let e = failed(&config).await;
    assert!(matches!(e, BanListError::Timeout { .. }), "{e:?}");
}

#[tokio::test]
async fn banlist_cut_connection_is_transport_and_bad_body_returns_no_symbols() {
    let cut = b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\nSec".to_vec();
    let e = failed(&cfg(&raw_server(cut, Duration::ZERO))).await;
    assert!(matches!(e, BanListError::Transport { .. }), "{e:?}");
    // Another day's file served for this day: DateMismatch, no symbols.
    let server = serve(ok(&BODY.replace("05-MAR", "04-MAR"))).await;
    let e = failed(&cfg(&server.uri())).await;
    assert!(matches!(e, BanListError::DateMismatch { .. }), "{e:?}");
    // The last row is bad: the good rows before it do not come back.
    let server = serve(ok(&format!("{BODY}3,bad sym\n"))).await;
    let e = failed(&cfg(&server.uri())).await;
    assert!(matches!(e, BanListError::BadSymbol { line: 4 }), "{e:?}");
}

// ---- AC-1206, AC-1207 ----

/// Every `.rs` file under `dir`, leaving out only the folder `skip`, compared by full path.
fn rs_files_except(dir: &Path, skip: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if path != skip {
                rs_files_except(&path, skip, out);
            }
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn banlist_has_no_caller_yet() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates = data.parent().expect("crates folder");
    let mut files = Vec::new();
    rs_files_except(crates, &data.join("src/banlist"), &mut files);
    assert!(files.len() > 20, "test bug: found {} sources", files.len());
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(
            banned_name(&text),
            None,
            "{} uses a ban list name",
            file.display()
        );
    }
}

#[test]
fn banlist_no_caller_scan_skips_only_the_module_folder() {
    let root = tempfile::tempdir().unwrap();
    let own = root.path().join("data/src/banlist");
    let other = root.path().join("server/src/banlist");
    for dir in [&own, &other] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("mod.rs"), "use x::BanListClient;\n").unwrap();
    }
    let mut files = Vec::new();
    rs_files_except(root.path(), &own, &mut files);
    assert_eq!(files, [other.join("mod.rs")]);
}

/// The first of the four names found as a whole identifier (not touching `[A-Za-z0-9_]`).
fn banned_name(text: &str) -> Option<&'static str> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    for name in [
        "BanListClient",
        "ban_list_read",
        "banlist_url",
        "parse_banlist",
    ] {
        for (at, _) in text.match_indices(name) {
            let before = text[..at].chars().next_back().is_some_and(word);
            let after = text[at + name.len()..].chars().next().is_some_and(word);
            if !before && !after {
                return Some(name);
            }
        }
    }
    None
}

#[test]
fn banlist_no_caller_matcher_self_check() {
    assert_eq!(
        banned_name("let u = banlist_url(&c, d);"),
        Some("banlist_url")
    );
    assert_eq!(banned_name("use x::banlist_url;"), Some("banlist_url"));
    assert_eq!(banned_name("let f = banlist_url;"), Some("banlist_url"));
    assert_eq!(banned_name("pub banlist_url_template: String,"), None);
    assert_eq!(banned_name("x.banlist_url_template.replace(a, b)"), None);
    assert_eq!(banned_name("MyBanListClient2"), None);
}

#[test]
fn banlist_url_key_stays_unverified() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = fs::read_to_string(root.join("config/data.toml")).unwrap();
    let list = text
        .split("unverified = [")
        .nth(1)
        .and_then(|rest| rest.split(']').next())
        .expect("unverified list");
    assert!(list.contains("\"nse.banlist_url_template\""), "{list}");
    let record = fs::read_dir(root.join("docs/features"))
        .unwrap()
        .filter_map(|e| fs::read_to_string(e.unwrap().path()).ok())
        .find(|t| t.contains("ban list URL and file format: confirm before first real use (O13)"));
    assert!(record.is_some(), "the F3 record must list the O13 line");
}

#[test]
fn banlist_reads_no_wall_clock_writes_no_file() {
    let mut files = sources("banlist");
    files.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/nse_archive.rs"));
    assert!(files.len() >= 3, "test bug: {files:?}");
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        for banned in [
            "Utc::now",
            "Local::now",
            "SystemTime::now",
            "Instant::now",
            "std::fs",
            "tokio::fs",
            "File::create",
            "OpenOptions",
            "Default for BanListRead",
            "Default,",
        ] {
            assert!(!text.contains(banned), "{} has {banned}", file.display());
        }
    }
}
