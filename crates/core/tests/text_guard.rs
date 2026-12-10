//! AC-95 (SEC-310-1, SEC-310-3): hidden, reordering and control characters are refused, so a name
//! can't look like another or look blank, while ordinary Unicode is kept.

use bazaar_core::text_guard::{MAX_NAME_LEN, is_hidden, name_ok, text_ok};

/// First and last code point of every refused range (a single character is its own range).
const RANGES: [(char, char); 16] = [
    ('\u{061C}', '\u{061C}'),
    ('\u{200B}', '\u{200F}'),
    ('\u{2028}', '\u{202E}'),
    ('\u{2060}', '\u{206F}'),
    ('\u{FEFF}', '\u{FEFF}'),
    ('\u{00AD}', '\u{00AD}'),
    ('\u{180E}', '\u{180E}'),
    ('\u{034F}', '\u{034F}'),
    ('\u{115F}', '\u{115F}'),
    ('\u{1160}', '\u{1160}'),
    ('\u{3164}', '\u{3164}'),
    ('\u{FFA0}', '\u{FFA0}'),
    ('\u{FFF9}', '\u{FFFB}'),
    ('\u{FE00}', '\u{FE0F}'),
    ('\u{E0000}', '\u{E007F}'),
    ('\u{E0100}', '\u{E01EF}'),
];

/// The characters PR 310's vectors named that are not a range end above (SEC-310-1, SEC-310-3).
const NAMED: [char; 9] = [
    '\u{202A}',
    '\u{2066}',
    '\u{2069}',
    '\u{200E}',
    '\u{200C}',
    '\u{200D}',
    '\u{2029}',
    '\u{E0001}',
    '\u{206A}',
];

fn hidden() -> impl Iterator<Item = char> {
    RANGES
        .into_iter()
        .flat_map(|(first, last)| [first, last])
        .chain(NAMED)
}

#[test]
fn text_guard_is_hidden_range_edges() {
    for c in hidden() {
        assert!(is_hidden(c), "U+{:04X}", u32::from(c));
    }
}

#[test]
fn text_guard_is_hidden_false_next_to_ranges() {
    for c in [
        '\u{061B}',
        '\u{061D}',
        '\u{200A}',
        '\u{2010}',
        '\u{2027}',
        '\u{202F}',
        '\u{205F}',
        '\u{2070}',
        '\u{FDFF}',
        '\u{FE10}',
        '\u{FFF8}',
        '\u{FFFC}',
        '\u{E0080}',
        '\u{E00FF}',
        '\u{E01F0}',
        'A',
        ' ',
        '\u{20B9}',
        '\u{2014}',
    ] {
        assert!(!is_hidden(c), "U+{:04X}", u32::from(c));
    }
}

#[test]
fn text_guard_text_ok_limits() {
    assert!(text_ok("Breakout", 500), "the base text is valid");
    for blank in ["", "   "] {
        assert!(!text_ok(blank, 500), "{blank:?}");
    }
    let controls = ['\n', '\r', '\t', '\0', '\u{7F}', '\u{85}'];
    for c in controls.into_iter().chain(hidden()) {
        for text in [format!("Break{c}out"), c.to_string()] {
            assert!(!text_ok(&text, 500), "{text:?}");
        }
    }
    assert!(text_ok("abcd", 4));
    assert!(!text_ok("abcde", 4));
    // The rupee sign is 3 bytes: the cap counts bytes, not characters.
    assert!(text_ok("\u{20B9}1", 4));
    assert!(!text_ok("\u{20B9}12", 4));
    let why = "Max loss \u{20B9}451.35 incl. charges \u{2014} 2.1R target.";
    assert!(text_ok(why, 500));
}

#[test]
fn text_guard_name_ok_printable_ascii() {
    assert_eq!(MAX_NAME_LEN, 64);
    for name in ["RELIANCE", "M&M", "NIFTY 50", "~"] {
        assert!(name_ok(name), "{name:?}");
    }
    assert!(name_ok(&"A".repeat(64)));
    assert!(!name_ok(&"A".repeat(65)));
    for name in [
        "",
        "   ",
        "REL\tIANCE",
        "REL\nIANCE",
        "REL\u{7F}IANCE",
        "RELIANC\u{C9}",
        "\u{3164}",
        "REL\u{3164}IANCE",
    ] {
        assert!(!name_ok(name), "{name:?}");
    }
    for c in hidden() {
        for name in [format!("RELI{c}ANCE"), c.to_string()] {
            assert!(!name_ok(&name), "{name:?}");
        }
    }
}
