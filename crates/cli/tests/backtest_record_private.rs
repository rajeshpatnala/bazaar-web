//! F9E-evidence 15a5 (AC-92): the record module's helpers stay private and carry the
//! `expect(dead_code)` attribute, so nothing outside the module can reach them.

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
            let t = t.strip_prefix("pub ").unwrap_or(t);
            let t = t.strip_prefix("pub(crate) ").unwrap_or(t);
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
fn record_helpers_are_private_and_expect_dead_code() {
    let code = record_source();
    for (keyword, name) in [
        ("struct", "Walked"),
        ("fn", "fold_row"),
        ("fn", "table_set"),
    ] {
        let (line, attrs) = definition(&code, keyword, name);
        assert!(
            !line.contains("pub"),
            "{name} must be private (no pub), found: {line}"
        );
        assert!(
            // `fold_row` alone has a unit test, so its expectation holds outside test builds only.
            attrs.iter().any(|a| a.starts_with("#[expect(dead_code")
                || (name == "fold_row" && a.starts_with("#[cfg_attr(not(test), expect(dead_code"))),
            "{name} must carry #[expect(dead_code)], attributes found: {attrs:?}"
        );
    }
}
