//! F9E slice 15c2, AC-116: a `Verdict::Pass` can only be minted by `build_verdict` (RISK-370-3).
//! Written before the code, from the criteria and the shared test list only.
//!
//! The scanner reads Rust tokens (comments and string literals dropped, macro bodies kept), so a
//! line break, spacing around `::` or a comment hides nothing. It fails closed: no files, an
//! unreadable file or a missing allowed site makes the real scan fail, never pass.
//!
//! Names assumed: `bazaar_backtest::verdict::Assessed` with a private field and the read accessor
//! `verdict(&self) -> &Verdict`; the allow-list also holds `crates/core/src/backtest_run.rs`
//! (it defines `Verdict` and only matches on `Verdict::Pass`; see the test list discussion).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

const ALLOWED: [&str; 3] = [
    "crates/backtest/src/verdict.rs",
    "crates/store/src/backtest_runs.rs",
    "crates/core/src/backtest_run.rs",
];

type Tok = (String, usize);

/// Tokens (identifiers, `::` as two `:`, single punctuation) with their line; comments and string
/// and char literals are dropped.
fn tokens(src: &str) -> Vec<Tok> {
    let c: Vec<char> = src.chars().collect();
    let (mut i, mut line) = (0, 1);
    let mut out: Vec<Tok> = Vec::new();
    while i < c.len() {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        if ch == '\n' {
            line += 1;
            i += 1;
        } else if ch.is_whitespace() {
            i += 1;
        } else if ch == '/' && next == Some('/') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && next == Some('*') {
            let mut depth = 0;
            while i < c.len() {
                if c[i] == '/' && c.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if c[i] == '*' && c.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if c[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
        } else if ch == 'r' && matches!(next, Some('"' | '#')) && raw_start(&c, i).is_some() {
            let (hashes, mut j) = raw_start(&c, i).unwrap();
            loop {
                if j >= c.len() {
                    break;
                }
                if c[j] == '\n' {
                    line += 1;
                }
                if c[j] == '"' && (0..hashes).all(|k| c.get(j + 1 + k) == Some(&'#')) {
                    j += 1 + hashes;
                    break;
                }
                j += 1;
            }
            i = j;
        } else if ch == '"' {
            i += 1;
            while i < c.len() && c[i] != '"' {
                if c[i] == '\\' {
                    i += 1;
                }
                if i < c.len() && c[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            i += 1;
        } else if ch == '\'' {
            // A char literal ('x', '\n') is dropped; a lifetime ('a) is not a literal.
            if next == Some('\\') {
                i += 2;
                while i < c.len() && c[i] != '\'' {
                    i += 1;
                }
                i += 1;
            } else if c.get(i + 2) == Some(&'\'') {
                i += 3;
            } else {
                i += 1;
            }
        } else if ch.is_alphanumeric() || ch == '_' {
            let s = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            out.push((c[s..i].iter().collect(), line));
        } else {
            out.push((ch.to_string(), line));
            i += 1;
        }
    }
    out
}

/// For `r"`, `r#"`, `br`-less raw strings: (number of hashes, index after the opening quote).
fn raw_start(c: &[char], i: usize) -> Option<(usize, usize)> {
    let mut j = i + 1;
    let mut h = 0;
    while c.get(j) == Some(&'#') {
        h += 1;
        j += 1;
    }
    (c.get(j) == Some(&'"')).then_some((h, j + 1))
}

fn is(t: &[Tok], i: usize, s: &str) -> bool {
    t.get(i).is_some_and(|x| x.0 == s)
}

fn path_sep(t: &[Tok], i: usize) -> bool {
    is(t, i, ":") && is(t, i + 1, ":")
}

/// Index after the group opened at `open` (a `{`, `(` or `[`), or the end.
fn skip_group(t: &[Tok], open: usize) -> usize {
    let mut depth = 0;
    for (k, x) in t.iter().enumerate().skip(open) {
        match x.0.as_str() {
            "{" | "(" | "[" => depth += 1,
            "}" | ")" | "]" => {
                depth -= 1;
                if depth == 0 {
                    return k + 1;
                }
            }
            _ => {}
        }
    }
    t.len()
}

/// Drops every `#[cfg(test)] ... mod x { .. }` (or `mod x;`); a lone `#[cfg(test)] fn` stays.
fn without_test_modules(t: &[Tok]) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.len() {
        let cfg_test = is(t, i, "#")
            && is(t, i + 1, "[")
            && is(t, i + 2, "cfg")
            && is(t, i + 3, "(")
            && is(t, i + 4, "test")
            && is(t, i + 5, ")")
            && is(t, i + 6, "]");
        if cfg_test {
            let mut j = i + 7;
            while is(t, j, "#") {
                j = skip_group(t, j + 1);
            }
            if is(t, j, "pub") {
                j += 1;
            }
            if is(t, j, "mod") {
                let mut k = j + 2;
                while k < t.len() && !is(t, k, "{") && !is(t, k, ";") {
                    k += 1;
                }
                i = if is(t, k, "{") {
                    skip_group(t, k)
                } else {
                    k + 1
                };
                continue;
            }
        }
        out.push(t[i].clone());
        i += 1;
    }
    out
}

fn is_test_code(path: &str) -> bool {
    let p = Path::new(path);
    p.components().any(|c| c.as_os_str() == "tests")
        || p.file_name().is_some_and(|f| f == "tests.rs")
}

/// Every site in one production file that can name `Verdict::Pass`, as `path:line: form`.
fn sites(path: &str, src: &str) -> Vec<String> {
    let t = without_test_modules(&tokens(src));
    let mut names = vec!["Verdict".to_owned()];
    // Aliases: `use ...::Verdict as V;`, `type V = Verdict;`, `Verdict::{self as V}`.
    for i in 0..t.len() {
        if t[i].0 == "Verdict"
            && is(&t, i + 1, "as")
            && let Some(a) = t.get(i + 2)
        {
            names.push(a.0.clone());
        }
        if t[i].0 == "self"
            && is(&t, i + 1, "as")
            && let Some(a) = t.get(i + 2)
        {
            names.push(a.0.clone());
        }
        if t[i].0 == "type" {
            let mut k = i + 1;
            let mut alias = None;
            while k < t.len() && t[k].0 != ";" {
                if t[k].0 == "=" && alias.is_none() {
                    alias = t.get(i + 1).map(|x| x.0.clone());
                }
                if t[k].0 == "Verdict"
                    && let Some(a) = &alias
                {
                    names.push(a.clone());
                }
                k += 1;
            }
        }
    }
    let mut out = Vec::new();
    let mut hit = |line: usize, form: &str| out.push(format!("{path}:{line}: {form}"));
    for i in 0..t.len() {
        if names.contains(&t[i].0) && path_sep(&t, i + 1) {
            let j = i + 3;
            let line = t[i].1;
            if is(&t, j, "Pass") {
                hit(line, &format!("{}::Pass", t[i].0));
            } else if is(&t, j, "*") {
                hit(line, "glob import of the Verdict variants");
            } else if is(&t, j, "{") {
                let end = skip_group(&t, j);
                if t[j..end].iter().any(|x| x.0 == "Pass" || x.0 == "*") {
                    hit(line, "braced import of Verdict::Pass");
                }
            }
        }
        // `impl Verdict { .. Self::Pass .. }` outside the defining files.
        if t[i].0 == "Self" && path_sep(&t, i + 1) && is(&t, i + 3, "Pass") {
            let in_verdict_impl = (0..i)
                .rev()
                .find(|&k| t[k].0 == "impl")
                .is_some_and(|k| is(&t, k + 1, "Verdict"));
            if in_verdict_impl {
                hit(t[i].1, "Self::Pass in impl Verdict");
            }
        }
    }
    out
}

/// Err names every offending `path:line` (all of them, not the first) over the (path, text) set.
fn scan(files: &[(String, String)]) -> Result<(), String> {
    if files.is_empty() {
        return Err("scan found no source files (fails closed)".to_owned());
    }
    let mut bad = Vec::new();
    for (path, text) in files {
        if ALLOWED.contains(&path.as_str()) || is_test_code(path) {
            continue;
        }
        bad.extend(sites(path, text));
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(bad.join("\n"))
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in
        std::fs::read_dir(dir).unwrap_or_else(|e| panic!("unreadable dir {}: {e}", dir.display()))
    {
        let p = e.unwrap().path();
        if p.is_dir() {
            // Build output, packages, `.git` and other agents' `.claude/worktrees` only: any other
            // dot-dir may hold a workspace member (RISK-419-6).
            if p.file_name().is_some_and(|n| {
                n == "target" || n == "node_modules" || n == ".git" || n == ".claude"
            }) {
                continue;
            }
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn workspace() -> Vec<(String, String)> {
    files_under(&root())
}

/// Every `.rs` under `r` (the workspace root, not only `crates/`: SEC-419-2), path relative.
fn files_under(r: &Path) -> Vec<(String, String)> {
    let mut paths = Vec::new();
    collect(r, &mut paths);
    paths
        .into_iter()
        .map(|p| {
            let rel = p
                .strip_prefix(r)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text =
                std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("unreadable {rel}: {e}"));
            (rel, text)
        })
        .collect()
}

fn one(path: &str, text: &str) -> Result<(), String> {
    scan(&[(path.to_owned(), text.to_owned())])
}

#[test]
fn pass_verdict_only_from_assessment() {
    let files = workspace();
    assert!(files.len() > 100, "scan saw only {} files", files.len());
    // The scan sees the allowed sites, so a silent miss would show here.
    for must in [
        "crates/backtest/src/verdict.rs",
        "crates/store/src/backtest_runs.rs",
    ] {
        let text = &files.iter().find(|f| f.0 == must).expect(must).1;
        assert!(
            !sites(must, text).is_empty(),
            "{must}: no Verdict::Pass site seen; scanner or file moved"
        );
    }
    if let Err(e) = scan(&files) {
        panic!("Verdict::Pass outside the allow-list (only build_verdict mints a Pass):\n{e}");
    }
}

/// SEC-419-2: the scan starts at the workspace root (a root `build.rs` or `xtask/` is seen) and
/// skips only build output, packages, `.git` and `.claude`. RISK-419-6: a member under another
/// dot-dir (`.tools/xcrate/`) compiles, so it is scanned too.
#[test]
fn pass_scan_covers_the_workspace_root() {
    let r = std::env::temp_dir().join(format!("verdict_scan_root_{}", std::process::id()));
    for f in [
        "build.rs",
        "xtask/src/main.rs",
        ".tools/xcrate/src/lib.rs",
        "target/x.rs",
        "node_modules/p/x.rs",
        ".git/x.rs",
        ".claude/w/x.rs",
    ] {
        std::fs::create_dir_all(r.join(f).parent().unwrap()).unwrap();
        std::fs::write(r.join(f), "fn f() { Verdict::Pass { basis: B }; }").unwrap();
    }
    let files = files_under(&r);
    std::fs::remove_dir_all(&r).unwrap();
    let mut seen: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
    seen.sort_unstable();
    assert_eq!(
        seen,
        [".tools/xcrate/src/lib.rs", "build.rs", "xtask/src/main.rs"]
    );
    let e = scan(&files).unwrap_err();
    assert!(
        e.contains("build.rs:1")
            && e.contains("xtask/src/main.rs:1")
            && e.contains(".tools/xcrate/src/lib.rs:1"),
        "{e}"
    );
}

/// Each `Verdict::Pass` in a file as (enclosing fn, shape): `read` is a match arm (`=>` after the
/// braces) or exactly `{ .. }` before `)` (a `matches!` pattern); anything else is `build`.
fn pass_shapes(src: &str) -> Vec<(String, &'static str)> {
    let t = without_test_modules(&tokens(src));
    (0..t.len())
        .filter(|&i| is(&t, i, "Verdict") && path_sep(&t, i + 1) && is(&t, i + 3, "Pass"))
        .map(|i| {
            let f = (0..i).rev().find(|&k| is(&t, k, "fn"));
            let f = f.map_or_else(String::new, |k| t[k + 1].0.clone());
            let end = if is(&t, i + 4, "{") {
                skip_group(&t, i + 4)
            } else {
                i + 4
            };
            let group: Vec<&str> = t[i + 4..end].iter().map(|x| x.0.as_str()).collect();
            let arm = is(&t, end, "=") && is(&t, end + 1, ">");
            let read = arm || (group == ["{", ".", ".", "}"] && is(&t, end, ")"));
            (f, if read { "read" } else { "build" })
        })
        .collect()
}

/// SEC-419-1, CR-419-3: each allowed production file keeps exactly its known sites, by token
/// (test modules dropped, so an early `cfg(test)` item hides nothing after it).
#[test]
fn allowed_files_keep_exactly_their_pinned_pass_sites() {
    let seeded = "fn a() { matches!(v, Verdict::Pass { .. }) } fn b() { f(Verdict::Pass { ..v }) }";
    let shapes = pass_shapes(seeded);
    assert_eq!(shapes, [("a".into(), "read"), ("b".into(), "build")]);
    let pins: [(&str, &[(&str, &str)]); 3] = [
        (
            "crates/backtest/src/verdict.rs",
            &[("build_verdict", "build")],
        ),
        (
            "crates/store/src/backtest_runs.rs",
            &[("write_verdict_in_tx", "read"), ("decode", "build")],
        ),
        (
            "crates/core/src/backtest_run.rs",
            &[("check_universe", "read"), ("from_stored", "read")],
        ),
    ];
    let files = workspace();
    for (path, want) in pins {
        let text = &files.iter().find(|f| f.0 == path).expect(path).1;
        let got = pass_shapes(text);
        let got: Vec<(&str, &str)> = got.iter().map(|(f, s)| (f.as_str(), *s)).collect();
        assert_eq!(got, want, "{path}: Verdict::Pass sites changed");
        let n = sites(path, text).len();
        assert_eq!(n, want.len(), "{path}: an alias or import form names Pass");
    }
}

#[test]
fn pass_scan_refuses_each_form_naming_the_file() {
    let forms = [
        ("plain", "fn f() -> Verdict { Verdict::Pass { basis } }"),
        (
            "qualified",
            "fn f() { let v = bazaar_core::backtest_run::Verdict::Pass { basis: b }; }",
        ),
        ("spaced", "fn f() { let v = Verdict :: Pass { basis: b }; }"),
        (
            "split lines",
            "fn f() { let v = Verdict\n    ::\n    Pass { basis: b }; }",
        ),
        ("glob", "use bazaar_core::backtest_run::Verdict::*;"),
        (
            "braced",
            "use bazaar_core::backtest_run::Verdict::{Fail, Pass};",
        ),
        (
            "braced self",
            "use bazaar_core::backtest_run::Verdict::{self, Pass};",
        ),
        (
            "renamed import",
            "use bazaar_core::backtest_run::Verdict::Pass as Ok2;",
        ),
        (
            "pub re-export",
            "pub use bazaar_core::backtest_run::Verdict::Pass;",
        ),
        (
            "pub glob re-export",
            "pub use bazaar_core::backtest_run::Verdict::*;",
        ),
        (
            "type alias",
            "type V = Verdict;\nfn f() { V::Pass { basis: b }; }",
        ),
        (
            "use alias",
            "use bazaar_core::backtest_run::Verdict as V;\nfn f() { V::Pass { basis: b }; }",
        ),
        (
            "macro body",
            "macro_rules! mint { () => { Verdict::Pass { basis: CostBasis::Dated } }; }",
        ),
        (
            "pattern",
            "fn f(v: Verdict) { if let Verdict::Pass { .. } = v {} }",
        ),
        (
            "lone cfg(test) fn",
            "#[cfg(test)]\nfn helper() {}\nfn f() { Verdict::Pass { basis: b }; }",
        ),
        (
            "test mod closed before the site",
            "#[cfg(test)]\nmod t { fn a() {} }\nfn f() { Verdict::Pass { basis: b }; }",
        ),
        (
            "impl Verdict",
            "impl Verdict { fn p(b: CostBasis) -> Self { Self::Pass { basis: b } } }",
        ),
        (
            "comment beside a real site",
            "// Verdict::Pass is fine here\nfn f() { Verdict::Pass { basis: b }; }",
        ),
        (
            "string beside a real site",
            "const S: &str = \"Verdict::Pass\";\nfn f() { Verdict::Pass { basis: b }; }",
        ),
    ];
    for (name, text) in forms {
        let err = one("crates/cli/src/x.rs", text).expect_err(name);
        assert!(
            err.contains("crates/cli/src/x.rs"),
            "{name}: failure must name the file: {err}"
        );
    }
}

#[test]
fn pass_scan_names_every_bad_file_not_only_the_first() {
    let files = vec![
        (
            "crates/cli/src/a.rs".to_owned(),
            "fn f() { Verdict::Pass { basis: b }; }".to_owned(),
        ),
        (
            "crates/server/src/b.rs".to_owned(),
            "use x::Verdict::*;".to_owned(),
        ),
        (
            "crates/core/tests/ok.rs".to_owned(),
            "fn f() { Verdict::Pass { basis: b }; }".to_owned(),
        ),
    ];
    let err = scan(&files).unwrap_err();
    assert!(err.contains("crates/cli/src/a.rs:1"), "{err}");
    assert!(err.contains("crates/server/src/b.rs:1"), "{err}");
    assert!(!err.contains("ok.rs"), "{err}");
}

#[test]
fn pass_scan_allows_the_three_sites_test_code_and_innocent_text() {
    let site = "fn f() { Verdict::Pass { basis: b }; }\nuse x::Verdict::*;";
    for path in ALLOWED {
        assert_eq!(one(path, site), Ok(()), "{path}");
    }
    assert_eq!(one("crates/backtest/tests/x.rs", site), Ok(()));
    assert_eq!(
        one("crates/backtest/src/verdict/tests/fixes.rs", site),
        Ok(())
    );
    assert_eq!(one("crates/scanner/src/assemble/tests.rs", site), Ok(()));
    let in_test_mod =
        format!("fn prod() {{}}\n#[cfg(test)]\n#[allow(unused)]\nmod tests {{ {site} }}");
    assert_eq!(one("crates/cli/src/x.rs", &in_test_mod), Ok(()));
    assert_eq!(
        one(
            "crates/cli/src/x.rs",
            "#[cfg(test)]\nmod tests;\nfn prod() {}"
        ),
        Ok(())
    );
    // Comments, strings, other enums and look-alike names are not a site.
    let innocent = "// Verdict::Pass\n/* Verdict::Pass\n*/\nconst S: &str = \"Verdict::Pass\";\n\
        const R: &str = r#\"use Verdict::*;\"#;\nfn f() { GateOutcome::Pass { risk_inr: r }; ScanVerdict::Pass; EntryVerdict::Pass; \
        GateVerdict::Pass; Verdict::Fail { reasons }; Verdict::NotAssessed; }";
    assert_eq!(one("crates/cli/src/x.rs", innocent), Ok(()));
}

#[test]
fn pass_scan_allow_list_is_exact_paths_not_prefixes() {
    let site = "fn f() { Verdict::Pass { basis: b }; }";
    for path in [
        "crates/backtest/src/verdict_extra.rs",
        "crates/backtest/src/verdict/mod.rs",
        "crates/cli/src/verdict.rs",
        "crates/other/src/backtest_runs.rs",
        "crates/store/src/backtest_runs_extra.rs",
        "crates/store/src/backtest_runs/mod.rs",
        "crates/backtest/src/attests.rs",
        "crates/backtest/benches/b.rs",
        "crates/backtest/examples/e.rs",
        "crates/backtest/build.rs",
    ] {
        let err = one(path, site).expect_err(path);
        assert!(err.contains(path), "{err}");
    }
}

#[test]
fn pass_scan_fails_closed() {
    assert!(scan(&[]).unwrap_err().contains("no source files"));
}

// ---- construction rights (AC-116: private field, read accessor only, no constructor) ----

fn verdict_src() -> Vec<Tok> {
    let text = std::fs::read_to_string(root().join("crates/backtest/src/verdict.rs")).unwrap();
    without_test_modules(&tokens(&text))
}

/// Tokens of the group that follows the first `start` sequence at or after the token `from`.
fn body_after(t: &[Tok], head: &[&str]) -> Option<(usize, usize)> {
    let at = (0..t.len()).find(|&i| head.iter().enumerate().all(|(k, h)| is(t, i + k, h)))?;
    let open = (at..t.len()).find(|&k| is(t, k, "{") || is(t, k, "("))?;
    Some((open, skip_group(t, open)))
}

#[test]
fn assessed_has_no_public_way_to_be_built() {
    let t = verdict_src();
    let (open, end) =
        body_after(&t, &["pub", "struct", "Assessed"]).expect("pub struct Assessed in verdict.rs");
    let body = &t[open..end];
    assert!(
        !body.iter().any(|x| x.0 == "pub"),
        "Assessed has a pub field: {:?}",
        body.iter().map(|x| &x.0).collect::<Vec<_>>()
    );
    // No derive(Default) on the struct: tokens between the previous item end and the struct.
    let at = (0..t.len())
        .find(|&i| is(&t, i, "struct") && is(&t, i + 1, "Assessed"))
        .unwrap();
    let start = (0..at)
        .rev()
        .find(|&k| matches!(t[k].0.as_str(), "}" | ";"))
        .map_or(0, |k| k + 1);
    assert!(
        !t[start..at].iter().any(|x| x.0 == "Default"),
        "Assessed derives Default"
    );
    // The inherent impl: only the read accessor, no constructor of any kind.
    let (o, e) = body_after(&t, &["impl", "Assessed"]).expect("impl Assessed with the accessor");
    let imp = &t[o..e];
    assert!(
        imp.iter().any(|x| x.0 == "verdict"),
        "no `verdict` read accessor"
    );
    assert!(
        !imp.iter().any(|x| x.0 == "Self"),
        "impl Assessed returns or builds Self"
    );
    for i in 0..imp.len() {
        if imp[i].0 == "-" && is(imp, i + 1, ">") {
            assert!(
                !is(imp, i + 2, "Assessed"),
                "impl Assessed has a fn returning Assessed"
            );
        }
        if imp[i].0 == "fn" {
            let name = &imp[i + 1].0;
            assert!(
                name == "verdict",
                "impl Assessed holds a fn other than the accessor: {name}"
            );
        }
    }
    // Exactly one fn in the file returns Assessed, and it is build_verdict.
    let returns: Vec<&str> = (0..t.len())
        .filter(|&i| t[i].0 == "-" && is(&t, i + 1, ">") && is(&t, i + 2, "Assessed"))
        .map(|i| {
            (0..i)
                .rev()
                .find(|&k| t[k].0 == "fn")
                .map_or("?", |k| t[k + 1].0.as_str())
        })
        .collect();
    assert_eq!(
        returns,
        vec!["build_verdict"],
        "only build_verdict returns Assessed"
    );
}

#[test]
fn assessed_has_no_default_from_or_other_impl_anywhere() {
    for (path, text) in workspace() {
        if is_test_code(&path) {
            continue;
        }
        let t = without_test_modules(&tokens(&text));
        for i in 0..t.len() {
            if t[i].0 == "impl" {
                let head_end = (i..t.len())
                    .find(|&k| is(&t, k, "{") || is(&t, k, ";"))
                    .unwrap_or(t.len());
                let head: Vec<&str> = t[i..head_end].iter().map(|x| x.0.as_str()).collect();
                let for_assessed = head.windows(2).any(|w| w == ["for", "Assessed"]);
                assert!(
                    !for_assessed,
                    "{path}:{}: trait impl for Assessed (Default/From forbidden): {head:?}",
                    t[i].1
                );
                let from_verdict = head.contains(&"From")
                    && head.contains(&"Verdict")
                    && head.contains(&"Assessed");
                assert!(
                    !from_verdict,
                    "{path}:{}: From<Verdict> for Assessed: {head:?}",
                    t[i].1
                );
            }
        }
    }
}

#[test]
fn assessed_is_exported_for_the_seal() {
    let lib = std::fs::read_to_string(root().join("crates/backtest/src/lib.rs")).unwrap();
    assert!(
        lib.contains("pub mod verdict"),
        "lib.rs must keep `pub mod verdict` (Assessed lives there)"
    );
    let v = verdict_src();
    assert!(
        (0..v.len())
            .any(|i| is(&v, i, "pub") && is(&v, i + 1, "struct") && is(&v, i + 2, "Assessed"))
    );
}

// ---- the seal and run_input (cli/src/backtest) ----

fn cli_backtest_files() -> Vec<(String, String)> {
    workspace()
        .into_iter()
        .filter(|f| f.0.starts_with("crates/cli/src/backtest"))
        .collect()
}

#[test]
fn seal_takes_assessed_never_a_bare_verdict() {
    // Placeholder for the seal half until 16b2 adds a `*seal*` fn and requires it here (CR-419-1);
    // today it checks only that no fn in cli/src/backtest takes a bare `Verdict`.
    let files = cli_backtest_files();
    assert!(
        !files.is_empty(),
        "crates/cli/src/backtest not found (fails closed)"
    );
    let record = &files
        .iter()
        .find(|f| f.0 == "crates/cli/src/backtest/record.rs")
        .expect("record.rs")
        .1;
    assert!(
        record.contains("Assessed"),
        "record.rs doc must say the seal takes `Assessed`"
    );
    for (path, text) in &files {
        let t = without_test_modules(&tokens(text));
        for i in 0..t.len() {
            if t[i].0 != "fn" {
                continue;
            }
            let Some(open) = (i..t.len()).find(|&k| is(&t, k, "(")) else {
                continue;
            };
            let params = &t[open..skip_group(&t, open)];
            // A parameter typed by the bare `Verdict` enum (also `&Verdict`, `core::Verdict`).
            let bare =
                (0..params.len()).any(|k| params[k].0 == "Verdict" && !is(params, k + 1, ":"));
            assert!(
                !bare,
                "{path}:{}: fn {} takes a bare Verdict; the seal takes Assessed",
                t[i].1,
                t[i + 1].0
            );
            if t[i + 1].0.contains("seal") {
                assert!(
                    params.iter().any(|x| x.0 == "Assessed"),
                    "{path}:{}: fn {} must take Assessed",
                    t[i].1,
                    t[i + 1].0
                );
            }
        }
    }
}

#[test]
fn run_input_keeps_not_assessed() {
    let files = cli_backtest_files();
    let text = &files
        .iter()
        .find(|f| f.0 == "crates/cli/src/backtest/record.rs")
        .expect("record.rs")
        .1;
    let t = without_test_modules(&tokens(text));
    let at = (0..t.len())
        .find(|&i| is(&t, i, "fn") && is(&t, i + 1, "run_input"))
        .expect("fn run_input");
    let open = (at..t.len()).find(|&k| is(&t, k, "{")).unwrap();
    let body = &t[open..skip_group(&t, open)];
    let has = |name: &str| {
        (0..body.len())
            .any(|k| body[k].0 == "Verdict" && path_sep(body, k + 1) && is(body, k + 3, name))
    };
    assert!(
        has("NotAssessed"),
        "run_input must set Verdict::NotAssessed"
    );
    assert!(!has("Pass") && !has("Fail"), "run_input must not assess");
    assert!(
        !body.iter().any(|x| x.0 == "Assessed"),
        "run_input must not take or build an Assessed"
    );
}
