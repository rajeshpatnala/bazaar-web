//! Slice 11a acceptance tests for the download (AC-111, AC-112, AC-114, AC-115).
//! 11a persists nothing (AC-114): `download` returns every row or an error.
//! Mock servers on 127.0.0.1 only. In-crate because loopback HTTP is a `cfg(test)` door:
//! the production client is HTTPS only. Wire from `bhavcopy/mod.rs` with
//! `#[cfg(test)] #[path = "tests/download.rs"] mod acceptance;`

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    unreachable_pub,
    dead_code
)]

#[path = "../../../tests/common/bhavcopy_kit.rs"]
mod kit;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use bazaar_core::config::NseSection;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{BhavRow, BhavcopyClient, BhavcopyError};
use kit::{CSV, Member, file_date};

const PATH: &str = "/cm/BhavCopy_NSE_CM_0_0_0_20260305_F_0000.csv.zip";

fn cfg(base: &str) -> NseSection {
    NseSection {
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        bhavcopy_url_template: format!(
            "{base}/cm/BhavCopy_NSE_CM_0_0_0_{{yyyymmdd}}_F_0000.csv.zip"
        ),
        banlist_url_template: format!("{base}/ban_{{ddmmyyyy}}.csv"),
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

fn ok(body: Vec<u8>) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_bytes(body)
}

async fn requests(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

async fn fetch(config: &NseSection) -> Result<Vec<BhavRow>, BhavcopyError> {
    BhavcopyClient::for_loopback_test(config)?
        .download(file_date())
        .await
}

/// The error of a download that must fail. The return type means no rows come with it.
async fn failed(config: &NseSection) -> BhavcopyError {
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

const STALLED: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\nPK";

#[tokio::test]
async fn bhavcopy_download_returns_every_row_with_one_plain_request_ac111() {
    let server = serve(ok(kit::zipped(CSV))).await;
    let rows = fetch(&cfg(&server.uri())).await.unwrap();
    assert_eq!(rows.len(), CSV.lines().count() - 1);
    assert_eq!(rows[0].symbol, "ALPHA");
    // One request, at the templated path, carrying nothing of the broker's and no disguise.
    let seen = server.received_requests().await.unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].url.path(), PATH);
    assert_eq!(seen[0].url.query(), None);
    for header in ["authorization", "cookie", "x-kite-version", "referer"] {
        assert!(!seen[0].headers.contains_key(header), "{header}");
    }
    let agent = seen[0]
        .headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    assert!(!agent.contains("mozilla"), "{agent}");
}

#[tokio::test]
async fn bhavcopy_url_from_template_only_refuses_before_any_request_ac111() {
    let server = serve(ok(kit::zipped(CSV))).await;
    let mut config = cfg(&server.uri());
    config.allowed_hosts = vec!["nsearchives.nseindia.com".to_owned()];
    let e = failed(&config).await;
    assert!(matches!(e, BhavcopyError::DisallowedUrl { .. }), "{e:?}");
    assert_eq!(requests(&server).await, 0);
}

#[tokio::test]
async fn bhavcopy_url_from_template_only_production_client_refuses_http_ac111() {
    let server = serve(ok(kit::zipped(CSV))).await;
    let e = match BhavcopyClient::new(&cfg(&server.uri())) {
        Err(e) => e,
        Ok(client) => client
            .download(file_date())
            .await
            .expect_err("http must be refused"),
    };
    assert!(matches!(e, BhavcopyError::DisallowedUrl { .. }), "{e:?}");
    assert_eq!(requests(&server).await, 0);
}

#[tokio::test]
async fn bhavcopy_redirect_not_followed_ac111() {
    let elsewhere = serve(ok(kit::zipped(CSV))).await;
    let to = format!("{}{PATH}", elsewhere.uri());
    let server = serve(ResponseTemplate::new(302).insert_header("location", to.as_str())).await;
    let e = failed(&cfg(&server.uri())).await;
    assert!(matches!(e, BhavcopyError::Status(302)), "{e:?}");
    assert_eq!(requests(&elsewhere).await, 0);
}

#[tokio::test]
async fn bhavcopy_download_and_unzip_bounded_at_cap_and_one_over_ac112() {
    let zip = kit::zipped(CSV);
    let server = serve(ok(zip.clone())).await;
    let mut config = cfg(&server.uri());

    config.max_download_bytes = zip.len() as u64;
    fetch(&config).await.unwrap();

    config.max_download_bytes -= 1;
    let e = failed(&config).await;
    assert!(
        matches!(e, BhavcopyError::DownloadTooLarge { max } if max == zip.len() as u64 - 1),
        "{e:?}"
    );
}

#[tokio::test]
async fn bhavcopy_download_and_unzip_bounded_while_body_still_arriving_ac112() {
    // Chunked, no length, never finished: only a streaming cap answers DownloadTooLarge.
    // A client that reads the whole body first would time out instead.
    let mut reply = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1000\r\n".to_vec();
    reply.extend(vec![b'a'; 0x1000]);
    reply.extend(b"\r\n");
    let mut config = cfg(&raw_server(reply, Duration::from_secs(10)));
    config.max_download_bytes = 1000;
    let e = failed(&config).await;
    assert!(
        matches!(e, BhavcopyError::DownloadTooLarge { max: 1000 }),
        "{e:?}"
    );
}

#[tokio::test]
async fn bhavcopy_download_and_unzip_bounded_times_out_on_slow_reply_ac112() {
    let server = serve(ok(kit::zipped(CSV)).set_delay(Duration::from_secs(8))).await;
    let mut config = cfg(&server.uri());
    config.request_timeout_secs = 1;
    let e = failed(&config).await;
    assert!(matches!(e, BhavcopyError::Timeout { .. }), "{e:?}");
}

#[tokio::test]
async fn bhavcopy_download_and_unzip_bounded_times_out_on_stalled_body_ac112() {
    let mut config = cfg(&raw_server(STALLED.to_vec(), Duration::from_secs(8)));
    config.request_timeout_secs = 1;
    let e = failed(&config).await;
    assert!(matches!(e, BhavcopyError::Timeout { .. }), "{e:?}");
}

#[tokio::test]
async fn bhavcopy_writes_nothing_on_failure_not_published_ac114() {
    let server = serve(ResponseTemplate::new(404)).await;
    let e = failed(&cfg(&server.uri())).await;
    assert!(matches!(e, BhavcopyError::NotPublished { .. }), "{e:?}");
    assert_eq!(requests(&server).await, 1);
}

#[tokio::test]
async fn bhavcopy_writes_nothing_on_failure_status_ac114() {
    for status in [204, 206, 403, 429, 500, 503] {
        let server = serve(ResponseTemplate::new(status).set_body_bytes(kit::zipped(CSV))).await;
        let e = failed(&cfg(&server.uri())).await;
        assert!(
            matches!(e, BhavcopyError::Status(s) if s == status),
            "{status}: {e:?}"
        );
        // One polite request, no retry.
        assert_eq!(requests(&server).await, 1);
    }
}

#[tokio::test]
async fn bhavcopy_writes_nothing_on_failure_cut_connection_ac114() {
    let e = failed(&cfg(&raw_server(STALLED.to_vec(), Duration::ZERO))).await;
    assert!(matches!(e, BhavcopyError::Transport { .. }), "{e:?}");
}

#[tokio::test]
async fn bhavcopy_writes_nothing_on_failure_bad_content_ac114() {
    type Expect = fn(&BhavcopyError) -> bool;
    let two = kit::zip(&[
        Member::stored(kit::ENTRY, CSV.as_bytes()),
        Member::stored("second.csv", b"x\n"),
    ]);
    let renamed = kit::zip(&[Member::stored("other.csv", CSV.as_bytes())]);
    let cases: [(Vec<u8>, Expect); 6] = [
        (b"<html>blocked</html>".to_vec(), |e| {
            matches!(e, BhavcopyError::BadZip { .. })
        }),
        (two, |e| matches!(e, BhavcopyError::TooManyEntries { .. })),
        (renamed, |e| matches!(e, BhavcopyError::BadEntryName { .. })),
        (kit::zipped(&kit::with_extra_column("NewCol")), |e| {
            matches!(e, BhavcopyError::UnknownColumn(_))
        }),
        (kit::zipped(&CSV.replace("2026-03-05", "2026-03-04")), |e| {
            matches!(e, BhavcopyError::DateMismatch { .. })
        }),
        // The last row is bad: the good rows before it must not come back.
        (kit::zipped(&kit::with_cell(4, "ClsPric", "abc")), |e| {
            matches!(e, BhavcopyError::BadRow { line: 4, .. })
        }),
    ];
    for (body, expected) in cases {
        let server = serve(ok(body)).await;
        let e = failed(&cfg(&server.uri())).await;
        assert!(expected(&e), "{e:?}");
    }
}

/// Production sources of the module: `bhavcopy.rs` and `bhavcopy/**`, tests left out.
fn sources() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() && !path.ends_with("tests") {
                walk(&path, out);
            } else if path.extension().is_some_and(|x| x == "rs") && !path.ends_with("tests.rs") {
                out.push(path);
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    walk(&src.join("bhavcopy"), &mut out);
    out.extend(Some(src.join("bhavcopy.rs")).filter(|p| p.is_file()));
    // Slice 12a (AC-1208): the shared NSE archive module is part of what these scans cover.
    let nse_archive = src.join("nse_archive.rs");
    assert!(nse_archive.is_file(), "src/nse_archive.rs must exist");
    out.push(nse_archive);
    out
}

#[test]
fn bhavcopy_writes_nothing_on_failure_module_has_no_write_path_ac114() {
    let files = sources();
    assert!(!files.is_empty(), "test bug: no sources found");
    for file in files {
        // The whole file: tests are never inline in this module, so nothing is exempt.
        let text = fs::read_to_string(&file).unwrap();
        for banned in [
            "std::fs",
            "tokio::fs",
            "fs::",
            "File::create",
            "File::options",
            "OpenOptions",
            "tempfile",
            "CandleSink",
            "write_candles",
            // The zip crate writes to disk through these without naming `fs`.
            ".extract(",
            ".extract_unwrapped_root_dir(",
        ] {
            assert!(!text.contains(banned), "{}: {banned}", file.display());
        }
    }
}

#[test]
fn bhavcopy_module_reaches_no_broker_or_order_path_ac115() {
    let files = sources();
    assert!(!files.is_empty(), "test bug: no sources found");
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        for banned in [
            "crate::kite",
            "super::kite",
            "crate::secrets",
            "super::secrets",
            "crate::token_store",
            "super::token_store",
            "access_token",
            "api_key",
            "OrderIntent",
            "Executor",
        ] {
            assert!(!text.contains(banned), "{}: {banned}", file.display());
        }
    }
    let manifest =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps = manifest
        .split("[dependencies]")
        .nth(1)
        .expect("test bug: no [dependencies]")
        .split("\n[")
        .next()
        .unwrap();
    for banned in [
        "bazaar-broker",
        "bazaar-execution",
        "bazaar-paper",
        "bazaar-risk",
        "bazaar-server",
    ] {
        assert!(!deps.contains(banned), "[dependencies] names {banned}");
    }
}

/// Lines above `at` that are attributes or doc comments, nearest first.
fn attrs_above(lines: &[&str], at: usize) -> Vec<String> {
    lines[..at]
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.starts_with("#[") || l.starts_with("///") || l.is_empty())
        .map(str::to_owned)
        .collect()
}

#[test]
fn bhavcopy_url_from_template_only_loopback_door_is_test_only_ac111() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    // Slice 12a (AC-1208): the door may live in bhavcopy/mod.rs or the shared nse_archive.rs;
    // both are read, and the file must have been scanned.
    let nse_text = fs::read_to_string(src.join("nse_archive.rs"))
        .expect("src/nse_archive.rs must exist and be scanned");
    let mod_text = fs::read_to_string(src.join("bhavcopy/mod.rs")).unwrap();
    let total = mod_text.matches("fn for_loopback_test").count()
        + nse_text.matches("fn for_loopback_test").count();
    let text = if nse_text.contains("fn for_loopback_test") {
        nse_text
    } else {
        mod_text
    };
    let lines: Vec<&str> = text.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.contains("fn for_loopback_test"))
        .expect("for_loopback_test must exist for the download tests");
    let on_fn = attrs_above(&lines, at).iter().any(|l| l == "#[cfg(test)]");
    let impl_at = lines[..at].iter().rposition(|l| l.starts_with("impl"));
    let on_impl =
        impl_at.is_some_and(|i| attrs_above(&lines, i).iter().any(|l| l == "#[cfg(test)]"));
    assert!(
        on_fn || on_impl,
        "for_loopback_test must sit under #[cfg(test)] (fn or its impl block)"
    );
    assert_eq!(total, 1, "one loopback constructor");
}

/// Config whose address ends in `tail`, to drive the `zip_file_name` guard.
fn cfg_tail(tail: &str) -> NseSection {
    let mut config = cfg("https://127.0.0.1");
    config.bhavcopy_url_template = format!("https://127.0.0.1/cm/{tail}");
    config
}

#[test]
fn zip_file_name_refuses_unsafe_names() {
    let plain = "the file name is not plain";
    // (case, last address segment). The guard has one refusal rule ("not plain"), so each case
    // asserts that exact reason, not just "some error".
    let refused = [
        ("empty name", ""),
        ("leading dot", ".hidden.zip"),
        ("dot-dot", ".."),
        ("encoded forward slash", "a%2Fb.zip"),
        ("encoded back slash", "a%5Cb.zip"),
        ("non-ASCII name", "caf\u{e9}.zip"),
        ("space", "a b.zip"),
    ];
    for (case, tail) in refused {
        let client = BhavcopyClient::for_loopback_test(&cfg_tail(tail)).unwrap();
        match client.zip_file_name(file_date()) {
            Err(BhavcopyError::DisallowedUrl { reason }) => {
                assert_eq!(reason, plain, "{case}: refused by the wrong rule");
            }
            other => panic!("{case}: must be refused as not plain, got {other:?}"),
        }
    }
    // A literal forward slash only moves the segment boundary: the last segment is judged.
    let client = BhavcopyClient::for_loopback_test(&cfg_tail("a/b_1-2.zip")).unwrap();
    assert_eq!(client.zip_file_name(file_date()).unwrap(), "b_1-2.zip");
    // The url crate turns a literal back slash into a slash, so the same holds for it.
    let client = BhavcopyClient::for_loopback_test(&cfg_tail("a\\b.zip")).unwrap();
    assert_eq!(client.zip_file_name(file_date()).unwrap(), "b.zip");
    // One plain ASCII name is accepted, date filled in.
    let client =
        BhavcopyClient::for_loopback_test(&cfg_tail("BhavCopy_{yyyymmdd}.csv.zip")).unwrap();
    assert_eq!(
        client.zip_file_name(file_date()).unwrap(),
        "BhavCopy_20260305.csv.zip"
    );
}
