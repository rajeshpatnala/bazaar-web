//! F9E-evidence 15a (AC-96, was 15a5's AC-92 scan): the walk-forward helpers stay private now
//! that 15a calls them: a definition line starting `pub` or `pub(` (any form) fails.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;

fn record_source() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/backtest/record.rs");
    std::fs::read_to_string(path).unwrap()
}

/// The definition line of `name` and the attribute lines directly above it.
fn definition(code: &str, keyword: &str, name: &str) -> (String, Vec<String>) {
    let lines: Vec<&str> = code.lines().collect();
    let needle = format!("{keyword} {name}");
    let at = lines
        .iter()
        .position(|l| {
            let t = l.trim_start();
            // Any visibility, so a `pub(super)` or `pub(in ..)` definition is still found.
            let t = t.strip_prefix("pub").map_or(t, |r| {
                r.strip_prefix('(')
                    .map_or(r, |r| r.split_once(')').map_or(r, |p| p.1))
                    .trim_start()
            });
            t.starts_with(&needle)
                && !t[needle.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
        })
        .unwrap_or_else(|| panic!("`{needle}` is not defined in backtest/record.rs"));
    let mut attrs = Vec::new();
    let mut i = at;
    while i > 0 {
        let prev = lines[i - 1].trim();
        if prev.starts_with("#[") || prev.starts_with("///") {
            attrs.push(prev.to_string());
            i -= 1;
        } else {
            break;
        }
    }
    (lines[at].to_string(), attrs)
}

#[test]
fn record_helpers_are_private() {
    let code = record_source();
    for (keyword, name) in [
        ("struct", "Walked"),
        ("fn", "note_legs"),
        ("fn", "fold_row"),
        ("fn", "table_set"),
    ] {
        let (line, _) = definition(&code, keyword, name);
        assert!(
            !line.trim_start().starts_with("pub"),
            "{name} must be private (no pub), found: {line}"
        );
    }
    // Every `Walked` method in every impl block, not only the ones named above (RISK-370-5).
    let blocks: Vec<usize> = code.match_indices("impl Walked").map(|m| m.0).collect();
    assert!(!blocks.is_empty(), "no `impl Walked` block");
    for i in blocks {
        let body = &code[i..i + code[i..].find("\n}").unwrap()];
        for l in body.lines().map(str::trim_start) {
            assert!(!l.starts_with("pub ") && !l.starts_with("pub("), "{l}");
        }
    }
}
