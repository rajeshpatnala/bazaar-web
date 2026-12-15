//! F9E-evidence 15a (AC-96, replacing the 15a5 scan of AC-92): the record module's walk-forward
//! helpers stay private now that the walk-forward calls them, so nothing outside the module can
//! reach them. Any definition line starting `pub` or `pub(` (any form) fails.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;

fn record_source() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/backtest/record.rs");
    std::fs::read_to_string(path).unwrap()
}

/// `line` without any leading visibility (`pub`, `pub(crate)`, `pub(super)`, `pub(in ..)`).
fn without_visibility(line: &str) -> &str {
    let t = line.trim_start();
    let Some(rest) = t.strip_prefix("pub") else {
        return t;
    };
    match rest.strip_prefix('(') {
        Some(r) => r.split_once(')').map_or(r, |(_, after)| after).trim_start(),
        None => rest.trim_start(),
    }
}

/// The definition line of `keyword name` (whatever its visibility).
fn definition<'a>(code: &'a str, keyword: &str, name: &str) -> &'a str {
    let needle = format!("{keyword} {name}");
    code.lines()
        .find(|l| {
            let t = without_visibility(l);
            t.starts_with(&needle)
                && !t[needle.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
        })
        .unwrap_or_else(|| panic!("`{needle}` is not defined in backtest/record.rs"))
}

/// Every `fn` line inside `impl Walked { .. }` blocks.
fn walked_methods(code: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (i, _) in code.match_indices("impl Walked {") {
        let body = &code[i..];
        let body = &body[..body.find("\n}").unwrap_or(body.len())];
        out.extend(
            body.lines()
                .filter(|l| without_visibility(l).starts_with("fn ")),
        );
    }
    out
}

#[test]
fn record_helpers_are_private() {
    let code = record_source();
    let mut lines = vec![
        definition(&code, "struct", "Walked"),
        definition(&code, "fn", "fold_row"),
        definition(&code, "fn", "table_set"),
    ];
    let methods = walked_methods(&code);
    assert!(
        methods.iter().any(|l| l.contains("fn note_legs")),
        "Walked::note_legs not found: {methods:?}"
    );
    lines.extend(methods);
    for line in lines {
        let t = line.trim_start();
        assert!(
            !t.starts_with("pub ") && !t.starts_with("pub("),
            "walk-forward helper must be private: {line}"
        );
    }
}

#[test]
fn visibility_finder_sees_every_pub_form() {
    for form in [
        "pub ",
        "pub(crate) ",
        "pub(super) ",
        "pub(in crate::backtest) ",
    ] {
        let code = format!("{form}fn fold_row() {{}}\n");
        assert!(
            definition(&code, "fn", "fold_row")
                .trim_start()
                .starts_with("pub")
        );
    }
}
