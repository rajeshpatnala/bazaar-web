//! Shared helpers of the bhavcopy fetch acceptance tests (moved, not changed, from the 11b file;
//! the functions are `pub` only so two test files can share them). Temp dirs and a wiremock
//! server on 127.0.0.1 only.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    unreachable_pub
)]

use std::path::{Path, PathBuf};

use bazaar_core::config::NseSection;
use bazaar_core::testutil::fixture_path;
use bazaar_data::bhavcopy::BhavcopyClient;
use chrono::NaiveDate;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::kit::{CSV, Member, zip};

pub fn entry(d: NaiveDate) -> String {
    format!("BhavCopy_NSE_CM_0_0_0_{}_F_0000.csv", d.format("%Y%m%d"))
}

/// The exchange's zip name for a day, the name the kept file must carry.
pub fn zip_name(d: NaiveDate) -> String {
    format!("{}.zip", entry(d))
}

/// A valid day file; deflate form, so a re-zip by the code could not be byte-identical.
pub fn day_zip(d: NaiveDate) -> Vec<u8> {
    let csv = CSV.replace("2026-03-05", &d.to_string());
    let name = entry(d);
    zip(&[Member {
        name: &name,
        data: csv.as_bytes(),
        declared: None,
        deflate: true,
    }])
}

pub fn kept_path(data: &Path, d: NaiveDate) -> PathBuf {
    data.join("bhavcopy")
        .join(d.format("%Y").to_string())
        .join(zip_name(d))
}

pub async fn serve(server: &MockServer, d: NaiveDate, status: u16, body: Vec<u8>) {
    Mock::given(method("GET"))
        .and(path(format!("/{}", zip_name(d))))
        .respond_with(ResponseTemplate::new(status).set_body_bytes(body))
        .mount(server)
        .await;
}

pub fn nse(server: &MockServer) -> NseSection {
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

/// A loopback-http client through the test-only door of bazaar-data.
pub fn client(server: &MockServer) -> BhavcopyClient {
    BhavcopyClient::for_loopback(&nse(server)).unwrap()
}

pub fn config_dir() -> PathBuf {
    fixture_path("config_bhavcopy") // 2026-03-03 (real Holi holiday) is the only holiday here
}

pub async fn requests(server: &MockServer) -> Vec<String> {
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
pub fn tree(dir: &Path) -> Vec<String> {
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

#[allow(dead_code)] // used by bhavcopy_fetch.rs, not by bhavcopy_fetch_keep.rs
pub fn client_with(server: &MockServer, edit: impl FnOnce(&mut NseSection)) -> BhavcopyClient {
    let mut cfg = nse(server);
    edit(&mut cfg);
    BhavcopyClient::for_loopback(&cfg).unwrap()
}

#[allow(dead_code)] // used by bhavcopy_fetch.rs, not by bhavcopy_fetch_keep.rs
pub fn refused_names(report: &impl std::fmt::Debug) -> String {
    format!("{report:?}")
}

/// Every entry under `dir`, folders included (a folder ends in `/`), sorted: unlike `tree`, an
/// empty folder left behind is visible.
pub fn tree_all(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, at: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(at) else {
            return;
        };
        for e in rd {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(base).unwrap().display().to_string();
            if p.is_dir() {
                out.push(format!("{rel}/"));
                walk(base, &p, out);
            } else {
                out.push(rel);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}
