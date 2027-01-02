//! AC-520 guard: the bhavcopy loopback test door (`BhavcopyClient::for_loopback`, feature `test-util`)
//! must not reach a normal or build dependency, a feature chain, or non-test code.
//! Manifests are read through `cargo metadata` (no TOML parser, no new dependency).
//! The compile-time feature gate is the main control; this guard is a second check. The caller
//! scan is name-based and covers `crates/*/src` only.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const RULE_NON_DEV: &str = "test_util_enabled_outside_dev_dependencies";
const RULE_CHAIN: &str = "feature_chain_reaches_bazaar_data_test_util";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root resolves")
}

fn metadata(manifest: &Path) -> Value {
    let out = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--no-deps",
            "--offline",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(manifest)
        .output()
        .expect("cargo metadata starts");
    assert!(
        out.status.success(),
        "cargo metadata failed for {}: {}",
        manifest.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("cargo metadata prints JSON")
}

/// Returns (refusals, number of dev-dependencies that enable test-util). Each refusal names manifest and rule.
fn check(meta: &Value) -> (Vec<String>, usize) {
    let mut refusals = Vec::new();
    let mut dev_enabling = 0;
    for pkg in meta["packages"].as_array().expect("packages") {
        let manifest = pkg["manifest_path"].as_str().unwrap_or("?");
        let mut keys: Vec<String> = vec!["bazaar-data".to_string()];
        for dep in pkg["dependencies"].as_array().expect("dependencies") {
            if dep["name"] != "bazaar-data" {
                continue;
            }
            let key = dep["rename"].as_str().unwrap_or("bazaar-data").to_string();
            keys.push(key.clone());
            let enables = dep["features"]
                .as_array()
                .is_some_and(|f| f.iter().any(|x| x == "test-util"));
            if !enables {
                continue;
            }
            if dep["kind"] == "dev" {
                dev_enabling += 1;
            } else {
                refusals.push(format!(
                    "{manifest}: rule {RULE_NON_DEV}: dependency `{key}` (kind {}, target {}) lists test-util",
                    dep["kind"], dep["target"]
                ));
            }
        }
        let is_data = pkg["name"] == "bazaar-data";
        if let Some(features) = pkg["features"].as_object() {
            for (name, entries) in features {
                for e in entries
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    let hit = keys
                        .iter()
                        .any(|k| e == format!("{k}/test-util") || e == format!("{k}?/test-util"));
                    // bazaar-data's own `test-util = []` is the only place its own feature may be named
                    // as a definition; any other feature of it listing test-util is a chain.
                    let own = is_data && e == "test-util" && name != "test-util";
                    if hit || own {
                        refusals.push(format!(
                            "{manifest}: rule {RULE_CHAIN}: [features] `{name}` contains `{e}`"
                        ));
                    }
                }
            }
        }
    }
    (refusals, dev_enabling)
}

#[test]
fn test_door_feature_reaches_no_normal_build() {
    let meta = metadata(&workspace_root().join("Cargo.toml"));
    let (refusals, dev_enabling) = check(&meta);
    assert!(
        refusals.is_empty(),
        "test door reaches a normal build:\n{}",
        refusals.join("\n")
    );
    assert!(
        dev_enabling >= 1,
        "no dev-dependency enables bazaar-data/test-util: the check is reading nothing"
    );
}

fn temp_workspace(consumer_toml: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let write = |rel: &str, body: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    };
    write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"data\", \"app\"]\n",
    );
    write(
        "data/Cargo.toml",
        "[package]\nname = \"bazaar-data\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[features]\ntest-util = []\n",
    );
    write("data/src/lib.rs", "");
    write(
        "app/Cargo.toml",
        &format!(
            "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n{consumer_toml}"
        ),
    );
    write("app/src/lib.rs", "");
    let manifest = root.join("Cargo.toml");
    (dir, manifest)
}

#[test]
fn test_door_manifest_check_catches_every_toml_shape() {
    let refused: &[(&str, &str, &str)] = &[
        (
            "multi-line features array in an inline table",
            "[dependencies]\nbazaar-data = { path = \"../data\", features = [\n    \"test-util\",\n] }\n",
            RULE_NON_DEV,
        ),
        (
            "[dependencies.bazaar-data] table",
            "[dependencies.bazaar-data]\npath = \"../data\"\nfeatures = [\"test-util\"]\n",
            RULE_NON_DEV,
        ),
        (
            "target-specific dependencies",
            "[target.'cfg(unix)'.dependencies]\nbazaar-data = { path = \"../data\", features = [\"test-util\"] }\n",
            RULE_NON_DEV,
        ),
        (
            "renamed key with package = bazaar-data",
            "[dependencies]\ndata = { path = \"../data\", package = \"bazaar-data\", features = [\"test-util\"] }\n",
            RULE_NON_DEV,
        ),
        (
            "build-dependencies",
            "[build-dependencies]\nbazaar-data = { path = \"../data\", features = [\"test-util\"] }\n",
            RULE_NON_DEV,
        ),
        (
            "feature chain x = [data/test-util] reached from default",
            "[dependencies]\ndata = { path = \"../data\", package = \"bazaar-data\" }\n\n[features]\nx = [\"data/test-util\"]\ndefault = [\"x\"]\n",
            RULE_CHAIN,
        ),
        (
            "optional feature chain bazaar-data?/test-util from live-trading",
            "[dependencies]\nbazaar-data = { path = \"../data\", optional = true }\n\n[features]\nlive-trading = [\"bazaar-data?/test-util\"]\n",
            RULE_CHAIN,
        ),
    ];
    for (shape, toml, rule) in refused {
        let (_dir, manifest) = temp_workspace(toml);
        let (refusals, _) = check(&metadata(&manifest));
        assert!(
            refusals
                .iter()
                .any(|r| r.contains("app/Cargo.toml") && r.contains(rule)),
            "shape `{shape}` was not refused with rule {rule} naming app/Cargo.toml: {refusals:?}"
        );
    }

    let (_dir, manifest) = temp_workspace(
        "[dev-dependencies]\nbazaar-data = { path = \"../data\", features = [\"test-util\"] }\n",
    );
    let (refusals, dev) = check(&metadata(&manifest));
    assert!(
        refusals.is_empty(),
        "dev-dependency form was refused: {refusals:?}"
    );
    assert_eq!(dev, 1, "dev-dependency form was not counted");
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn has_word(line: &str, word: &str) -> bool {
    line.match_indices(word).any(|(i, _)| {
        let before = line[..i].chars().next_back();
        let after = line[i + word.len()..].chars().next();
        !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
    })
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let rd =
        std::fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot read dir {}: {e}", dir.display()));
    for entry in rd {
        let entry = entry.unwrap_or_else(|e| panic!("cannot read entry in {}: {e}", dir.display()));
        let p = entry.path();
        let ty = entry
            .file_type()
            .unwrap_or_else(|e| panic!("cannot stat {}: {e}", p.display()));
        if ty.is_dir() {
            if p.file_name().is_some_and(|n| n == "tests") {
                continue;
            }
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs")
            && p.file_name().is_some_and(|n| n != "tests.rs")
        {
            out.push(p);
        }
    }
}

#[test]
fn test_door_is_called_only_from_tests() {
    let root = workspace_root();
    let definitions = [
        root.join("crates/data/src/bhavcopy/mod.rs"),
        root.join("crates/data/src/nse_archive.rs"),
        root.join("crates/data/src/kite/client.rs"),
    ];
    let crates = root.join("crates");
    let mut files = Vec::new();
    let rd = std::fs::read_dir(&crates)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", crates.display()));
    for entry in rd {
        let src = entry
            .unwrap_or_else(|e| panic!("cannot read entry: {e}"))
            .path()
            .join("src");
        if src.is_dir() {
            walk(&src, &mut files);
        }
    }
    assert!(
        !files.is_empty(),
        "no source files found: the scan is reading nothing"
    );
    // Slice 12a (AC-1208): the shared NSE archive module must be among the scanned files.
    let nse_archive = root.join("crates/data/src/nse_archive.rs");
    assert!(
        files
            .iter()
            .any(|f| f.canonicalize().ok().as_deref() == nse_archive.canonicalize().ok().as_deref()),
        "crates/data/src/nse_archive.rs must exist and be scanned"
    );
    let mut hits = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", f.display()));
        let canon = f.canonicalize().ok();
        let in_definition_file = definitions
            .iter()
            .any(|d| canon.as_deref() == Some(d.as_path()));
        for (i, line) in text.lines().enumerate() {
            if !has_word(line, "for_loopback") {
                continue;
            }
            let t = line.trim_start();
            // The definition (and comments about it) in bhavcopy/mod.rs are the only allowed mentions.
            if in_definition_file && (t.contains("fn for_loopback") || t.starts_with("//")) {
                continue;
            }
            hits.push(format!(
                "{}:{}: for_loopback outside tests",
                f.display(),
                i + 1
            ));
        }
    }
    assert!(
        hits.is_empty(),
        "the test door is called from non-test code:\n{}",
        hits.join("\n")
    );
}
