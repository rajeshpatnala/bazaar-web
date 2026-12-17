//! LIVE slice 0, AC-08: an idea id read from text. Moved out of slice 0b's
//! `recommendation_snapshot.rs` on 2026-12-10; slice 0 adds `IdeaId::parse`, `IdeaIdError`,
//! `IDEA_ID_LEN` and `TryFrom<String>` / `Deserialize` for `IdeaId`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use bazaar_core::recommendation::{
    Field, IDEA_ID_LEN, IdeaId, IdeaIdError, RecommendationSnapshot, Regime, Side, SnapshotInput,
    UnknownReason,
};
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;

/// The id of the idea `derived_id` builds (same literal vector as slice 0b).
const BASE_ID: &str = "b684c4c9aeef034dace09c4c1863e5e5957c50baeb78659d4c7479ecf328877b";

/// An id as the code derives it, to show `parse` and `new` agree.
fn derived_id() -> IdeaId {
    let d = |s: &str| Field::Known(s.parse::<Decimal>().unwrap());
    RecommendationSnapshot::new(SnapshotInput {
        strategy_id: "orb".into(),
        instrument_token: 738_561,
        symbol: "RELIANCE".into(),
        side: Side::Buy,
        entry: d("2500.50"),
        zone: Field::Unknown(UnknownReason::NoEntryZone),
        stop: d("2450.00"),
        target: d("2600.00"),
        qty: Field::Known(8),
        charges: d("47.35"),
        risk_inr: d("451.35"),
        regime: Field::Known(Regime::Up),
        why: vec!["fine".into()],
        as_of: Kolkata.with_ymd_and_hms(2026, 12, 10, 15, 30, 0).unwrap(),
        evidence: Field::Unknown(UnknownReason::NoEvidence),
        min_trades_evidence: 30,
    })
    .unwrap()
    .idea_id()
    .clone()
}

#[test]
fn idea_id_parse_refuses_hostile_text_ac8() {
    assert_eq!(IDEA_ID_LEN, 64);
    assert_eq!(IdeaId::parse(BASE_ID).unwrap(), derived_id());

    assert_eq!(IdeaId::parse(""), Err(IdeaIdError::Empty));
    assert_eq!(IdeaId::parse(&BASE_ID[..63]), Err(IdeaIdError::TooShort));
    assert_eq!(
        IdeaId::parse(&format!("{BASE_ID}a")),
        Err(IdeaIdError::TooLong)
    );
    assert_eq!(
        IdeaId::parse(&"a".repeat(100_000)),
        Err(IdeaIdError::TooLong)
    );

    // Right length, one bad part each, so the length rule cannot be what refuses.
    for bad in [" ", "\n", "\t", "\u{0}", "/", "..", "g", "A", "%"] {
        let text = format!("{}{bad}", &BASE_ID[..IDEA_ID_LEN - bad.len()]);
        assert_eq!(text.len(), IDEA_ID_LEN);
        assert_eq!(IdeaId::parse(&text), Err(IdeaIdError::NotHex), "{bad:?}");
    }

    // Non-ASCII text is refused, never a panic: a two-byte character across every position,
    // including the one that straddles byte 64.
    for at in 0..=IDEA_ID_LEN {
        let text = format!("{}\u{e9}{}", "a".repeat(at), "a".repeat(IDEA_ID_LEN - at));
        assert!(IdeaId::parse(&text).is_err(), "at {at}");
    }
    for at in 0..IDEA_ID_LEN - 1 {
        let text = format!(
            "{}\u{e9}{}",
            "a".repeat(at),
            "a".repeat(IDEA_ID_LEN - 2 - at)
        );
        assert_eq!(text.len(), IDEA_ID_LEN);
        assert_eq!(IdeaId::parse(&text), Err(IdeaIdError::NotHex), "at {at}");
    }

    // Every refusal, not only one: the input is never repeated.
    let hostile = [
        "ZZSENTINEL".to_owned(),
        format!("ZZSENTINEL{}", &BASE_ID[10..]),
        format!("ZZSENTINEL{BASE_ID}"),
    ];
    for text in &hostile {
        let err = IdeaId::parse(text).unwrap_err();
        let decoded = serde_json::from_value::<IdeaId>(serde_json::json!(text)).unwrap_err();
        let shown = format!("{err} {err:?} {decoded} {decoded:?}");
        assert!(!shown.contains("ZZSENTINEL"), "error echoed the input");
    }
}

/// Decoding an id (a stored row, later a request body) is not a way around `parse`.
#[test]
fn idea_id_decoding_goes_through_parse_ac8() {
    let decode = |text: &str| serde_json::from_value::<IdeaId>(serde_json::json!(text));
    assert_eq!(decode(BASE_ID).unwrap(), IdeaId::parse(BASE_ID).unwrap());

    let upper = BASE_ID.to_uppercase();
    let long = format!("{BASE_ID}a");
    for bad in ["", &BASE_ID[..63], &upper, &long, "../etc/passwd"] {
        let want = IdeaId::parse(bad).unwrap_err();
        let err = decode(bad).expect_err(bad).to_string();
        assert!(err.contains(&want.to_string()), "{bad:?}: {err}");
        assert_eq!(IdeaId::try_from(bad.to_owned()), Err(want), "{bad:?}");
    }
    assert_eq!(
        IdeaId::try_from(BASE_ID.to_owned()),
        Ok(IdeaId::parse(BASE_ID).unwrap())
    );
}

/// "Exactly 64 lowercase hex and nothing else": a bad character anywhere is refused, and
/// nothing is trimmed off first.
#[test]
fn idea_id_parse_accepts_exactly_64_lowercase_hex_and_nothing_else_ac8() {
    for good in ["0".repeat(64), "f".repeat(64), "0123456789abcdef".repeat(4)] {
        assert_eq!(IdeaId::parse(&good).unwrap().as_str(), good);
    }
    // The bad character first and in the middle, not only last.
    for at in [0, 31] {
        for bad in ["A", "F", "g", " ", "-"] {
            let mut text = BASE_ID.to_owned();
            text.replace_range(at..=at, bad);
            assert_eq!(
                IdeaId::parse(&text),
                Err(IdeaIdError::NotHex),
                "{bad:?} at {at}"
            );
        }
    }
    for padded in [format!("{BASE_ID}\n"), format!(" {BASE_ID}")] {
        assert_eq!(IdeaId::parse(&padded), Err(IdeaIdError::TooLong));
    }
}
