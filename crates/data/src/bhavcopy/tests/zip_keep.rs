//! Slice 11b0a (AC-518): `download_zip` hands back exactly the served zip, and `check_zip`
//! accepts it for its own day only.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::duplicate_mod
)]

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

/// One loopback "door": a fn that can switch loopback (http, ports) on. `gated` says whether it
/// carries `#[cfg(test)]` or a `test-util` feature gate within 4 lines above the `fn`.
#[derive(Debug)]
struct Door {
    line: usize,
    fn_name: String,
    gated: bool,
}

/// Arguments of the call whose `(` is at byte `open` of `lines[i]`, split at top-level commas.
fn call_args(lines: &[&str], i: usize, open: usize) -> Vec<String> {
    let (mut depth, mut args, mut cur) = (0i32, Vec::new(), String::new());
    let mut j = i;
    let mut text = lines[i][open..].to_owned();
    loop {
        for ch in text.chars() {
            match ch {
                '(' | '[' | '{' => {
                    depth += 1;
                    if depth > 1 {
                        cur.push(ch);
                    }
                }
                ')' | ']' | '}' => {
                    depth -= 1;
                    if depth == 0 {
                        args.push(cur.trim().to_owned());
                        return args;
                    }
                    cur.push(ch);
                }
                ',' if depth == 1 => args.push(std::mem::take(&mut cur).trim().to_owned()),
                _ if depth >= 1 => cur.push(ch),
                _ => {}
            }
        }
        j += 1;
        if j >= lines.len() {
            return args;
        }
        text = lines[j].to_owned();
        cur.push(' ');
    }
}

/// A bare `loopback` argument is a pass-through only inside one of the four sinks whose own
/// signature declares `loopback: bool`; anywhere else it is a door.
fn sink_passes_own_flag(lines: &[&str], i: usize) -> bool {
    let Some(fn_at) = lines[..=i].iter().rposition(|l| l.contains("fn ")) else {
        return false;
    };
    let name = lines[fn_at]
        .split("fn ")
        .nth(1)
        .and_then(|r| r.split(['(', '<']).next())
        .unwrap_or("")
        .trim();
    if !["build", "build_url", "checked_url", "http_client"].contains(&name) {
        return false;
    }
    let mut sig = String::new();
    for l in &lines[fn_at..] {
        sig.push_str(l);
        sig.push(' ');
        if l.contains('{') || l.contains(';') {
            break;
        }
    }
    sig.contains("loopback: bool")
}

/// True when a sink call on line `i` passes anything but an allowed value as the loopback flag.
fn risky_call(lines: &[&str], i: usize) -> bool {
    let mut risky = false;
    for (name, idx, allow_self) in [
        ("build(", 1usize, false),
        ("build_url(", 2, true),
        ("checked_url(", 2, true),
        ("http_client(", 1, true),
    ] {
        let mut at = 0;
        while let Some(k) = lines[i][at..].find(name) {
            let pos = at + k;
            at = pos + name.len();
            let before = lines[i][..pos].chars().last();
            // A builder's `.build()` or `rebuild(` is not a call to ours.
            if before == Some('.') || before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let args = call_args(lines, i, pos + name.len() - 1);
            if let Some(a) = args.get(idx) {
                // `Scheme::Https` is the Kite client's production-only scheme.
                let passes = a == "false"
                    || a == "Scheme::Https"
                    || (allow_self && a == "self.loopback")
                    || (a == "loopback" && sink_passes_own_flag(lines, i));
                risky |= !passes;
            }
        }
    }
    risky
}

/// Struct literal field `loopback: X` or shorthand `loopback` (after `{`, `,` or line start).
fn risky_field(code: &str) -> bool {
    let mut risky = false;
    let mut at = 0;
    while let Some(k) = code[at..].find("loopback") {
        let pos = at + k;
        at = pos + "loopback".len();
        let prev = code[..pos].trim_end().chars().last();
        if !matches!(prev, None | Some('{' | ',')) {
            continue;
        }
        let rest = code[at..].trim_start();
        if let Some(v) = rest.strip_prefix(':') {
            let v = v.split([',', '}']).next().unwrap_or("").trim();
            risky |= v != "bool" && v != "false";
        } else if rest.is_empty() || rest.starts_with([',', '}']) {
            risky = true;
        }
    }
    risky
}

/// Only the attribute/doc lines directly above the fn at `fn_at` count (not an earlier fn's gate).
fn fn_is_gated(lines: &[&str], fn_at: usize) -> bool {
    lines[..fn_at]
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.starts_with("#[") || l.starts_with("///"))
        .any(|l| {
            l == "#[cfg(test)]"
                || l == "#[cfg(feature = \"test-util\")]"
                || l == "#[cfg(any(test, feature = \"test-util\"))]"
        })
}

/// Every fn (except `fn build` itself, which only stores what it is given) that passes anything
/// but the literal `false` as the loopback value: `build(c, X)`, `Self::build(c, X)`,
/// `build_url(c, d, X)` (X may be `self.loopback`), or a struct literal `loopback: X` / shorthand.
fn doors(text: &str) -> Vec<Door> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<Door> = Vec::new();
    for i in 0..lines.len() {
        let code = lines[i].trim();
        if code.starts_with("//")
            || [
                "fn build(",
                "fn build_url(",
                "fn checked_url(",
                "fn http_client(",
            ]
            .iter()
            .any(|sig| code.contains(sig))
        {
            continue;
        }
        let mut risky = risky_call(&lines, i);
        risky |= risky_field(code);
        if !risky {
            continue;
        }
        // The enclosing fn search includes line i, so a one-line fn is found.
        let Some(fn_at) = lines[..=i].iter().rposition(|l| l.contains("fn ")) else {
            out.push(Door {
                line: i + 1,
                fn_name: "<none>".into(),
                gated: false,
            });
            continue;
        };
        let name = lines[fn_at]
            .split("fn ")
            .nth(1)
            .and_then(|r| r.split(['(', '<']).next())
            .unwrap_or("?")
            .trim()
            .to_owned();
        if name == "build" {
            continue;
        }
        let gated = fn_is_gated(&lines, fn_at);
        if !out.iter().any(|d| d.fn_name == name) {
            out.push(Door {
                line: fn_at + 1,
                fn_name: name,
                gated,
            });
        }
    }
    out
}

fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("tests/zip_keep.rs") {
            out.push(p);
        }
    }
}

/// Rule broken by one manifest line, or None. `table` is the current `[..]` header.
fn manifest_rule(is_data: bool, table: &str, line: &str) -> Option<&'static str> {
    let l = line.trim();
    if l.starts_with('#') {
        return None;
    }
    if table == "[features]" {
        if l.contains("bazaar-data/test-util") || l.contains("bazaar-data?/test-util") {
            return Some("a [features] line enables bazaar-data/test-util");
        }
        if is_data && l.contains("test-util") && !l.starts_with("test-util") {
            return Some(
                "in bazaar-data [features] only the `test-util = [..]` line may name test-util",
            );
        }
    }
    let normal = !table.contains("dev-dependencies") && table.contains("dependencies");
    let on_data = l.contains("bazaar-data") || table.contains("bazaar-data");
    if normal && on_data && l.contains("test-util") {
        return Some("a non-dev dependency table enables test-util on bazaar-data");
    }
    None
}

fn scan_manifest(is_data: bool, text: &str) -> Vec<(String, &'static str)> {
    let mut table = String::new();
    let mut hits = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') && !l.starts_with("[\"") && !l.starts_with("['") && !l.contains('=') {
            table = l.to_owned();
            continue;
        }
        if let Some(rule) = manifest_rule(is_data, &table, line) {
            hits.push((l.to_owned(), rule));
        }
    }
    hits
}

#[test]
fn loopback_guard_catches_pass_through_doors_and_feature_chains() {
    // The guard's own scanner on synthetic text: each bad shape is refused, legal ones pass.
    let bad = [
        "pub fn with_http(c: &C, allow: bool) -> R {\n    Self::build(c, allow)\n}\n",
        "pub fn from_cfg(c: &C) -> R {\n    Self::build(c, c.allow_http)\n}\n",
        "pub fn multi(c: &C) -> R {\n    Self::build(\n        c,\n        true,\n    )\n}\n",
        "pub fn lit(c: &C) -> Self {\n    Self { loopback: true, x }\n}\n",
        "pub fn short(c: &C, loopback: bool) -> Self {\n    Self {\n        loopback,\n    }\n}\n",
        "pub fn url(&self, d: D) -> R {\n    build_url(&self.config, d, true)\n}\n",
        "#[cfg(test)]\nfn a() {}\npub fn one_line() -> R { Self::build(c, true) }\n",
        "pub fn url2(c: &C, t: &str) -> R {\n    checked_url(c, t, true)\n}\n",
        "pub fn cl(c: &C) -> R {\n    http_client(c, true)\n}\n",
        "fn build_url(c: &C, d: D, loopback: bool) -> R {\n    checked_url(c, t, true)\n}\n",
        "fn build_url(c: &C, d: D, loopback: bool) -> R {\n    checked_url(c, t, allow)\n}\n",
        "pub fn with_http(c: &C, loopback: bool) -> R {\n    Self::build(c, loopback)\n}\n",
        "fn other(c: &C, t: &str, loopback: bool) -> R {\n    checked_url(c, t, loopback)\n}\n",
    ];
    for (n, text) in bad.iter().enumerate() {
        let d = doors(text);
        assert!(
            d.iter().any(|d| !d.gated),
            "case {n} not caught: {d:?}\n{text}"
        );
    }
    let good = [
        "pub fn new(c: &C) -> R {\n    Self::build(c, false)\n}\n",
        "fn check(&self, d: D) -> R {\n    build_url(&self.config, d, self.loopback)\n}\n",
        "fn build(c: &C, loopback: bool) -> R {\n    Ok(Self {\n        loopback,\n    })\n}\n",
        "struct S {\n    loopback: bool,\n}\n",
        "pub fn checked_url(c: &C, t: &str, loopback: bool) -> R {\n    Ok(())\n}\n",
        "pub fn http_client(c: &C, loopback: bool) -> R {\n    Ok(())\n}\n",
        "fn f(&self, t: &str) -> R {\n    checked_url(&self.c, t, self.loopback)\n}\n",
        "fn g(&self) -> R {\n    http_client(&self.c, false)\n}\n",
        "fn build_url(c: &C, d: D, loopback: bool) -> R {\n    checked_url(c, t, loopback)\n}\n",
        "fn build(c: &C, loopback: bool) -> R {\n    http_client(c, loopback)\n}\n",
        "#[cfg(feature = \"test-util\")]\npub fn for_loopback(c: &C) -> R {\n    Self::build(c, true)\n}\n",
    ];
    for (n, text) in good.iter().enumerate() {
        let d = doors(text);
        assert!(
            d.iter().all(|d| d.gated),
            "good case {n} flagged: {d:?}\n{text}"
        );
    }
    let bad_manifests = [
        (
            false,
            "[features]\ndefault = [\n    \"test-util\",\n]\nlive-trading = [\"x\", \"bazaar-data/test-util\"]\n",
        ),
        (
            false,
            "[features]\ndefault = [\"x\"]\nx = [\"bazaar-data?/test-util\"]\n",
        ),
        (
            true,
            "[features]\ndefault = [\n    \"a\",\n    \"test-util\",\n]\ntest-util = []\n",
        ),
        (
            true,
            "[features]\ndefault = [\"x\"]\nx = [\"test-util\"]\ntest-util = []\n",
        ),
        (
            false,
            "[dependencies]\nbazaar-data = { path = \"../data\", features = [\"test-util\"] }\n",
        ),
        (
            false,
            "[target.'cfg(unix)'.dependencies]\nbazaar-data = { path = \"../data\", features = [\"test-util\"] }\n",
        ),
        (
            false,
            "[build-dependencies.bazaar-data]\npath = \"../data\"\nfeatures = [\"test-util\"]\n",
        ),
    ];
    for (n, (is_data, text)) in bad_manifests.iter().enumerate() {
        assert!(
            !scan_manifest(*is_data, text).is_empty(),
            "manifest case {n} not caught\n{text}"
        );
    }
    let good_manifests = [
        (true, "[features]\ndefault = []\ntest-util = []\n"),
        (
            false,
            "[features]\ndefault = []\n[dev-dependencies]\nbazaar-data = { path = \"../data\", features = [\"test-util\"] }\n",
        ),
    ];
    for (n, (is_data, text)) in good_manifests.iter().enumerate() {
        assert!(
            scan_manifest(*is_data, text).is_empty(),
            "good manifest {n} flagged"
        );
    }
}

/// What a `mod x;` line in `parent` pulls in: whether it sits under `#[cfg(test)]` (other
/// attributes may sit above it), and the files it can mean. `#[path = ".."]` is relative to the
/// parent's own directory; otherwise `x.rs` or `x/mod.rs` under the parent's module directory.
fn mod_decls(parent: &std::path::Path, text: &str) -> Vec<(bool, Vec<std::path::PathBuf>)> {
    let lines: Vec<&str> = text.lines().collect();
    let name = parent.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let own_dir = parent.parent().unwrap_or(parent);
    let mod_dir = if ["mod.rs", "lib.rs", "main.rs"].contains(&name) {
        own_dir.to_path_buf()
    } else {
        own_dir.join(name.trim_end_matches(".rs"))
    };
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        // Any visibility: `pub`, `pub(crate)`, `pub(super)`, `pub(in ..)`.
        let t = match t.strip_prefix("pub") {
            Some(r) if r.starts_with('(') => r.split_once(')').map_or(t, |(_, m)| m.trim_start()),
            Some(r) if r.starts_with(' ') => r.trim_start(),
            _ => t,
        };
        let Some(m) = t.strip_prefix("mod ").and_then(|r| r.strip_suffix(';')) else {
            continue;
        };
        let attrs: Vec<&str> = lines[..i]
            .iter()
            .rev()
            .map(|l| l.trim())
            .take_while(|l| l.starts_with("#[") || l.starts_with("///"))
            .collect();
        let path_attr = attrs.iter().find_map(|a| {
            let r = a.strip_prefix("#[path = \"")?;
            Some(r.trim_end_matches(']').trim_end_matches('"'))
        });
        let targets = match path_attr {
            Some(p) => vec![own_dir.join(p)],
            // A file reached through `#[path]` resolves children next to itself, so a
            // non-mod-rs parent also tries its own directory.
            None => vec![
                mod_dir.join(format!("{m}.rs")),
                mod_dir.join(m).join("mod.rs"),
                own_dir.join(format!("{m}.rs")),
            ],
        };
        out.push((attrs.contains(&"#[cfg(test)]"), targets));
    }
    out
}

/// Files that build only under `#[cfg(test)]`: declared by a gated `mod x;` line, directly or
/// through another test-only file. A file merely named `tests.rs`, or kept in `tests/`, is not
/// trusted unless its parent declares it gated.
///
/// A file is skipped only when ALL hold: it is a tests file by name (`tests.rs` or under a
/// `tests/` folder below `src`), a gated declaration reaches it, and no declaration in a file
/// that is not itself skipped names it ungated. A gated `mod client;` or `#[path]` that merely
/// shares a name or path with a production file never removes that file from the scan.
fn test_only_files(
    texts: &[(std::path::PathBuf, String)],
) -> std::collections::HashSet<std::path::PathBuf> {
    let by_name = |p: &std::path::PathBuf| {
        let comps: Vec<_> = p
            .components()
            .map(std::path::Component::as_os_str)
            .collect();
        let below = comps.iter().rposition(|c| *c == "src").map_or(0, |i| i + 1);
        p.file_name().is_some_and(|n| n == "tests.rs")
            || comps[below..].iter().any(|c| *c == "tests")
    };
    let mut set = std::collections::HashSet::new();
    loop {
        let before = set.len();
        for (path, text) in texts {
            for (gated, targets) in mod_decls(path, text) {
                if gated || set.contains(path) {
                    set.extend(targets.into_iter().filter(by_name));
                }
            }
        }
        if set.len() == before {
            break;
        }
    }
    // Drop any file a non-skipped file also declares ungated; repeat until stable.
    loop {
        let ungated: Vec<std::path::PathBuf> = texts
            .iter()
            .filter(|(p, _)| !set.contains(p))
            .flat_map(|(p, t)| mod_decls(p, t))
            .filter(|(gated, _)| !gated)
            .flat_map(|(_, targets)| targets)
            .collect();
        let before = set.len();
        set.retain(|p| !ungated.contains(p));
        if set.len() == before {
            return set;
        }
    }
}

/// Lines in `parent` that point at a tests file (`tests.rs`, or anything under `tests/`)
/// without `#[cfg(test)]` on the declaration, plus any `include!` of a `tests/` file.
fn ungated_test_refs(parent: &std::path::Path, text: &str) -> Vec<String> {
    let own_dir = parent.parent().unwrap_or(parent);
    let is_tests_file = |p: &std::path::PathBuf| {
        let rel = p.strip_prefix(own_dir).unwrap_or(p);
        rel.file_name().is_some_and(|n| n == "tests.rs")
            || rel.components().any(|c| c.as_os_str() == "tests")
    };
    let mut bad: Vec<String> = mod_decls(parent, text)
        .into_iter()
        .filter(|(gated, targets)| !gated && targets.iter().any(is_tests_file))
        .map(|(_, targets)| format!("ungated mod declaration for {targets:?}"))
        .collect();
    bad.extend(
        text.lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("//") && l.contains("include!(") && l.contains("tests/"))
            .map(|l| format!("include! of a tests/ file: {l}")),
    );
    bad
}

#[test]
fn skipped_test_modules_are_cfg_test() {
    // Fixtures: each shape lacks `#[cfg(test)]` (or is an `include!`) and is flagged.
    let p = std::path::Path::new("/x/src/a.rs");
    let bad = [
        "mod tests;\n",
        "#[allow(clippy::unwrap_used)]\nmod tests;\n",
        "#[path = \"tests/acc.rs\"]\nmod acc;\n",
        "pub(crate) mod tests;\n",
        "pub(super) mod tests;\n",
        "pub(in crate::x) mod tests;\n",
        "const T: &str = include!(\"tests/data.rs\");\n",
        "#[cfg(test)]\nmod t {\n}\ninclude!(\"a/tests/x.rs\");\n",
    ];
    for (n, text) in bad.iter().enumerate() {
        assert!(
            !ungated_test_refs(p, text).is_empty(),
            "case {n} not flagged: {text}"
        );
    }
    let good = [
        "#[cfg(test)]\nmod tests;\n",
        "#[cfg(test)]\n#[allow(clippy::unwrap_used)]\nmod tests;\n",
        "#[cfg(test)]\n#[path = \"tests/acc.rs\"]\nmod acc;\n",
        "mod plain;\n",
        "#[cfg(test)]\npub(super) mod tests;\n",
        "#[cfg(test)]\npub(in crate::x) mod tests;\n",
    ];
    for (n, text) in good.iter().enumerate() {
        assert!(
            ungated_test_refs(p, text).is_empty(),
            "good {n} flagged: {text}"
        );
    }
    // The real tree: every declaration of a tests file is gated, in every non-test-only file.
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    let texts: Vec<_> = files
        .into_iter()
        .map(|f| {
            let t = std::fs::read_to_string(&f).unwrap();
            (f, t)
        })
        .collect();
    let test_only = test_only_files(&texts);
    for (f, text) in texts.iter().filter(|(f, _)| !test_only.contains(f)) {
        let bad = ungated_test_refs(f, text);
        assert!(bad.is_empty(), "{}: {bad:?}", f.display());
    }
    gated_decls_never_hide_production_files();
}

/// The scan reaches beyond bhavcopy: `nse_archive.rs`, the Kite client and `instruments/` are in it.
fn assert_scans_all_of_src(sources: &[std::path::PathBuf]) {
    let has = |part: &str| sources.iter().any(|p| p.to_string_lossy().contains(part));
    assert!(sources.len() >= 10, "scan found too few files: {sources:?}");
    assert!(
        has("src/nse_archive.rs"),
        "src/nse_archive.rs is not scanned"
    );
    assert!(has("kite/client.rs"), "kite/client.rs is not scanned");
    assert!(has("src/instruments/"), "instruments/ is not scanned");
    assert!(has("src/bhavcopy/"), "bhavcopy/ is not scanned");
}

#[test]
fn loopback_sink_scan_covers_all_of_data_src() {
    // Fixture text as if a production file outside bhavcopy turned loopback on: it is flagged.
    let fixtures = [
        (
            "kite/client.rs",
            "pub fn url(c: &C, t: &str) -> R {\n    nse_archive::checked_url(c, t, true)\n}\n",
        ),
        (
            "instruments/refresh.rs",
            "pub fn cl(c: &C) -> R {\n    http_client(c, true)\n}\n",
        ),
    ];
    for (file, text) in fixtures {
        let d = doors(text);
        assert!(d.iter().any(|d| !d.gated), "{file}: not flagged: {d:?}");
    }
    let mut sources = Vec::new();
    rs_files(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut sources,
    );
    assert_scans_all_of_src(&sources);

    gated_decls_never_hide_production_files();
}

/// A gated declaration must not take a production file out of the scan (RISK-439-1/-2).
fn gated_decls_never_hide_production_files() {
    let at = |p: &str| std::path::PathBuf::from(p);
    let skipped_of = |files: &[(&str, &str)], target: &str| {
        let texts: Vec<_> = files
            .iter()
            .map(|(p, t)| (at(p), (*t).to_owned()))
            .collect();
        test_only_files(&texts).contains(&at(target))
    };
    for (files, target) in [
        // (1) a gated `mod client;` in kite/session.rs leaves kite/client.rs scanned
        (
            vec![
                ("/x/src/kite/session.rs", "#[cfg(test)]\nmod client;\n"),
                ("/x/src/kite/client.rs", ""),
            ],
            "/x/src/kite/client.rs",
        ),
        // (2) a gated #[path] to nse_archive.rs leaves it scanned
        (
            vec![
                (
                    "/x/src/session.rs",
                    "#[cfg(test)]\n#[path = \"nse_archive.rs\"]\nmod na;\n",
                ),
                ("/x/src/nse_archive.rs", ""),
            ],
            "/x/src/nse_archive.rs",
        ),
        // (3) kite/tests.rs gated in mod.rs but declared ungated through #[path] elsewhere
        (
            vec![
                ("/x/src/kite/mod.rs", "#[cfg(test)]\nmod tests;\n"),
                ("/x/src/kite/other.rs", "#[path = \"tests.rs\"]\nmod t;\n"),
                ("/x/src/kite/tests.rs", ""),
            ],
            "/x/src/kite/tests.rs",
        ),
        // (4) RISK-439-2: gated `mod limiter;` in quote.rs, production limiter.rs via mod.rs
        (
            vec![
                ("/x/src/kite/mod.rs", "mod limiter;\n"),
                ("/x/src/kite/quote.rs", "#[cfg(test)]\nmod limiter;\n"),
                ("/x/src/kite/limiter.rs", ""),
            ],
            "/x/src/kite/limiter.rs",
        ),
        // (5) RISK-439-3: the ungated #[path] declaration is `pub(super)`
        (
            vec![
                ("/x/src/kite/mod.rs", "#[cfg(test)]\nmod tests;\n"),
                (
                    "/x/src/kite/other.rs",
                    "#[path = \"tests.rs\"]\npub(super) mod t;\n",
                ),
                ("/x/src/kite/tests.rs", ""),
            ],
            "/x/src/kite/tests.rs",
        ),
    ] {
        assert!(!skipped_of(&files, target), "{target} wrongly skipped");
    }
    // A `tests.rs` under an ungated `mod tests;` is NOT skipped; under `#[cfg(test)]` it is.
    let child = (at("/x/src/kite/tests.rs"), String::new());
    for (parent_text, skipped) in [
        ("mod tests;\n", false),
        ("#[allow(dead_code)]\nmod tests;\n", false),
        ("#[cfg(test)]\nmod tests;\n", true),
    ] {
        let texts = [
            (at("/x/src/kite/mod.rs"), parent_text.to_owned()),
            child.clone(),
        ];
        assert_eq!(
            test_only_files(&texts).contains(&child.0),
            skipped,
            "{parent_text}"
        );
    }
}

#[test]
fn every_loopback_constructor_is_test_only() {
    // Slice 11b0b (AC-519), widened in 12a (RISK-439-1): every fn under crates/data/src (all
    // folders) that can turn loopback on (literal, pass-through or config-driven) carries
    // #[cfg(test)] or a test-util gate; and no manifest enables bazaar-data/test-util outside
    // [dev-dependencies] or through [features].
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    rs_files(&root.join("src"), &mut sources);
    assert_scans_all_of_src(&sources);
    let mut found = 0;
    let texts: Vec<_> = sources
        .iter()
        .map(|p| (p.clone(), std::fs::read_to_string(p).unwrap()))
        .collect();
    let test_only = test_only_files(&texts);
    for (path, text) in &texts {
        // Only a file a parent declares under `#[cfg(test)]` is test-only; a name proves nothing.
        if test_only.contains(path) {
            continue;
        }
        for d in doors(text) {
            found += 1;
            assert!(
                d.gated,
                "{}:{}: fn {} can turn loopback on and must sit under #[cfg(test)] or #[cfg(feature = \"test-util\")]",
                path.display(),
                d.line,
                d.fn_name
            );
        }
    }
    assert!(
        found >= 2,
        "both loopback constructors (for_loopback_test, for_loopback) must be found, got {found}"
    );

    let ws = root.join("../..");
    let mut manifests = vec![(false, ws.join("Cargo.toml"))];
    for entry in std::fs::read_dir(ws.join("crates")).unwrap() {
        let dir = entry.unwrap().path();
        let m = dir.join("Cargo.toml");
        if m.exists() {
            manifests.push((dir.ends_with("data"), m));
        }
    }
    for (is_data, m) in manifests {
        let text = std::fs::read_to_string(&m).unwrap();
        if let Some((line, rule)) = scan_manifest(is_data, &text).into_iter().next() {
            panic!("{}: `{line}`: {rule}", m.display());
        }
    }
}
