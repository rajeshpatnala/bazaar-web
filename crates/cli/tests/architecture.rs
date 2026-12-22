//! Architecture checks from `cargo metadata`: crate edges against the `bz-architecture` table,
//! no domain crate depends on `bazaar-server`, `live-trading` is in no default feature.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::{collections::BTreeMap, process::Command};

use serde_json::Value;

fn metadata() -> Value {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("run cargo metadata");
    assert!(out.status.success(), "cargo metadata failed");
    serde_json::from_slice(&out.stdout).expect("metadata json")
}

/// Workspace (`bazaar-*`) edges per crate, dev-dependencies included. A crate's dev-dependency
/// on itself (to turn on its own `test-util` kit for its integration tests) is no edge.
fn edges(meta: &Value) -> BTreeMap<String, Vec<String>> {
    let mut map = BTreeMap::new();
    for pkg in meta["packages"].as_array().unwrap() {
        let name = pkg["name"].as_str().unwrap().to_string();
        let deps = pkg["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| !(d["kind"] == "dev" && d["name"] == name.as_str()))
            .filter_map(|d| d["name"].as_str())
            .filter(|n| n.starts_with("bazaar-"))
            .map(str::to_string)
            .collect();
        map.insert(name, deps);
    }
    map
}

/// Allowed edges per domain crate; `None` for the composition roots (`cli`, `server`).
fn allowed(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "bazaar-core" => &[],
        "bazaar-indicators" | "bazaar-options" | "bazaar-data" | "bazaar-store" | "bazaar-risk" => {
            &["bazaar-core"]
        }
        "bazaar-regime" => &["bazaar-core", "bazaar-indicators"],
        "bazaar-strategies" => &[
            "bazaar-core",
            "bazaar-indicators",
            "bazaar-options",
            "bazaar-regime",
        ],
        "bazaar-backtest" => &[
            "bazaar-core",
            "bazaar-strategies",
            "bazaar-risk",
            "bazaar-regime",
            "bazaar-indicators",
        ],
        "bazaar-scanner" => &[
            "bazaar-core",
            "bazaar-strategies",
            "bazaar-regime",
            "bazaar-risk",
            "bazaar-backtest",
        ],
        "bazaar-execution" => &["bazaar-core", "bazaar-risk"],
        "bazaar-paper" => &["bazaar-core", "bazaar-execution"],
        "bazaar-broker" => &["bazaar-core", "bazaar-execution", "bazaar-data"],
        // Composition roots may depend on every crate (`bz-architecture` s2), so no edge list.
        // BZ-511 decision: `bazaar-server` depends on `bazaar-cli` for `compose` (store open,
        // pipeline build) so there is ONE composition; nothing depends on `bazaar-server`.
        // BZ-521 decision: `bazaar-cli` also depends on `bazaar-backtest` (F9 `CostModel`) and
        // `bazaar-paper` (`ChargeSource`) for the cost adapters in `costs.rs`; domain edges unchanged.
        "bazaar-cli" | "bazaar-server" => return None,
        other => panic!("unknown crate {other}: add it to allowed() (new crate = ADR)"),
    })
}

#[test]
fn fifteen_workspace_crates() {
    assert_eq!(
        edges(&metadata()).len(),
        15,
        "update allowed() when adding a crate"
    );
}

#[test]
fn every_edge_is_in_the_allowed_table() {
    for (name, deps) in edges(&metadata()) {
        let Some(ok) = allowed(&name) else { continue };
        for dep in deps {
            assert!(
                ok.contains(&dep.as_str()),
                "{name} -> {dep} is not an allowed edge"
            );
        }
    }
}

#[test]
fn no_domain_crate_depends_on_a_composition_root() {
    for (name, deps) in edges(&metadata()) {
        if allowed(&name).is_none() {
            continue;
        }
        assert!(
            !deps
                .iter()
                .any(|d| d == "bazaar-server" || d == "bazaar-cli"),
            "{name} depends on a composition root"
        );
    }
}

/// BZ-511: the one allowed root-to-root edge is `bazaar-server -> bazaar-cli`, never the reverse.
#[test]
fn only_server_depends_on_cli_and_never_the_reverse() {
    for (name, deps) in edges(&metadata()) {
        if name != "bazaar-server" {
            assert!(
                !deps.iter().any(|d| d == "bazaar-cli"),
                "{name} depends on bazaar-cli"
            );
        }
        if name == "bazaar-cli" {
            assert!(!deps.iter().any(|d| d == "bazaar-server"));
        }
    }
}

/// Every entry reachable from the `default` feature of a package (features, `dep:x`, `x/feat`).
fn default_closure(pkg: &Value) -> Vec<String> {
    let features = pkg["features"].as_object().unwrap();
    let mut seen: Vec<String> = Vec::new();
    let mut todo = vec!["default".to_string()];
    while let Some(f) = todo.pop() {
        if seen.contains(&f) {
            continue;
        }
        if let Some(list) = features.get(&f).and_then(Value::as_array) {
            todo.extend(list.iter().filter_map(Value::as_str).map(str::to_string));
        }
        seen.push(f);
    }
    seen
}

#[test]
fn live_trading_is_in_no_default_feature() {
    let meta = metadata();
    for pkg in meta["packages"].as_array().unwrap() {
        let name = pkg["name"].as_str().unwrap();
        for entry in default_closure(pkg) {
            assert!(
                !entry.contains("live-trading") && !entry.contains("bazaar-broker"),
                "{name}: default features reach `{entry}`"
            );
        }
    }
}

#[test]
fn default_closure_follows_indirect_features() {
    let pkg = serde_json::json!({"features": {
        "default": ["extras"],
        "extras": ["bazaar-broker/live-trading"]
    }});
    assert!(
        default_closure(&pkg)
            .iter()
            .any(|e| e.contains("live-trading"))
    );
}

#[test]
fn broker_is_only_an_optional_dependency() {
    let meta = metadata();
    for pkg in meta["packages"].as_array().unwrap() {
        let name = pkg["name"].as_str().unwrap();
        if allowed(name).is_some() {
            continue;
        }
        for d in pkg["dependencies"].as_array().unwrap() {
            if d["name"] == "bazaar-broker" {
                assert!(
                    d["optional"] == true,
                    "{name}: bazaar-broker must be optional"
                );
            }
        }
    }
}

fn scan_for_all_features(path: &std::path::Path, hits: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            scan_for_all_features(&p, hits);
        } else if std::fs::read_to_string(&p).is_ok_and(|t| t.contains("--all-features")) {
            hits.push(p.display().to_string());
        }
    }
}

#[test]
fn no_recipe_or_workflow_uses_all_features() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let justfile = std::fs::read_to_string(root.join("justfile")).unwrap();
    assert!(
        !justfile.contains("--all-features"),
        "justfile uses --all-features"
    );
    let mut hits = Vec::new();
    scan_for_all_features(&root.join(".github"), &mut hits);
    scan_for_all_features(&root.join("scripts"), &mut hits);
    assert!(hits.is_empty(), "--all-features found in {hits:?}");
}

/// BZ-521 S0: the cost adapters need the F9 model and the paper port as normal dependencies.
#[test]
fn cli_depends_on_backtest_and_paper_for_the_cost_adapters() {
    let e = edges(&metadata());
    let cli = &e["bazaar-cli"];
    assert!(cli.iter().any(|d| d == "bazaar-backtest"));
    assert!(cli.iter().any(|d| d == "bazaar-paper"));
    // No domain crate may depend on the adapters' home.
    assert!(
        e.iter()
            .filter(|(n, _)| allowed(n).is_some())
            .all(|(_, d)| !d.iter().any(|x| x == "bazaar-cli"))
    );
}

/// RISK-417-2 / SEC-417-1: `package -> dependency` (or `package[feature]`) wherever a `test-util`
/// kit is switched on outside a dev-dependency: a normal or build dependency asking for it, or a
/// package feature (other than its own `test-util`) that pulls it in.
fn test_util_enablers(meta: &Value) -> Vec<String> {
    let mut hits = Vec::new();
    for pkg in meta["packages"].as_array().unwrap() {
        let name = pkg["name"].as_str().unwrap();
        for d in pkg["dependencies"].as_array().unwrap() {
            let wants = d["features"]
                .as_array()
                .is_some_and(|f| f.iter().any(|x| x == "test-util"));
            if d["kind"] != "dev" && wants {
                hits.push(format!("{name} -> {}", d["name"].as_str().unwrap_or("?")));
            }
        }
        for (feat, list) in pkg["features"].as_object().unwrap() {
            let mut pulls = list.as_array().unwrap().iter().filter_map(Value::as_str);
            if feat != "test-util" && pulls.any(|e| e == "test-util" || e.ends_with("/test-util")) {
                hits.push(format!("{name}[{feat}]"));
            }
        }
    }
    hits
}

#[test]
fn no_normal_dependency_enables_backtest_test_util() {
    let hits = test_util_enablers(&metadata());
    assert!(
        !hits
            .iter()
            .any(|h| h.ends_with("-> bazaar-backtest") || h.starts_with("bazaar-backtest[")),
        "bazaar-backtest/test-util reachable outside tests: {hits:?}"
    );
}

#[test]
fn architecture_test_util_only_in_dev_dependencies() {
    let hits = test_util_enablers(&metadata());
    assert!(
        hits.is_empty(),
        "test-util enabled outside dev-dependencies: {hits:?}"
    );
    // The check sees a normal, a build and a feature-borne enabler, and lets a dev one by.
    let bad = serde_json::json!({"packages": [{"name": "x",
        "features": {"default": ["y/test-util"], "test-util": ["z/test-util"]},
        "dependencies": [
            {"name": "a", "kind": null, "features": ["test-util"]},
            {"name": "b", "kind": "build", "features": ["test-util"]},
            {"name": "c", "kind": "dev", "features": ["test-util"]}]}]});
    assert_eq!(test_util_enablers(&bad), ["x -> a", "x -> b", "x[default]"]);
}
