//! Slice 11b0a (AC-518): `download_zip` hands back exactly the served zip, and `check_zip`
//! accepts it for its own day only.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::duplicate_mod)]

#[allow(dead_code, unreachable_pub, clippy::duplicate_mod)]
#[path = "../../../tests/common/bhavcopy_kit.rs"]
mod kit;

use bazaar_core::config::NseSection;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::BhavcopyClient;
use kit::{CSV, day, file_date};

const PATH: &str = "/cm/BhavCopy_NSE_CM_0_0_0_20260305_F_0000.csv.zip";

fn client(base: &str) -> BhavcopyClient {
    let config = NseSection {
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        bhavcopy_url_template: format!(
            "{base}/cm/BhavCopy_NSE_CM_0_0_0_{{yyyymmdd}}_F_0000.csv.zip"
        ),
        banlist_url_template: format!("{base}/ban_{{ddmmyyyy}}.csv"),
        request_timeout_secs: 5,
        max_download_bytes: 1 << 20,
    };
    BhavcopyClient::for_loopback_test(&config).unwrap()
}

#[tokio::test]
async fn download_zip_returns_the_served_bytes_and_check_zip_accepts_them_for_that_day_only() {
    let zip = kit::zipped(CSV);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(PATH))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(zip.clone()))
        .mount(&server)
        .await;
    let client = client(&server.uri());

    let got = client.download_zip(file_date()).await.unwrap();

    assert_eq!(got, zip, "byte for byte what the exchange sent");
    client.check_zip(file_date(), &got).unwrap();
    assert!(
        client.check_zip(day(2026, 3, 6), &got).is_err(),
        "another day's check refuses these bytes"
    );
    assert!(client.check_zip(file_date(), b"not a zip").is_err());
    assert_eq!(client.max_download_bytes(), 1 << 20);
}

fn production_config(host: &str) -> NseSection {
    NseSection {
        allowed_hosts: vec!["nsearchives.nseindia.com".to_owned()],
        bhavcopy_url_template: format!("https://{host}/cm/B_{{yyyymmdd}}.csv.zip"),
        banlist_url_template: "https://nsearchives.nseindia.com/ban_{ddmmyyyy}.csv".to_owned(),
        request_timeout_secs: 5,
        max_download_bytes: 1 << 20,
    }
}

#[test]
fn bhavcopy_url_production_refuses_a_port_ac111() {
    let config = production_config("nsearchives.nseindia.com:8443");
    let on_list = super::bhavcopy_url(&config, file_date()).unwrap_err();
    assert!(format!("{on_list:?}").contains("a port in the address is not allowed"));
    let config = production_config("evil.example:8443");
    let off_list = super::bhavcopy_url(&config, file_date()).unwrap_err();
    assert!(
        format!("{off_list:?}").contains("host is not in nse.allowed_hosts"),
        "the host rule comes first: {off_list:?}"
    );
}

#[test]
fn every_loopback_constructor_is_test_only() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/bhavcopy/mod.rs");
    let text = std::fs::read_to_string(path).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let callers: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i].contains("Self::build(config, true)"))
        .collect();
    assert_eq!(callers.len(), 1, "exactly one loopback constructor");
    let fn_at = lines[..callers[0]]
        .iter()
        .rposition(|l| l.contains("fn "))
        .unwrap();
    assert!(
        lines[fn_at.saturating_sub(3)..fn_at]
            .iter()
            .any(|l| l.trim() == "#[cfg(test)]"),
        "the loopback constructor must sit under #[cfg(test)]"
    );
    assert!(!text.contains("feature = \"test-util\""), "no feature door");
}
