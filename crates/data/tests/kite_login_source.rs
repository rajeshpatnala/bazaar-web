//! LIVE slice 6 source checks (AC-62, AC-63, plan A5): things a behaviour test cannot see.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

/// The one order-margins path, as a quoted string literal.
const MARGINS: &str = "\"/margins/orders\"";

/// AC-87: margin money is never a float on the way in or out.
#[test]
fn ac87_margins_source_has_no_float() {
    let all = sources();
    let (_, code) = all
        .iter()
        .find(|(name, _)| name == "kite/margins.rs")
        .expect("crates/data/src/kite/margins.rs exists");
    for float in ["f64", "f32"] {
        assert!(!code.contains(float), "kite/margins.rs uses {float}");
    }
}

/// Every non-test source file of this crate, as (path under `src`, code without comment lines).
fn sources() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().unwrap() != "tests" {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "rs")
                && path.file_name().unwrap() != "tests.rs"
            {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&root, &mut files);
    files
        .into_iter()
        .map(|path| {
            let name = path.strip_prefix(&root).unwrap().display().to_string();
            let code = fs::read_to_string(&path)
                .unwrap()
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            (name, code)
        })
        .collect()
}

/// The data crate stays read-only apart from two fixed POSTs, the login and the order-margins
/// calculation (LIVE 8b, AC-87): it can never place an order.
#[test]
fn ac63_data_crate_has_no_order_write_path() {
    const WRITES: [&str; 11] = [
        "Method::POST",
        "Method::PUT",
        "Method::DELETE",
        "Method::PATCH",
        ".post(",
        ".put(",
        ".delete(",
        ".patch(",
        "Method::from_bytes",
        "Method::from_str",
        ".execute(",
    ];
    let mut found = Vec::new();
    let mut session_path = false;
    let mut margin_paths = Vec::new();
    for (name, code) in sources() {
        for write in WRITES {
            for _ in 0..code.matches(write).count() {
                found.push((name.clone(), write));
            }
        }
        session_path |= code.contains("\"/session/token\"");
        for _ in 0..code.matches(MARGINS).count() {
            margin_paths.push(name.clone());
        }
        // The margins path is the one string allowed to hold "/orders".
        let rest = code.replace(MARGINS, "");
        for forbidden in ["/orders", "/gtt"] {
            assert!(!rest.contains(forbidden), "{name} mentions {forbidden}");
        }
        // No POST is offered outside the kite module.
        for public in [
            "pub fn post",
            "pub async fn post",
            "pub(crate) fn post",
            "pub(crate) async fn post",
        ] {
            assert!(!code.contains(public), "{name} has `{public}`");
        }
    }
    // One per fixed POST, or one if the two share a private helper.
    assert!(
        (1..=2).contains(&found.len()),
        "one or two write calls: {found:?}"
    );
    for (file, write) in &found {
        assert_eq!(file, "kite/client.rs", "a write call is in {file}");
        assert!(
            *write == "Method::POST" || *write == ".post(",
            "a write call is {write}"
        );
    }
    assert_eq!(
        margin_paths,
        ["kite/client.rs"],
        "the fixed path \"/margins/orders\" is written once, in the client"
    );
    assert!(
        session_path,
        "the fixed path \"/session/token\" is written out"
    );
}

#[test]
fn ac63_data_crate_gains_no_broker_dependency_or_live_feature() {
    let manifest =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    for forbidden in [
        "bazaar-broker",
        "bazaar-execution",
        "bazaar-paper",
        "bazaar-server",
        "live-trading",
    ] {
        assert!(!manifest.contains(forbidden), "Cargo.toml has {forbidden}");
    }
}

/// AC-61 (nonce from `getrandom`) and AC-62 (constant-time compare with `subtle`).
#[test]
fn ac62_state_is_compared_in_constant_time_and_comes_from_os_random() {
    let all = sources();
    let (_, login) = all
        .iter()
        .find(|(name, _)| name == "kite/login.rs")
        .expect("crates/data/src/kite/login.rs exists");
    assert!(login.contains("ct_eq"), "state compare uses subtle's ct_eq");
    assert!(
        login.contains("getrandom::"),
        "the nonce comes from getrandom"
    );
}
