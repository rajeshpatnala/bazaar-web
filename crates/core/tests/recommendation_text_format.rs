//! SEC-310-1: invisible format characters (bidi overrides, zero-width, line separators) are
//! refused in every text field, so a name can't look like another or look blank.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use bazaar_core::recommendation::{
    Field, RecommendationSnapshot, Side, SnapshotError, SnapshotInput, UnknownReason,
};
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;

fn base() -> SnapshotInput {
    SnapshotInput {
        strategy_id: "orb".into(),
        instrument_token: 738_561,
        symbol: "RELIANCE".into(),
        side: Side::Buy,
        entry: Field::Unknown(UnknownReason::NoPrice),
        zone: Field::Unknown(UnknownReason::NoEntryZone),
        stop: Field::Unknown(UnknownReason::NoStop),
        target: Field::Unknown(UnknownReason::NoTarget),
        qty: Field::Unknown(UnknownReason::NotSized),
        charges: Field::Unknown(UnknownReason::ChargesUnavailable),
        risk_inr: Field::Unknown(UnknownReason::RiskUnavailable),
        regime: Field::Unknown(UnknownReason::RegimeUnavailable),
        why: vec!["Opening range break.".into()],
        as_of: Kolkata.with_ymd_and_hms(2026, 12, 10, 15, 30, 0).unwrap(),
        evidence: Field::Unknown(UnknownReason::NoEvidence),
        min_trades_evidence: 30,
    }
}

const HIDDEN: [char; 18] = [
    '\u{202E}',
    '\u{202A}',
    '\u{2066}',
    '\u{2069}',
    '\u{200E}',
    '\u{200F}',
    '\u{061C}',
    '\u{200B}',
    '\u{200C}',
    '\u{200D}',
    '\u{2060}',
    '\u{FEFF}',
    '\u{2028}',
    '\u{2029}',
    '\u{00AD}',
    '\u{180E}',
    '\u{E0001}',
    '\u{E007F}',
];

type SetText = fn(&mut SnapshotInput, String);

#[test]
fn snapshot_refuses_bidi_and_zero_width_text_sec_310_1() {
    assert!(
        RecommendationSnapshot::new(base()).is_ok(),
        "the base input is valid"
    );
    for c in HIDDEN {
        let cases: [(&str, SetText); 3] = [
            ("strategy_id", |i, s| i.strategy_id = s),
            ("symbol", |i, s| i.symbol = s),
            ("why", |i, s| i.why = vec![s]),
        ];
        for (field, set) in cases {
            for text in [format!("RELI{c}ANCE"), c.to_string()] {
                let mut input = base();
                set(&mut input, text);
                assert_eq!(
                    RecommendationSnapshot::new(input),
                    Err(SnapshotError::BadText { field }),
                    "U+{:04X} in {field}",
                    c as u32
                );
            }
        }
    }
}

#[test]
fn snapshot_keeps_ordinary_unicode_in_why_sec_310_1() {
    let mut input = base();
    input.why = vec!["Max loss \u{20B9}451.35 incl. charges \u{2014} 2.1R target.".into()];
    assert!(RecommendationSnapshot::new(input).is_ok());
}

#[test]
fn snapshot_refuses_hangul_filler_names_and_hidden_why_sec_310_3() {
    let cases: [(&str, SetText); 2] = [
        ("strategy_id", |i, s| i.strategy_id = s),
        ("symbol", |i, s| i.symbol = s),
    ];
    for name in ["\u{3164}", "REL\u{3164}IANCE", "RELIANC\u{C9}"] {
        for (field, set) in cases {
            let mut input = base();
            set(&mut input, name.into());
            let got = RecommendationSnapshot::new(input);
            assert_eq!(got, Err(SnapshotError::BadText { field }), "{name:?}");
        }
    }
    let why_hidden = [
        "\u{3164}\u{115F}\u{1160}\u{FFA0}\u{034F}",
        "\u{206A}\u{FFFB}\u{FE0F}\u{E0100}\u{E01EF}",
    ];
    for c in why_hidden.concat().chars() {
        let mut input = base();
        input.why = vec![format!("Break{c}out")];
        let got = RecommendationSnapshot::new(input);
        assert_eq!(got, Err(SnapshotError::BadText { field: "why" }), "{c:?}");
    }
}
