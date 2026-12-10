//! LIVE slice 8a source check (SEC-319-2): a setting no behaviour test can see.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// reqwest's verbose connection log writes the bytes on the wire, which include the
/// `Authorization` header with the API key and access token. No crate may turn it on.
#[test]
fn no_connection_verbose_in_crates() {
    // The call, written in two parts so this file does not match itself.
    let call = concat!("connection_", "verbose(");
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    assert!(
        files.iter().any(|f| f.ends_with("data/src/kite/client.rs")),
        "the scan did not reach the HTTP client"
    );
    let found: Vec<_> = files
        .iter()
        .filter(|f| fs::read_to_string(f).unwrap().contains(call))
        .collect();
    assert!(found.is_empty(), "verbose connection log in {found:?}");
}
