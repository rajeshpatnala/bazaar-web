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
    // Slice 11b0b (AC-519): any fn that sets `loopback: true` (or calls `build(config, true)`)
    // sits under `#[cfg(test)]` or `#[cfg(feature = "test-util")]`; and no `[dependencies]`
    // table in the workspace turns `test-util` on for `bazaar-data`.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = vec![root.join("src/bhavcopy/mod.rs")];
    for entry in std::fs::read_dir(root.join("src/bhavcopy")).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().is_some_and(|e| e == "rs") && !sources.contains(&p) {
            sources.push(p);
        }
    }
    let mut found = 0;
    for path in &sources {
        let text = std::fs::read_to_string(path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        for i in 0..lines.len() {
            let code = lines[i].trim();
            if code.starts_with("//") {
                continue;
            }
            let sets = code.contains("loopback: true") || code.contains("build(config, true)");
            if !sets {
                continue;
            }
            found += 1;
            let fn_at = lines[..i]
                .iter()
                .rposition(|l| l.contains("fn "))
                .unwrap_or_else(|| panic!("{}:{i}: no enclosing fn", path.display()));
            let gated = lines[fn_at.saturating_sub(4)..fn_at].iter().any(|l| {
                let l = l.trim();
                l == "#[cfg(test)]" || l == "#[cfg(feature = \"test-util\")]"
            });
            assert!(
                gated,
                "{}:{}: a loopback constructor must sit under #[cfg(test)] or #[cfg(feature = \"test-util\")]",
                path.display(),
                fn_at + 1
            );
        }
    }
    assert!(found >= 2, "both loopback constructors are found, got {found}");

    // No normal dependency table may enable `test-util` on bazaar-data.
    let ws = root.join("../..");
    let mut manifests = vec![ws.join("Cargo.toml")];
    for entry in std::fs::read_dir(ws.join("crates")).unwrap() {
        let m = entry.unwrap().path().join("Cargo.toml");
        if m.exists() {
            manifests.push(m);
        }
    }
    for m in manifests {
        let text = std::fs::read_to_string(&m).unwrap();
        let mut table = String::new();
        for line in text.lines() {
            let l = line.trim();
            if l.starts_with('[') {
                table = l.to_string();
                continue;
            }
            if l.starts_with('#') || !l.contains("test-util") {
                continue;
            }
            let normal = !table.contains("dev-dependencies") && table.contains("dependencies");
            let on_data = l.contains("bazaar-data") || table.contains("bazaar-data");
            // The data crate's own feature list must not make it a default either.
            let default_on = table == "[features]" && l.starts_with("default");
            assert!(
                !((normal && on_data) || default_on),
                "{}: `{l}` under {table} turns test-util on outside [dev-dependencies]",
                m.display()
            );
        }
    }
}
