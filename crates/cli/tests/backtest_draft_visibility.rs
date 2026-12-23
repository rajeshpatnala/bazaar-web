//! F9E slice 15a6: the walk-forward draft type and the params helpers stay inside
//! `cli::backtest` (AC-90, security review): the helpers `pub(super)` or private, never
//! re-exported; the draft (returned since slice 15a) has no pub field and no constructor.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn src() -> Vec<(PathBuf, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    files
        .into_iter()
        .map(|p| {
            let t = fs::read_to_string(&p).unwrap();
            (p, t)
        })
        .collect()
}

#[test]
fn walk_forward_draft_visibility_scan() {
    let files = src();
    let mut declared = 0;
    for (p, text) in &files {
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        for (n, &line) in lines.iter().enumerate() {
            // RISK-351-4: no trait impl on the draft (From, Into, Deref, AsRef, ...), only its own.
            if line.starts_with("impl") && line.contains("WalkForwardDraft") {
                assert_eq!(
                    line,
                    "impl WalkForwardDraft {",
                    "{}: trait impl",
                    p.display()
                );
            }
            if line.contains("struct WalkForwardDraft") {
                declared += 1;
                // RISK-351-4: the derives above the struct copy or serialize nothing.
                let attrs = lines[..n]
                    .iter()
                    .rev()
                    .take_while(|l| l.starts_with("#["))
                    .copied();
                for a in attrs.filter(|a| a.starts_with("#[derive")) {
                    let bad = ["Clone", "Copy", "Serialize", "Deserialize"];
                    assert!(!bad.iter().any(|b| a.contains(b)), "{}: {a}", p.display());
                }
                // Slice 15a returns the draft, so the type is `pub` (AC-90's read accessors);
                // it stays unbuildable outside `backtest`: private field, no constructor below.
                assert!(
                    ["pub struct", "pub(super) struct", "struct"]
                        .iter()
                        .any(|s| line.starts_with(s)),
                    "{}: WalkForwardDraft visibility: {line}",
                    p.display()
                );
            }
            if line.starts_with("pub use") || line.starts_with("pub(crate) use") {
                assert!(
                    !line.contains("WalkForwardDraft"),
                    "{}: draft must not be re-exported: {line}",
                    p.display()
                );
            }
        }
        // SEC-370-1: nor can a caller swap the draft inside `WalkForwardAssembled`.
        for decl in ["struct WalkForwardDraft", "struct WalkForwardAssembled"] {
            let Some(i) = text.find(decl) else { continue };
            let body = &text[i..];
            let end = body.find('}').unwrap_or(body.len());
            assert!(
                !body[..end]
                    .lines()
                    .skip(1)
                    .any(|l| l.trim_start().starts_with("pub")),
                "{}: {decl} has a pub or pub(..) field (CR-351-2, RISK-351-2)",
                p.display()
            );
        }
        // RISK-351-2: no method on the draft hands out its input, by type or by value.
        for (i, _) in text.match_indices("impl WalkForwardDraft") {
            let body = &text[i..];
            let body = &body[..body.find("\n}").unwrap_or(body.len())];
            let leaks = body.lines().map(str::trim).find(|l| {
                l.contains("BacktestRunInput")
                    || ["self.input", "self.input.clone()"].contains(l)
                    || l.contains("-> Self")
                    || l.contains("Self {")
            });
            assert!(
                leaks.is_none(),
                "{}: draft method yields its input: {leaks:?}",
                p.display()
            );
        }
    }
    assert_eq!(
        declared, 1,
        "WalkForwardDraft must be declared exactly once"
    );
}

/// RISK-370-1, RISK-370-4: only `Assembly::walk_forward` builds or returns a draft, however a
/// constructor, an alias or a (multi-line) trait impl is spelled.
#[test]
fn walk_forward_draft_built_only_in_walk_forward() {
    let mut literals = Vec::new();
    for (p, text) in &src() {
        for (i, name) in text.match_indices("WalkForwardDraft") {
            let start = text[..i].rfind('\n').map_or(0, |n| n + 1);
            let line = text[start..].lines().next().unwrap_or("").trim();
            assert!(!line.contains("type ") && !line.contains(" as "), "{line}");
            let borrowed = text[..i].ends_with("-> &");
            // 16b2: the one move of the bundle's draft out for the seal (it builds none).
            let moved = line == "pub fn into_draft(self) -> WalkForwardDraft {";
            let braced =
                !borrowed && !moved && text[i + name.len()..].trim_start().starts_with('{');
            if braced && line != "impl WalkForwardDraft {" && !line.contains("struct ") {
                literals.push((p.clone(), i));
            }
        }
        for (i, _) in text.match_indices("fn ") {
            if i > 0 && !text[..i].ends_with(char::is_whitespace) {
                continue;
            }
            let sig = &text[i + 3..];
            let sig = &sig[..sig.find(['{', ';']).unwrap_or(sig.len())];
            let name = sig.split(['(', '<']).next().unwrap_or("").trim();
            // A borrow of the draft (`WalkForwardAssembled::draft`) cannot be sealed or moved.
            let ret = sig.split_once("->").map_or("", |r| r.1);
            let ret = ret.replace("&WalkForwardDraft", "");
            let moves_out = name == "into_draft" && ret.trim() == "WalkForwardDraft";
            assert!(
                name == "walk_forward"
                    || moves_out
                    || !ret.contains("WalkForward") && !ret.contains("Assembled"),
                "{}: fn {name} returns a draft: {ret}",
                p.display()
            );
        }
    }
    assert_eq!(
        literals.len(),
        1,
        "draft built outside walk_forward: {literals:?}"
    );
    let (p, i) = &literals[0];
    let text = fs::read_to_string(p).unwrap();
    let f = text.find("fn walk_forward(").expect("fn walk_forward");
    let end = f + text[f..].find("\n    }\n").expect("end of walk_forward");
    assert!(
        p.ends_with("backtest/record.rs") && (f..end).contains(i),
        "{}",
        p.display()
    );
}

#[test]
fn params_helpers_are_pub_super_only() {
    let files = src();
    let (_, text) = files
        .iter()
        .find(|(p, _)| p.ends_with("backtest/params.rs"))
        .expect("params.rs");
    for name in ["canonical", "canonical_sets"] {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| l.contains(&format!("fn {name}(")))
            .unwrap_or_else(|| panic!("{name} not found"));
        assert!(
            line.starts_with("pub(super) fn") || line.starts_with("fn"),
            "{name} must be pub(super) or private: {line}"
        );
    }
    for (p, t) in &files {
        for l in t
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("pub") && l.contains("use "))
        {
            assert!(
                !l.contains("canonical_sets") && !l.contains("params::canonical"),
                "{}: params helper re-exported: {l}",
                p.display()
            );
        }
    }
}

/// RG-D10: no fn in an impl of `WalkForwardDraft` or `WalkForwardAssembled` takes `&mut self` or
/// `mut self` or returns a `&mut`, so nothing can swap the draft's config, pooled result or
/// stress figure after the walk. Returns the first offending signature.
///
/// Limits (CR-425-2): a text scan, not a parse. The impl body ends at the first `}` in column 0,
/// any `mut ` in a signature counts (a `&mut impl Write` parameter is a false positive), and an
/// impl made by a macro is not seen. Likewise `moved` in the test above matches one exact line.
fn mut_access(text: &str) -> Option<String> {
    for (i, _) in text.match_indices("impl") {
        let line_end = text[i..].find('{').map_or(text.len(), |e| i + e);
        let head = &text[i..line_end];
        if !head.contains("WalkForwardDraft") && !head.contains("WalkForwardAssembled") {
            continue;
        }
        let body = &text[line_end..];
        let body = &body[..body.find("\n}").unwrap_or(body.len())];
        for (j, _) in body.match_indices("fn ") {
            let sig = &body[j..];
            let sig = &sig[..sig.find(['{', ';']).unwrap_or(sig.len())];
            if sig.contains("mut ") {
                return Some(sig.split_whitespace().collect::<Vec<_>>().join(" "));
            }
        }
    }
    None
}

#[test]
fn walk_forward_draft_has_no_mut_access() {
    // Planted forms, each refused.
    for planted in [
        "impl WalkForwardDraft {\n    pub fn config_mut(&mut self) -> &mut BacktestConfig {\n        &mut self.config\n    }\n}\n",
        "impl WalkForwardDraft {\n    pub fn set_stress(&mut self, s: Option<Decimal>) {\n        self.stress = s;\n    }\n}\n",
        "impl WalkForwardAssembled {\n    pub fn draft_mut(&mut self) -> &mut WalkForwardDraft {\n        &mut self.draft\n    }\n}\n",
        "impl WalkForwardDraft {\n    pub fn take(mut self) -> Self {\n        self\n    }\n}\n",
        "impl WalkForwardDraft {\n    pub fn pooled_result(\n        &mut self,\n    ) -> &PooledWalkForwardResult {\n        &self.pooled\n    }\n}\n",
    ] {
        assert!(mut_access(planted).is_some(), "not refused: {planted}");
    }
    // Controls: shared-reference and copy accessors pass.
    let ok = "impl WalkForwardDraft {\n    pub const fn config(&self) -> &BacktestConfig {\n        &self.config\n    }\n    pub fn stress_expectancy_r(&self) -> Option<Decimal> {\n        self.stress\n    }\n}\n";
    assert_eq!(mut_access(ok), None);

    // The real sources.
    for (p, text) in &src() {
        assert_eq!(
            mut_access(text),
            None,
            "{}: mutable access to the draft (RG-D10)",
            p.display()
        );
    }
}

/// SEC-425-1: `BacktestRunRecord::new_walk_forward` is `pub`, so the one guard against a
/// hand-picked Pass skipping `seal` is that nothing else names it: across every crate's `src`
/// (files under a `tests` dir or named `tests.rs` excluded), the path to it appears once outside
/// comments, in the cli seal. A text scan: a call made inside a macro or an inline
/// `#[cfg(test)]` module still counts, so it errs towards failing.
#[test]
fn new_walk_forward_has_one_non_test_caller() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for e in fs::read_dir(&crates).unwrap() {
        let src = e.unwrap().path().join("src");
        if src.is_dir() {
            sources(&src, &mut files);
        }
    }
    let mut callers = Vec::new();
    for p in files {
        if p.ends_with("tests.rs") || p.components().any(|c| c.as_os_str() == "tests") {
            continue;
        }
        let text = fs::read_to_string(&p).unwrap();
        for line in text.lines().map(str::trim) {
            let code = line.split("//").next().unwrap_or("");
            // An associated fn is named by path only (`X::new_walk_forward`, called or as a
            // fn pointer); a string literal that mentions it has no `::`.
            let n = code.matches("::new_walk_forward").count();
            callers.extend(std::iter::repeat_n(p.clone(), n));
        }
    }
    assert_eq!(callers.len(), 1, "new_walk_forward callers: {callers:?}");
    assert!(
        callers[0].ends_with("cli/src/backtest/record.rs"),
        "{:?}",
        callers[0]
    );
}
