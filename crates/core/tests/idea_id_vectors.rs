//! LIVE slice 0b, developer edges beyond the agreed list: `SELL` text and `as_of` at +05:30 with
//! sub-seconds kept, pinned by literal vectors made with `printf '<bytes>' | shasum -a 256`
//! (layout in `recommendation_snapshot.rs`), plus the text caps.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use bazaar_core::recommendation::{
    Field, MAX_NAME_LEN, MAX_WHY_LEN, MAX_WHY_LINES, RecommendationSnapshot, Regime, Side,
    SnapshotError, SnapshotInput, UnknownReason,
};
use chrono::{Duration, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::UTC;
use rust_decimal::Decimal;

const BASE_ID: &str = "b684c4c9aeef034dace09c4c1863e5e5957c50baeb78659d4c7479ecf328877b";
/// Base with side `SELL` (4-byte length 4, then `SELL`).
const SELL_ID: &str = "858523df31f17831cb99a9adf069b32721e23bd126c908f1424c9518c5a2c8ee";
/// Base with `as_of` `2026-12-10T15:30:00.250+05:30`.
const MILLIS_ID: &str = "d25aeb6808fb3ec47cd961cfc3ea8369b7d89fed5b18c507b4af0c1aea08d8de";

fn base() -> SnapshotInput {
    let d = |s: &str| Field::Known(s.parse::<Decimal>().unwrap());
    SnapshotInput {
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
    }
}

fn id(change: impl FnOnce(&mut SnapshotInput)) -> Result<String, SnapshotError> {
    let mut i = base();
    change(&mut i);
    RecommendationSnapshot::new(i).map(|s| s.idea_id().as_str().to_owned())
}

#[test]
fn idea_id_writes_sell_and_ist_sub_seconds_ac5() {
    assert_eq!(id(|_| {}).unwrap(), BASE_ID);
    assert_eq!(id(|i| i.side = Side::Sell).unwrap(), SELL_ID);
    let millis = |i: &mut SnapshotInput| i.as_of += Duration::milliseconds(250);
    assert_eq!(id(millis).unwrap(), MILLIS_ID, "sub-seconds are kept");
    // The same instant given in UTC is written at +05:30: same id.
    assert_eq!(
        id(|i| i.as_of = i.as_of.with_timezone(&UTC)).unwrap(),
        BASE_ID
    );
}

#[test]
fn snapshot_text_caps_name_the_field_ac4() {
    let at_cap = "S".repeat(MAX_NAME_LEN);
    assert!(id(|i| i.symbol.clone_from(&at_cap)).is_ok());
    assert!(id(|i| i.strategy_id.clone_from(&at_cap)).is_ok());
    let bad = |field| Err(SnapshotError::BadText { field });
    assert_eq!(id(|i| i.symbol = format!("{at_cap}S")), bad("symbol"));
    assert_eq!(
        id(|i| i.why.clear()),
        bad("why"),
        "an idea always has a why"
    );
    assert!(id(|i| i.why = vec!["w".into(); MAX_WHY_LINES]).is_ok());
    assert_eq!(
        id(|i| i.why = vec!["w".into(); MAX_WHY_LINES + 1]),
        bad("why")
    );

    // A why line has its own cap in bytes, not the shorter name cap.
    assert_eq!(MAX_WHY_LEN, 500);
    let full = "w".repeat(MAX_WHY_LEN);
    let over = "w".repeat(MAX_WHY_LEN + 1);
    // 250 two-byte characters are 500 bytes; one more byte is over, at only 251 characters.
    let full_wide = "\u{e9}".repeat(MAX_WHY_LEN / 2);
    let over_wide = format!("{full_wide}w");
    for line in [&full, &full_wide] {
        assert!(id(|i| i.why = vec![line.clone()]).is_ok());
        assert!(id(|i| i.why = vec!["fine".into(), line.clone()]).is_ok());
    }
    for line in [&over, &over_wide] {
        assert_eq!(id(|i| i.why = vec![line.clone()]), bad("why"), "first");
        assert_eq!(
            id(|i| i.why = vec!["fine".into(), line.clone()]),
            bad("why"),
            "later"
        );
    }
}
