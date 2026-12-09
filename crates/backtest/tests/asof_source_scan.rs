//! F9E slice 13b, AC-39: no run-wide lot or tick read in the engine or the gate adapter.
//! The behaviour tests in `asof_lot_tick.rs` are the main proof; this scan catches the old
//! shapes coming back. Assumed name: `RunSpec` holds `&InstrumentHistory`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

/// Production text without comments, test modules or whitespace (so a line break hides nothing).
fn squash(source: &str) -> String {
    let production = source
        .rfind("#[cfg(test)]\nmod tests")
        .map_or(source, |i| &source[..i]);
    production
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .flat_map(str::chars)
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// The text between the brackets opened by the first `open` at or after the start of `s`.
fn inside(s: &str, open: char, close: char) -> &str {
    let Some(start) = s.find(open) else { return "" };
    let mut depth = 0usize;
    for (i, c) in s[start..].char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return &s[start + 1..start + i];
            }
        }
    }
    ""
}

fn struct_body<'a>(code: &'a str, name: &str) -> Option<&'a str> {
    let at = [format!("struct{name}<"), format!("struct{name}{{")]
        .iter()
        .find_map(|p| code.find(p.as_str()))?;
    Some(inside(&code[at..], '{', '}'))
}

fn violations(source: &str) -> Vec<String> {
    let code = squash(source);
    let mut out = Vec::new();
    // `spec.instrument` also catches `let inst = spec.instrument;` aliases.
    for banned in [
        "spec.instrument",
        "self.tick()",
        "fill_params(spec)",
        "fill_params(self.spec)",
    ] {
        if code.contains(banned) {
            out.push(format!("run-wide read: {banned}"));
        }
    }
    // A lookup pinned to one run-level date is a run-wide read too.
    for (i, _) in code.match_indices("as_of(") {
        let arg = inside(&code[i..], '(', ')');
        for pinned in [
            "bars.first()",
            "bars[0]",
            "bars.last()",
            "warmup",
            "fetched_on",
        ] {
            if arg.contains(pinned) {
                out.push(format!("as_of pinned to a run-level date: {arg}"));
            }
        }
    }
    // State that lives for the whole run holds no row, tick, lot or tick-carrying fill params.
    for name in ["Engine", "GatePolicy"] {
        let Some(body) = struct_body(&code, name) else {
            continue;
        };
        for field in [
            "FillParams",
            "tick:",
            "lot:",
            "lot_size:",
            "tick_size:",
            "Instrument,",
        ] {
            if body.contains(field) {
                out.push(format!("{name} keeps {field} for the whole run"));
            }
        }
    }
    out
}

#[test]
fn engine_reads_lot_tick_only_via_as_of() {
    // The scan itself bites.
    for bad in [
        "fn f(spec: &S) { let t = spec\n    .instrument\n    .tick_size; }",
        "fn f(spec: &S) { let inst = spec.instrument; inst.lot_size; }",
        "pub(super) struct Engine<'a> { pub(super) fp: FillParams<'a>, }",
        "fn f() { let i = spec.history.as_of(trade_date(spec.bars[0].close_time()))?; }",
        "fn f() { fill_params(spec); }",
    ] {
        assert!(!violations(bad).is_empty(), "not caught: {bad}");
    }
    let good = "// spec.instrument\nfn f() { let i = spec.history.as_of(day)?; i.tick_size; }";
    assert_eq!(violations(good), Vec::<String>::new());

    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut all = String::new();
    for (file, marker) in [
        ("engine.rs", "pub fn run("),
        ("engine/state.rs", "struct Engine"),
        ("engine/sizing.rs", "fn size_entry"),
        ("engine/stress.rs", "fn run_with_stress"),
        ("gate_policy.rs", "struct GatePolicy"),
        ("walkforward.rs", "pub fn walk_forward_gated"),
    ] {
        let text = std::fs::read_to_string(src.join(file)).expect(file);
        assert!(
            text.contains(marker),
            "{file}: `{marker}` moved; update the scan"
        );
        assert_eq!(violations(&text), Vec::<String>::new(), "{file}");
        all.push_str(&squash(&text));
    }
    let spec = struct_body(&all, "RunSpec").expect("RunSpec");
    assert!(spec.contains("InstrumentHistory"), "{spec}");
    assert!(!spec.contains("Instrument,"), "{spec}");
    assert!(
        all.contains("as_of("),
        "the engine never looks a row up by date"
    );
}
