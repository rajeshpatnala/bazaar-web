//! F9E s17a AC-31, AC-54, AC-59: `cost_basis` is written out at every `EvidenceInputs` site, there
//! is no `Default` to fill it from, and no production site hardcodes `Dated`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries {
        let p = e.unwrap().path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// `(path, text without whole-line comments)` of every crate's `src` and `tests`.
fn sources() -> Vec<(String, String)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for c in fs::read_dir(crates).unwrap() {
        let c = c.unwrap().path();
        rs_files(&c.join("src"), &mut files);
        rs_files(&c.join("tests"), &mut files);
    }
    files
        .iter()
        .filter(|p| p.file_name().is_some_and(|n| n != "cost_basis_scan.rs"))
        .map(|p| {
            let text = fs::read_to_string(p).unwrap();
            let code: Vec<&str> = text
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect();
            (p.display().to_string(), code.join("\n"))
        })
        .collect()
}

/// Bodies of `EvidenceInputs { .. }` struct literals (not the definition or a return type).
fn literals(code: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (at, m) in code.match_indices("EvidenceInputs {") {
        let before = code[..at].trim_end();
        if ["struct", "->", "impl", " for"]
            .iter()
            .any(|k| before.ends_with(k))
        {
            continue;
        }
        let body = &code[at + m.len()..];
        let mut depth = 1;
        let end = body.char_indices().find(|(_, c)| {
            depth += match c {
                '{' => 1,
                '}' => -1,
                _ => 0,
            };
            depth == 0
        });
        out.push(&body[..end.map_or(body.len(), |(i, _)| i)]);
    }
    out
}

fn bad_literal(body: &str) -> bool {
    !body.contains("cost_basis") || body.contains("..") || body.contains("efault")
}

/// A `Default` derived on, or implemented for, the type called `ty`.
fn has_default(code: &str, ty: &str) -> bool {
    let flat = code.split_whitespace().collect::<Vec<_>>().join(" ");
    let implemented = ["", "bazaar_risk::rules::inputs::"].iter().any(|path| {
        flat.contains(&format!("Default for {path}{ty} "))
            || flat.contains(&format!("Default for {path}{ty}<"))
    });
    let derived = ["struct", "enum"].iter().any(|kw| {
        [" ", "<"].iter().any(|after| {
            flat.find(&format!("{kw} {ty}{after}")).is_some_and(|at| {
                let head = &flat[..at];
                let start = head.rfind([';', '}', '{']).map_or(0, |p| p + 1);
                head[start..].contains("Default")
            })
        })
    });
    implemented || derived
}

/// The code above the inline test module. Attributes may sit between `cfg(test)` and `mod tests`,
/// and `cfg(test)` may mark a single function, so the cut is at the module line itself.
fn production(code: &str) -> &str {
    code.split("\nmod tests {").next().unwrap_or(code)
}

#[test]
fn evidence_inputs_cost_basis_has_no_default() {
    let all = sources();
    let mut sites = 0;
    let mut hits = Vec::new();
    for (name, code) in &all {
        let mut types = vec!["EvidenceInputs", "CostBasis", "DataInputs"];
        // `Tri<CostBasis>` must not gain a default either.
        if name.contains("crates/risk/") || name.contains("/../risk/") {
            types.push("Tri");
        }
        for ty in types {
            if has_default(code, ty) {
                hits.push(format!("{name}: Default on {ty}"));
            }
        }
        for body in literals(code) {
            sites += 1;
            if bad_literal(body) {
                hits.push(format!("{name}: EvidenceInputs {{{body}}}"));
            }
        }
    }
    assert!(hits.is_empty(), "{hits:#?}");
    assert!(sites >= 16, "the scan found only {sites} sites");
    let defined = all.iter().any(|(_, c)| c.contains("enum CostBasis"));
    assert!(defined, "no CostBasis definition found");
}

#[test]
fn ac59_no_production_site_hardcodes_a_dated_cost_basis() {
    for (name, code) in sources() {
        if !name.contains("/src/") || name.ends_with("tests.rs") {
            continue;
        }
        for body in literals(production(&code)) {
            let value = body.split("cost_basis").nth(1).unwrap_or("");
            let value = value.split(",\n").next().unwrap_or("");
            assert!(
                !value.contains("Known(CostBasis::Dated)")
                    && !value.contains("Known(CostBasis::Approximate)"),
                "{name}: cost_basis{value} must come from the run or the source"
            );
        }
    }
}

/// SEC-T7 / CR6: where no source can vouch for a basis, the site says Unknown. The scanner's
/// arm with no usable figures and the server's empty context cannot be observed from outside.
#[test]
fn scanner_evidence_cost_basis_not_fabricated() {
    let all = sources();
    for (suffix, arm) in [
        ("scanner/src/assemble.rs", "None => EvidenceInputs {"),
        ("server/src/runtime.rs", "EvidenceInputs {"),
    ] {
        let (_, code) = all.iter().find(|(n, _)| n.ends_with(suffix)).unwrap();
        let code = production(code);
        let unknown = literals(&code[code.find(arm).unwrap()..])
            .first()
            .is_some_and(|b| b.contains("cost_basis: Tri::Unknown"));
        assert!(unknown, "{suffix} has no `cost_basis: Tri::Unknown` site");
    }
}

#[test]
fn the_cost_basis_scan_catches_each_way_to_default_it() {
    for code in [
        "let e = EvidenceInputs { oos_trades: a };",
        "EvidenceInputs { cost_basis: b, ..base() }",
        "EvidenceInputs { cost_basis: Default::default() }",
        "EvidenceInputs { cost_basis: x.unwrap_or_default() }",
    ] {
        assert_eq!(literals(code).len(), 1, "{code}");
        assert!(bad_literal(literals(code)[0]), "{code}");
    }
    assert_eq!(literals("pub struct EvidenceInputs { a: u8 }"), [""; 0]);
    assert_eq!(literals("fn f() -> EvidenceInputs { g() }"), [""; 0]);
    let derived = "#[derive(Debug, Default)]\npub enum CostBasis { A }";
    assert!(has_default(derived, "CostBasis"));
    assert!(has_default("impl Default for CostBasis {}", "CostBasis"));
    assert!(!has_default(
        "#[derive(Debug)]\npub enum CostBasis { A }",
        "CostBasis"
    ));
}

// ---- F9E s17a3 AC-83: `instrument_basis` at every site ----------------------------------------

#[test]
fn instrument_basis_set_at_every_site_no_hardcoded_asof() {
    let all = sources();
    let mut hits = Vec::new();
    let mut sites = 0;
    for (name, code) in &all {
        for ty in ["InstrumentBasis", "EvidenceInputs"] {
            if has_default(code, ty) {
                hits.push(format!("{name}: Default on {ty}"));
            }
        }
        for body in literals(code) {
            sites += 1;
            if bad_instrument_literal(body) {
                hits.push(format!("{name}: EvidenceInputs {{{body}}}"));
            }
        }
        if name.contains("/src/") && !name.ends_with("tests.rs") && hardcodes_asof(production(code))
        {
            hits.push(format!("{name}: instrument_basis hardcoded to AsOf"));
        }
    }
    assert!(hits.is_empty(), "{hits:#?}");
    assert!(sites >= 16, "the scan found only {sites} sites");
    assert!(
        all.iter().any(|(_, c)| c.contains("enum InstrumentBasis")),
        "no InstrumentBasis definition found"
    );
    // A site with no basis source says Unknown.
    let flat = |b: &str| b.split_whitespace().collect::<String>();
    let (_, server) = all
        .iter()
        .find(|(n, _)| n.ends_with("server/src/runtime.rs"))
        .unwrap();
    assert!(
        literals(production(server))
            .iter()
            .any(|b| flat(b).contains("instrument_basis:Tri::Unknown")),
        "server/src/runtime.rs has no `instrument_basis: Tri::Unknown` site"
    );
    // The scanner overlay: the no-evidence arm itself says Unknown; the with-evidence arm takes
    // the source's basis (never a constant).
    let (_, scanner) = all
        .iter()
        .find(|(n, _)| n.ends_with("scanner/src/assemble.rs"))
        .unwrap();
    let code = production(scanner);
    let arm = |start: &str| {
        let found = code.find(start);
        assert!(found.is_some(), "no `{start}` arm");
        let at = found.unwrap_or_default();
        flat(literals(&code[at..]).first().unwrap())
    };
    assert!(
        arm("None => EvidenceInputs {").contains("instrument_basis:Tri::Unknown"),
        "the scanner's no-evidence arm must set `instrument_basis: Tri::Unknown`"
    );
    assert!(
        arm("Some(e) => EvidenceInputs {")
            .contains("instrument_basis:data.evidence.instrument_basis"),
        "the scanner's with-evidence arm must take the basis from the source data"
    );
}

/// Drops `//` line comments (docs included) and `/* */` block comments.
fn strip_comments(code: &str) -> String {
    let mut out = String::new();
    let mut rest = code;
    while !rest.is_empty() {
        if rest.starts_with("//") {
            rest = rest.find('\n').map_or("", |i| &rest[i..]);
        } else if rest.starts_with("/*") {
            rest = rest.find("*/").map_or("", |i| &rest[i + 2..]);
            out.push(' ');
        } else {
            let c = rest.chars().next().unwrap_or(' ');
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// Every `use ...;` statement (whitespace removed), wherever the `use` keyword stands.
fn use_statements(code: &str) -> Vec<String> {
    let norm = code.split_whitespace().collect::<Vec<_>>().join(" ");
    let bytes = norm.as_bytes();
    let mut out = Vec::new();
    for (at, _) in norm.match_indices("use") {
        let before_ok =
            at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
        let after_ok = matches!(bytes.get(at + 3), Some(b' ' | b':' | b'{'));
        if before_ok && after_ok {
            let end = norm[at..].find(';').map_or(norm.len(), |i| at + i);
            out.push(norm[at..end].split_whitespace().collect());
        }
    }
    out
}

/// Assignments or literals `instrument_basis: <..AsOf..>` / `instrument_basis = <..AsOf..>` in
/// code, whatever the spacing or path prefix.
fn hardcodes_asof(code: &str) -> bool {
    let code = strip_comments(code);
    let flat: String = code.split_whitespace().collect();
    // Names the variant can be written under: the path, a glob or brace import (bare `AsOf`),
    // and any `InstrumentBasis as <alias>` rename (`<alias>::AsOf`).
    let mut names = vec!["InstrumentBasis::AsOf".to_owned()];
    if flat.contains("InstrumentBasis::*") || flat.contains("InstrumentBasis::{") {
        names.push("AsOf".to_owned());
    }
    // A `use` that names the variant itself (single or nested) makes bare `AsOf` the variant.
    // Any `use` statement counts, wherever it sits: below module docs, `pub`, `pub(crate)`,
    // after an attribute, or inside a function body.
    if use_statements(&code)
        .iter()
        .any(|s| s.contains("InstrumentBasis::AsOf"))
    {
        names.push("AsOf".to_owned());
    }
    // `AsOf as X` renames the variant.
    for (at, m) in flat.match_indices("AsOfas") {
        let alias: String = flat[at + m.len()..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !alias.is_empty() {
            names.push(alias);
        }
    }
    for (at, m) in flat.match_indices("InstrumentBasisas") {
        let alias: String = flat[at + m.len()..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !alias.is_empty() {
            names.push(format!("{alias}::AsOf"));
        }
    }
    flat.match_indices("instrument_basis").any(|(at, m)| {
        let rest = &flat[at + m.len()..];
        let assigned = (rest.starts_with(':') && !rest.starts_with("::"))
            || (rest.starts_with('=') && !rest.starts_with("=="));
        let value = rest.split([',', ';', '}']).next().unwrap_or("");
        assigned && names.iter().any(|n| value.contains(n.as_str()))
    })
}

fn bad_instrument_literal(body: &str) -> bool {
    !body.contains("instrument_basis") || body.contains("..") || body.contains("efault")
}

#[test]
fn the_instrument_basis_scan_catches_each_way_to_default_it() {
    for code in [
        "let e = EvidenceInputs { cost_basis: a };",
        "EvidenceInputs { instrument_basis: b, ..base() }",
        "EvidenceInputs { instrument_basis: Default::default() }",
        "EvidenceInputs { instrument_basis: x.unwrap_or_default() }",
    ] {
        assert_eq!(literals(code).len(), 1, "{code}");
        assert!(bad_instrument_literal(literals(code)[0]), "{code}");
    }
    assert!(!bad_instrument_literal(" instrument_basis: Tri::Unknown, "));
    // A hardcoded AsOf, by literal, by assignment, with extra spaces and with a path prefix.
    for code in [
        "EvidenceInputs { instrument_basis: Tri::Known(InstrumentBasis::AsOf), a }",
        "e.instrument_basis = Tri::Known(InstrumentBasis::AsOf);",
        "e.instrument_basis   =\n  Tri::Known( InstrumentBasis :: AsOf );",
        "instrument_basis: Tri::Known(bazaar_risk::rules::inputs::InstrumentBasis::AsOf),",
        "instrument_basis : Tri::Known(rules::inputs::InstrumentBasis::AsOf)\n}",
    ] {
        assert!(hardcodes_asof(code), "{code}");
    }
    // After a variant import or an alias, the bare or aliased name is flagged too.
    for code in [
        "use bazaar_risk::rules::inputs::InstrumentBasis::*;\nx { instrument_basis: Tri::Known(AsOf), }",
        "use bazaar_risk::rules::inputs::InstrumentBasis::{AsOf, Approximate};\ne.instrument_basis = Tri::Known(AsOf);",
        "use bazaar_risk::rules::inputs::InstrumentBasis as IB;\nx { instrument_basis: Tri::Known(IB::AsOf), }",
        "use rules::inputs::InstrumentBasis  as  Basis;\ne.instrument_basis = Tri::Known(Basis::AsOf);",
    ] {
        assert!(hardcodes_asof(code), "{code}");
    }
    // Single-variant import, nested-brace import, and a rename of the variant.
    for code in [
        "use bazaar_risk::rules::inputs::InstrumentBasis::AsOf;\nx { instrument_basis: Tri::Known(AsOf), }",
        "use bazaar_risk::rules::inputs::{CostBasis, InstrumentBasis::AsOf};\ne.instrument_basis = Tri::Known(AsOf);",
        "use bazaar_risk::rules::inputs::InstrumentBasis::AsOf as Original;\nx { instrument_basis: Tri::Known(Original), }",
        "use r::{a::{InstrumentBasis::AsOf as  Zed}};\ne.instrument_basis = Tri::Known(Zed);",
    ] {
        assert!(hardcodes_asof(code), "{code}");
    }
    // The import hides in other places: below module docs, `pub`, `pub(crate)`, after an
    // attribute, inside a function body. A comment that merely mentions it is not an import.
    for code in [
        "//! module docs\nuse bazaar_risk::rules::inputs::InstrumentBasis::AsOf;\nx { instrument_basis: Tri::Known(AsOf), }",
        "pub use bazaar_risk::rules::inputs::InstrumentBasis::AsOf;\nx { instrument_basis: Tri::Known(AsOf), }",
        "pub(crate) use bazaar_risk::rules::inputs::InstrumentBasis::AsOf;\nx { instrument_basis: Tri::Known(AsOf), }",
        "#[allow(unused_imports)]\nuse bazaar_risk::rules::inputs::InstrumentBasis::AsOf;\nx { instrument_basis: Tri::Known(AsOf), }",
        "fn f() { use bazaar_risk::rules::inputs::InstrumentBasis::AsOf; e.instrument_basis = Tri::Known(AsOf); }",
    ] {
        assert!(hardcodes_asof(code), "{code}");
    }
    assert!(!hardcodes_asof(
        "// use r::InstrumentBasis::AsOf;\nx { instrument_basis: Tri::Known(AsOf), }"
    ));
    // A plain import of the type, or of another variant, is fine.
    for code in [
        "use bazaar_risk::rules::inputs::InstrumentBasis;\nx { instrument_basis: Tri::Known(InstrumentBasis::Approximate), }",
        "use bazaar_risk::rules::inputs::InstrumentBasis::Approximate;\nx { instrument_basis: Tri::Known(Approximate), }",
        "use bazaar_risk::rules::inputs::InstrumentBasis;\nx { instrument_basis: Tri::Unknown, }",
    ] {
        assert!(!hardcodes_asof(code), "{code}");
    }
    // A bare `AsOf` with no import of the variant is some other type's name: not flagged.
    assert!(!hardcodes_asof("x { instrument_basis: Tri::Known(AsOf), }"));
    assert!(!hardcodes_asof(
        "use r::InstrumentBasis as IB;\nx { instrument_basis: Tri::Known(IB::Approximate), }"
    ));
    // Not hardcoded: from a source, Unknown, a comparison, or the other variant.
    for code in [
        "instrument_basis: data.evidence.instrument_basis,",
        "instrument_basis: Tri::Unknown,",
        "if e.instrument_basis == Tri::Known(InstrumentBasis::AsOf) {}",
        "instrument_basis: Tri::Known(InstrumentBasis::Approximate),",
    ] {
        assert!(!hardcodes_asof(code), "{code}");
    }
    assert!(has_default(
        "impl Default for InstrumentBasis {}",
        "InstrumentBasis"
    ));
    assert!(has_default(
        "#[derive(Debug, Default)]\npub enum InstrumentBasis { A }",
        "InstrumentBasis"
    ));
    assert!(!has_default(
        "#[derive(Debug)]\npub enum InstrumentBasis { A }",
        "InstrumentBasis"
    ));
}
