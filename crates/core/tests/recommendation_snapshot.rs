//! LIVE slices 0b and 0, AC-03..AC-07: `RecommendationSnapshot`, the idea id, the proposal
//! contract and the repo port. Written before the code: every name below is assumed (see the
//! shared test list); adjust `base()` / `evidence()` in ONE place if a name moves.
//!
//! Which slice owns which test: AC-03, AC-04 and AC-05 (snapshot, evidence fields, idea id) are
//! slice 0b's. Slice 0 is AC-06 (repo port), AC-07 (proposal contract, `check_key`) and AC-08
//! (`idea_id_parse.rs`); its tests follow the 0b ones below.
//!
//! Idea id formula the vectors below pin (plan AC-05): lowercase hex SHA-256 of the raw tag
//! `bazaar-idea-v1`, then strategy id, instrument token, symbol, side, entry, stop, target, qty,
//! scan `as_of`. `LP(text)` = 4-byte big-endian length + UTF-8. The fields that are always known
//! (strategy id, token, symbol, `BUY`|`SELL`, `as_of` as RFC 3339 `+05:30`) are `LP(text)`. The
//! fields that can be Unknown (entry, stop, target, qty) are one `0x00` byte, or `0x01` +
//! `LP(text)`. Decimals are `normalize()` text (`2500.50` -> `2500.5`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::str::FromStr;
use std::task::{Context, Poll, Waker};

use bazaar_core::backtest_run::{CostBasis, RunId};
use bazaar_core::decision_replay::{KEY_MAX, KEY_MIN, PutOutcome, ReplayError, check_key};
use bazaar_core::evidence::{RunEvidence, RunEvidenceInput, UniverseBasis};
use bazaar_core::ports::RepoError;
use bazaar_core::recommendation::{
    Field, IdeaId, IdempotencyKey, MAX_NAME_LEN, ProposalRequest, RecommendationSnapshot,
    RecommendationSnapshotRepo, Regime, Side, SnapshotError, SnapshotInput, UnknownReason,
};
use bazaar_core::testutil::FakeRecommendationSnapshotRepo;
use chrono::{DateTime, Duration, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use rust_decimal::Decimal;

/// Worked out outside the code under test:
/// ```text
/// python3 -c 'import hashlib,struct
/// L=lambda s: struct.pack(">I",len(s.encode()))+s.encode()
/// O=lambda s: b"\0" if s is None else b"\1"+L(s)
/// f=lambda e,q: hashlib.sha256(b"bazaar-idea-v1"+L("orb")+L("738561")+L("RELIANCE")+L("BUY")
///   +O(e)+O("2450")+O("2600")+O(q)+L("2026-12-10T15:30:00+05:30")).hexdigest()
/// print(f("2500.5","8")); print(f(None,None))'
/// ```
const BASE_ID: &str = "b684c4c9aeef034dace09c4c1863e5e5957c50baeb78659d4c7479ecf328877b";
/// Same, with entry and qty Unknown (the second line of the command above).
const UNSIZED_ID: &str = "f56e1f3fb7df111cd53c0b8981c392c22352684c1de85b32d25695f1de688615";

const MIN_TRADES: u32 = 30;

fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn known(s: &str) -> Field<Decimal> {
    Field::Known(dec(s))
}

fn as_of() -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 12, 10, 15, 30, 0).unwrap()
}

/// A passing pooled run (400 trades, 45 of 50 stocks) with `own` trades on this stock.
fn evidence(own: u32) -> RunEvidence {
    RunEvidence::new(RunEvidenceInput {
        run_id: RunId::from(7),
        pooled_trades: 400,
        pooled_profit_factor: Some(dec("1.45")),
        pooled_expectancy_r: Some(dec("0.21")),
        walk_forward_pass: true,
        cost_basis: CostBasis::Approximate,
        universe_size: 50,
        traded_instruments: 45,
        universe_basis: UniverseBasis::CurrentMembers,
        own_trades: own,
        own_net_after_charges: if own > 0 {
            dec("812.40")
        } else {
            Decimal::ZERO
        },
        own_expectancy_r: (own > 0).then(|| dec("0.12")),
    })
    .unwrap()
}

fn base() -> SnapshotInput {
    SnapshotInput {
        strategy_id: "orb".into(),
        instrument_token: 738_561,
        symbol: "RELIANCE".into(),
        side: Side::Buy,
        entry: known("2500.50"),
        zone: Field::Known((dec("2495.00"), dec("2505.00"))),
        stop: known("2450.00"),
        target: known("2600.00"),
        qty: Field::Known(8),
        charges: known("47.35"),
        risk_inr: known("451.35"),
        regime: Field::Known(Regime::Up),
        why: vec!["Max loss Rs 451.35 including charges.".into()],
        as_of: as_of(),
        evidence: Field::Known(evidence(42)),
        min_trades_evidence: MIN_TRADES,
    }
}

fn snap(input: SnapshotInput) -> RecommendationSnapshot {
    RecommendationSnapshot::new(input).expect("valid snapshot")
}

fn id_of(input: SnapshotInput) -> String {
    snap(input).idea_id().as_str().to_owned()
}

fn with(change: impl FnOnce(&mut SnapshotInput)) -> SnapshotInput {
    let mut i = base();
    change(&mut i);
    i
}

fn run<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

// ---- AC-03 ------------------------------------------------------------------------------

#[test]
fn snapshot_low_evidence_when_own_sample_thin_ac3() {
    // The pooled part passes with 400 trades in every case: only the own sample moves.
    for (own, low) in [
        (0, true),
        (1, true),
        (MIN_TRADES - 1, true),
        (MIN_TRADES, false),
        (MIN_TRADES + 1, false),
    ] {
        let s = snap(with(|i| i.evidence = Field::Known(evidence(own))));
        assert_eq!(s.low_evidence(), low, "own n = {own}");
    }
}

#[test]
fn snapshot_low_evidence_cannot_be_cleared_by_a_zero_threshold_ac3() {
    let s = snap(with(|i| {
        i.evidence = Field::Known(evidence(0));
        i.min_trades_evidence = 0;
    }));
    assert!(s.low_evidence(), "no own trades is always thin");
}

#[test]
fn snapshot_carries_every_evidence_field_ac3() {
    let s = snap(base());
    let Field::Known(e) = s.evidence().clone() else {
        panic!("evidence was given");
    };
    assert_eq!(e.pooled_trades(), 400);
    assert_eq!(e.traded_instruments(), 45);
    assert_eq!(e.universe_size(), 50);
    assert_eq!(e.own_trades(), 42);
    assert_eq!(e.own_expectancy_r(), Some(dec("0.12")));
    assert_eq!(e.universe_basis(), UniverseBasis::CurrentMembers);
    assert_eq!(e.cost_basis(), CostBasis::Approximate);
    assert!(!s.low_evidence());
}

#[test]
fn snapshot_unknown_evidence_is_not_zero_ac3() {
    for min in [0, MIN_TRADES] {
        let s = snap(with(|i| {
            i.evidence = Field::Unknown(UnknownReason::NoEvidence);
            i.min_trades_evidence = min;
        }));
        // Unknown with its reason: there is no N, M, K, n or expectancy to read.
        assert!(
            matches!(
                s.evidence().clone(),
                Field::Unknown(UnknownReason::NoEvidence)
            ),
            "min {min}"
        );
        assert!(s.low_evidence(), "no evidence is low evidence, min {min}");
    }
}

// ---- AC-04 ------------------------------------------------------------------------------

#[test]
fn snapshot_known_fields_read_back_as_decimal_ac4() {
    let s = snap(base());
    assert_eq!(s.strategy_id(), "orb");
    assert_eq!(s.instrument_token(), 738_561);
    assert_eq!(s.symbol(), "RELIANCE");
    assert_eq!(s.side(), Side::Buy);
    assert_eq!(s.entry().clone(), known("2500.50"));
    assert_eq!(
        s.zone().clone(),
        Field::Known((dec("2495.00"), dec("2505.00")))
    );
    assert_eq!(s.stop().clone(), known("2450.00"));
    assert_eq!(s.target().clone(), known("2600.00"));
    assert_eq!(s.qty().clone(), Field::Known(8));
    assert_eq!(s.charges().clone(), known("47.35"));
    assert_eq!(s.risk_inr().clone(), known("451.35"));
    assert_eq!(s.regime().clone(), Field::Known(Regime::Up));
    assert_eq!(s.why().to_vec(), base().why);
    assert_eq!(s.as_of(), as_of());
}

#[test]
fn snapshot_unknown_fields_are_not_zero_ac4() {
    use UnknownReason as R;
    // Each field alone, with its own reason; every other field stays known.
    let s = snap(with(|i| i.entry = Field::Unknown(R::NoPrice)));
    assert_eq!(s.entry().clone(), Field::Unknown(R::NoPrice));
    assert_eq!(s.stop().clone(), known("2450.00"));

    let s = snap(with(|i| i.zone = Field::Unknown(R::NoEntryZone)));
    assert_eq!(s.zone().clone(), Field::Unknown(R::NoEntryZone));
    assert_eq!(s.entry().clone(), known("2500.50"));

    let s = snap(with(|i| i.stop = Field::Unknown(R::NoStop)));
    assert_eq!(s.stop().clone(), Field::Unknown(R::NoStop));
    assert_eq!(s.target().clone(), known("2600.00"));

    let s = snap(with(|i| i.target = Field::Unknown(R::NoTarget)));
    assert_eq!(s.target().clone(), Field::Unknown(R::NoTarget));
    assert_eq!(s.stop().clone(), known("2450.00"));

    let s = snap(with(|i| i.qty = Field::Unknown(R::NotSized)));
    assert_eq!(s.qty().clone(), Field::Unknown(R::NotSized));
    assert_eq!(s.charges().clone(), known("47.35"));

    let s = snap(with(|i| {
        i.charges = Field::Unknown(R::ChargesUnavailable);
    }));
    assert_eq!(s.charges().clone(), Field::Unknown(R::ChargesUnavailable));
    assert_eq!(s.risk_inr().clone(), known("451.35"));

    let s = snap(with(|i| i.risk_inr = Field::Unknown(R::RiskUnavailable)));
    assert_eq!(s.risk_inr().clone(), Field::Unknown(R::RiskUnavailable));
    assert_eq!(s.charges().clone(), known("47.35"));

    let s = snap(with(|i| i.regime = Field::Unknown(R::RegimeUnavailable)));
    assert_eq!(s.regime().clone(), Field::Unknown(R::RegimeUnavailable));
    assert_eq!(s.entry().clone(), known("2500.50"));
}

#[test]
fn snapshot_refuses_unsafe_text_ac4() {
    const SENTINEL: &str = "ZZSENTINEL";
    let long = format!("{SENTINEL}{}", "x".repeat(100_000));
    let bad = [
        String::new(),
        "   ".to_owned(),
        format!("{SENTINEL}\nline"),
        format!("{SENTINEL}\rline"),
        format!("{SENTINEL}\u{0}"),
        format!("{SENTINEL}\u{1b}[31m"),
        long,
    ];
    for text in &bad {
        let cases = [
            ("strategy_id", with(|i| i.strategy_id.clone_from(text))),
            ("symbol", with(|i| i.symbol.clone_from(text))),
            ("why", with(|i| i.why = vec!["fine".into(), text.clone()])),
        ];
        for (field, input) in cases {
            let err = RecommendationSnapshot::new(input).expect_err(field);
            assert_eq!(err, SnapshotError::BadText { field });
            let shown = format!("{err} {err:?}");
            assert!(!shown.contains(SENTINEL), "{field} echoed the value");
        }
    }
}

#[test]
fn snapshot_accepts_real_nse_symbols_ac4() {
    for symbol in ["M&M", "BAJAJ-AUTO", "NIFTY 50"] {
        let s = snap(with(|i| i.symbol = symbol.into()));
        assert_eq!(s.symbol(), symbol);
    }
}

// ---- AC-05 ------------------------------------------------------------------------------

#[test]
fn idea_id_changes_with_price_qty_stop_ac5() {
    assert_eq!(id_of(base()).len(), 64);
    assert_eq!(id_of(base()), BASE_ID, "known input vector");
    assert_eq!(id_of(base()), id_of(base()), "equal inputs, equal id");

    let changed = [
        ("strategy_id", with(|i| i.strategy_id = "orc".into())),
        ("instrument_token", with(|i| i.instrument_token = 408_065)),
        ("symbol", with(|i| i.symbol = "INFY".into())),
        ("side", with(|i| i.side = Side::Sell)),
        ("entry", with(|i| i.entry = known("2500.55"))),
        ("stop", with(|i| i.stop = known("2449.95"))),
        ("target", with(|i| i.target = known("2600.05"))),
        ("qty", with(|i| i.qty = Field::Known(9))),
        ("as_of", with(|i| i.as_of = as_of() + Duration::minutes(1))),
    ];
    let mut seen = vec![BASE_ID.to_owned()];
    for (what, input) in changed {
        let id = id_of(input);
        assert!(!seen.contains(&id), "changing {what} did not give a new id");
        seen.push(id);
    }
}

/// Only the listed fields are in the id: each of these changes alone keeps it.
#[test]
fn idea_id_covers_the_listed_fields_only_ac5() {
    let same = [
        (
            "zone",
            with(|i| i.zone = Field::Known((dec("2490.00"), dec("2510.00")))),
        ),
        ("charges", with(|i| i.charges = known("99.99"))),
        ("risk_inr", with(|i| i.risk_inr = known("999.99"))),
        (
            "regime",
            with(|i| i.regime = Field::Unknown(UnknownReason::RegimeUnavailable)),
        ),
        ("why", with(|i| i.why = vec!["A different story.".into()])),
        ("evidence", with(|i| i.evidence = Field::Known(evidence(3)))),
        ("min_trades_evidence", with(|i| i.min_trades_evidence = 100)),
    ];
    for (what, input) in same {
        assert_eq!(id_of(input), BASE_ID, "{what} must not be part of the id");
    }
}

#[test]
fn idea_id_encoding_ignores_decimal_scale_ac5() {
    let i = with(|i| {
        i.entry = known("2500.5000");
        i.stop = known("2450");
        i.target = known("2600.0");
    });
    assert_eq!(id_of(i), BASE_ID);
}

#[test]
fn idea_id_encoding_keeps_unknown_apart_from_zero_ac5() {
    let unsized_idea = with(|i| {
        i.entry = Field::Unknown(UnknownReason::NoPrice);
        i.qty = Field::Unknown(UnknownReason::NotSized);
    });
    assert_eq!(id_of(unsized_idea), UNSIZED_ID, "known input vector");

    // A refusal of a known zero is also acceptable; sharing the id is not.
    let unknown_qty = id_of(with(|i| {
        i.qty = Field::Unknown(UnknownReason::NotSized);
    }));
    if let Ok(zero) = RecommendationSnapshot::new(with(|i| i.qty = Field::Known(0))) {
        assert_ne!(zero.idea_id().as_str(), unknown_qty);
    }
    let unknown_stop = id_of(with(|i| i.stop = Field::Unknown(UnknownReason::NoStop)));
    if let Ok(zero) = RecommendationSnapshot::new(with(|i| i.stop = known("0"))) {
        assert_ne!(zero.idea_id().as_str(), unknown_stop);
    }
}

#[test]
fn idea_id_encoding_does_not_let_adjacent_fields_collide_ac5() {
    let a = id_of(with(|i| {
        i.strategy_id = "ab".into();
        i.symbol = "C".into();
    }));
    let b = id_of(with(|i| {
        i.strategy_id = "a".into();
        i.symbol = "bC".into();
    }));
    assert_ne!(a, b, "strategy id and symbol ran together");

    let a = id_of(with(|i| {
        i.entry = known("1");
        i.stop = known("23");
    }));
    let b = id_of(with(|i| {
        i.entry = known("12");
        i.stop = known("3");
    }));
    assert_ne!(a, b, "entry and stop ran together");
}

#[test]
fn snapshot_id_is_derived_never_supplied_ac5() {
    let original = snap(base());
    let id: IdeaId = original.idea_id().clone();
    let rebuilt = RecommendationSnapshot::from_stored(&id, base()).expect("matching id");
    assert_eq!(rebuilt, original);

    // A stored row whose price, qty or stop no longer matches its id is refused.
    for input in [
        with(|i| i.entry = known("2600.00")),
        with(|i| i.qty = Field::Known(80)),
        with(|i| i.stop = known("2000.00")),
    ] {
        let err = RecommendationSnapshot::from_stored(&id, input).expect_err("idea_id");
        assert_eq!(err, SnapshotError::IdeaIdMismatch);
        assert!(err.to_string().contains("idea_id"), "{err}");
    }
}

/// Every part of the id is checked on rebuild, not only price, qty and stop.
#[test]
fn snapshot_from_stored_refuses_any_changed_id_part_ac5() {
    let id = snap(base()).idea_id().clone();
    let changed = [
        ("strategy_id", with(|i| i.strategy_id = "orc".into())),
        ("instrument_token", with(|i| i.instrument_token = 408_065)),
        ("symbol", with(|i| i.symbol = "INFY".into())),
        ("side", with(|i| i.side = Side::Sell)),
        ("target", with(|i| i.target = known("2600.05"))),
        ("as_of", with(|i| i.as_of = as_of() + Duration::minutes(1))),
        (
            "stop now unknown",
            with(|i| i.stop = Field::Unknown(UnknownReason::NoStop)),
        ),
    ];
    for (what, input) in changed {
        assert_eq!(
            RecommendationSnapshot::from_stored(&id, input),
            Err(SnapshotError::IdeaIdMismatch),
            "{what}"
        );
    }
}

/// A matching id does not excuse a stored row from the checks `new` makes.
#[test]
fn snapshot_from_stored_runs_the_same_checks_as_new_ac5() {
    let id = snap(base()).idea_id().clone();
    // `why` is not in the id, so only the text rule can refuse this.
    let bad = with(|i| i.why = vec!["fine".into(), "two\nlines".into()]);
    assert_eq!(
        RecommendationSnapshot::from_stored(&id, bad),
        Err(SnapshotError::BadText { field: "why" })
    );
    // Evidence is not in the id either: a thin or missing sample is still flagged.
    for sample in [
        Field::Known(evidence(MIN_TRADES - 1)),
        Field::Unknown(UnknownReason::NoEvidence),
    ] {
        let s = RecommendationSnapshot::from_stored(&id, with(|i| i.evidence = sample))
            .expect("matching id");
        assert!(s.low_evidence());
    }
    // The zero-threshold rule holds on rebuild too: 42 own trades are still thin.
    let s = RecommendationSnapshot::from_stored(&id, with(|i| i.min_trades_evidence = 0))
        .expect("matching id");
    assert!(s.low_evidence(), "threshold 0, own n 42");
}

/// An Unknown part keeps its place in the id: an encoding that skips it would let a stop of
/// 2600 with no target share an id with a target of 2600 and no stop. The reason is not
/// hashed (an Unknown field is the single byte 0x00).
#[test]
fn idea_id_unknown_parts_keep_their_place_ac5() {
    use UnknownReason as R;
    let only_stop = id_of(with(|i| {
        i.stop = known("2600");
        i.target = Field::Unknown(R::NoTarget);
    }));
    let only_target = id_of(with(|i| {
        i.stop = Field::Unknown(R::NoStop);
        i.target = known("2600");
    }));
    assert_ne!(only_stop, only_target);

    let mut seen = vec![BASE_ID.to_owned()];
    for input in [
        with(|i| i.entry = Field::Unknown(R::NoPrice)),
        with(|i| i.stop = Field::Unknown(R::NoStop)),
        with(|i| i.target = Field::Unknown(R::NoTarget)),
        with(|i| i.qty = Field::Unknown(R::NotSized)),
    ] {
        let id = id_of(input);
        assert!(!seen.contains(&id), "two different unknowns share an id");
        seen.push(id);
    }

    assert_eq!(
        id_of(with(|i| i.entry = Field::Unknown(R::NoPrice))),
        id_of(with(|i| i.entry = Field::Unknown(R::NotSized))),
    );
}

// ---- the half-right cases: AC-03 and AC-04 ----------------------------------------------

/// The threshold is the one passed in, not a built-in 30.
#[test]
fn snapshot_low_evidence_follows_the_given_threshold_ac3() {
    for (own, min, low) in [
        (42, 43, true),
        (42, 42, false),
        (42, 100, true),
        (5, 5, false),
        (4, 5, true),
        (42, u32::MAX, true),
    ] {
        let s = snap(with(|i| {
            i.evidence = Field::Known(evidence(own));
            i.min_trades_evidence = min;
        }));
        assert_eq!(s.low_evidence(), low, "own {own}, min {min}");
    }
}

/// Only the own sample decides: a pooled run that FAILED (walk-forward not passed, profit
/// factor below 1) does not set `low_evidence` when own n is at the threshold. The gate blocks
/// on the pooled part.
#[test]
fn snapshot_low_evidence_ignores_a_failed_pooled_run_ac3() {
    let failed = RunEvidence::new(RunEvidenceInput {
        run_id: RunId::from(8),
        pooled_trades: 400,
        pooled_profit_factor: Some(dec("0.80")),
        pooled_expectancy_r: Some(dec("-0.10")),
        walk_forward_pass: false,
        cost_basis: CostBasis::Approximate,
        universe_size: 50,
        traded_instruments: 45,
        universe_basis: UniverseBasis::CurrentMembers,
        own_trades: MIN_TRADES,
        own_net_after_charges: dec("-812.40"),
        own_expectancy_r: Some(dec("-0.12")),
    })
    .unwrap();
    let s = snap(with(|i| i.evidence = Field::Known(failed)));
    assert!(!s.low_evidence());
}

/// A zero threshold is a broken setting (config refuses it): it never marks any sample as
/// enough, not only the empty one.
#[test]
fn snapshot_zero_threshold_never_clears_low_evidence_ac3() {
    for own in [0, 1, 42, 356] {
        let s = snap(with(|i| {
            i.evidence = Field::Known(evidence(own));
            i.min_trades_evidence = 0;
        }));
        assert!(s.low_evidence(), "own {own}");
    }
}

/// The whole evidence value is kept as given, with the other basis values too.
#[test]
fn snapshot_keeps_the_evidence_it_was_given_ac3() {
    let given = RunEvidence::new(RunEvidenceInput {
        run_id: RunId::from(9),
        pooled_trades: 90,
        pooled_profit_factor: Some(dec("0.80")),
        pooled_expectancy_r: Some(dec("-0.10")),
        walk_forward_pass: false,
        cost_basis: CostBasis::Dated,
        universe_size: 20,
        traded_instruments: 11,
        universe_basis: UniverseBasis::PointInTime,
        own_trades: 3,
        own_net_after_charges: dec("-55.05"),
        own_expectancy_r: None,
    })
    .unwrap();
    let s = snap(with(|i| i.evidence = Field::Known(given.clone())));
    assert_eq!(s.evidence().clone(), Field::Known(given));
    assert!(s.low_evidence());
}

/// Nothing is filled in from the other fields when several are unknown together, and the
/// reason read back is the one given, not one picked by field name.
#[test]
fn snapshot_unknown_fields_stay_unknown_together_with_their_own_reason_ac4() {
    use UnknownReason as R;
    let s = snap(with(|i| {
        i.entry = Field::Unknown(R::NoPrice);
        i.zone = Field::Unknown(R::NoPrice);
        i.stop = Field::Unknown(R::NoStop);
        i.target = Field::Unknown(R::NoTarget);
        i.qty = Field::Unknown(R::NoStop);
        i.charges = Field::Unknown(R::NotSized);
        i.risk_inr = Field::Unknown(R::NoStop);
        i.regime = Field::Unknown(R::RegimeUnavailable);
        i.evidence = Field::Unknown(R::NoEvidence);
    }));
    assert_eq!(s.entry().clone(), Field::Unknown(R::NoPrice));
    assert_eq!(s.zone().clone(), Field::Unknown(R::NoPrice));
    assert_eq!(s.stop().clone(), Field::Unknown(R::NoStop));
    assert_eq!(s.target().clone(), Field::Unknown(R::NoTarget));
    assert_eq!(s.qty().clone(), Field::Unknown(R::NoStop));
    assert_eq!(s.charges().clone(), Field::Unknown(R::NotSized));
    assert_eq!(s.risk_inr().clone(), Field::Unknown(R::NoStop));
    assert_eq!(s.regime().clone(), Field::Unknown(R::RegimeUnavailable));
    assert!(s.low_evidence());
}

/// EVERY why line is checked, wherever it sits.
#[test]
fn snapshot_refuses_a_bad_why_line_in_any_position_ac4() {
    for bad in ["", "two\nlines"] {
        for at in 0..3 {
            let mut why = vec!["one".to_owned(), "two".to_owned(), "three".to_owned()];
            bad.clone_into(&mut why[at]);
            assert_eq!(
                RecommendationSnapshot::new(with(|i| i.why = why)),
                Err(SnapshotError::BadText { field: "why" }),
                "{bad:?} at {at}"
            );
        }
    }
}

/// All control characters, not only newline and not only ASCII ones; a leading or trailing
/// one is refused, not trimmed away.
#[test]
fn snapshot_refuses_every_kind_of_control_character_ac4() {
    for bad in [
        "RELIANCE\n",
        "\nRELIANCE",
        "RELIANCE\t",
        "REL\tIANCE",
        "REL\u{7f}IANCE",
        "REL\u{85}IANCE",
        "REL\u{9b}IANCE",
    ] {
        for (field, input) in [
            ("strategy_id", with(|i| i.strategy_id = bad.into())),
            ("symbol", with(|i| i.symbol = bad.into())),
            ("why", with(|i| i.why = vec![bad.into()])),
        ] {
            assert_eq!(
                RecommendationSnapshot::new(input),
                Err(SnapshotError::BadText { field }),
                "{field} {bad:?}"
            );
        }
    }
}

/// RISK-310-3: `new` refuses a name that only looks right (hidden character, bidi mark,
/// non-ASCII letter) and a hidden character in a why line.
#[test]
fn snapshot_refuses_lookalike_names_and_hidden_text_ac4() {
    for bad in ["YESBANK\u{200B}", "YESBANK\u{200F}", "RELIANC\u{C9}"] {
        for (field, input) in [
            ("strategy_id", with(|i| i.strategy_id = bad.into())),
            ("symbol", with(|i| i.symbol = bad.into())),
        ] {
            assert_eq!(
                RecommendationSnapshot::new(input),
                Err(SnapshotError::BadText { field }),
                "{field} {bad:?}"
            );
        }
    }
    for bad in ["Break\u{200B}out", "Breakout\u{200F}"] {
        assert_eq!(
            RecommendationSnapshot::new(with(|i| i.why = vec!["fine".into(), bad.into()])),
            Err(SnapshotError::BadText { field: "why" }),
            "{bad:?}"
        );
    }
}

/// The name cap holds for the strategy id as well as the symbol, at one over.
#[test]
fn snapshot_strategy_id_over_the_name_cap_is_refused_ac4() {
    let over = "S".repeat(MAX_NAME_LEN + 1);
    assert_eq!(
        RecommendationSnapshot::new(with(|i| i.strategy_id = over)),
        Err(SnapshotError::BadText {
            field: "strategy_id"
        })
    );
}

/// "Never zero" for a known value too: a known risk of 0 would show a max loss of Rs 0.00.
/// `risk_inr`, zone and charges are not in the id, so `from_stored` has to check them itself.
#[test]
fn snapshot_refuses_zero_or_negative_known_money_ac4() {
    let id = snap(base()).idea_id().clone();
    let mut cases: Vec<(&'static str, String, SnapshotInput)> = Vec::new();
    for bad in ["0", "0.00", "-0.01", "-451.35"] {
        cases.push(("entry", bad.into(), with(|i| i.entry = known(bad))));
        cases.push(("stop", bad.into(), with(|i| i.stop = known(bad))));
        cases.push(("target", bad.into(), with(|i| i.target = known(bad))));
        cases.push(("risk_inr", bad.into(), with(|i| i.risk_inr = known(bad))));
    }
    cases.push(("qty", "0".into(), with(|i| i.qty = Field::Known(0))));
    for bad in ["-0.01", "-47.35"] {
        cases.push(("charges", bad.into(), with(|i| i.charges = known(bad))));
    }
    for (low, high) in [
        ("0", "2505"),
        ("-0.05", "2505"),
        ("2495", "0"),
        ("2495", "-0.05"),
        ("0", "0"),
        ("-10", "-5"),
        ("2505", "2495"),
        ("2505.05", "2505.00"),
    ] {
        let zone = Field::Known((dec(low), dec(high)));
        cases.push(("zone", format!("{low}..{high}"), with(|i| i.zone = zone)));
    }

    for (field, what, input) in cases {
        let want = Err(SnapshotError::NonPositive { field });
        assert_eq!(
            RecommendationSnapshot::new(input.clone()),
            want,
            "new: {field} {what}"
        );
        assert_eq!(
            RecommendationSnapshot::from_stored(&id, input),
            want,
            "from_stored: {field} {what}"
        );
        let shown = SnapshotError::NonPositive { field }.to_string();
        assert!(shown.contains(field), "{shown} does not name {field}");
    }
}

/// The edges of the same rule that are real values: one paisa of risk, one share, no charges,
/// and a zone of a single price.
#[test]
fn snapshot_accepts_the_smallest_known_money_ac4() {
    let s = snap(with(|i| i.risk_inr = known("0.01")));
    assert_eq!(s.risk_inr().clone(), known("0.01"));
    let s = snap(with(|i| i.qty = Field::Known(1)));
    assert_eq!(s.qty().clone(), Field::Known(1));
    let s = snap(with(|i| i.charges = known("0")));
    assert_eq!(s.charges().clone(), known("0"));
    let one_price = Field::Known((dec("2500.50"), dec("2500.50")));
    let s = snap(with(|i| i.zone = one_price.clone()));
    assert_eq!(s.zone().clone(), one_price);
}

// ---- AC-05: no way around the constructors ----------------------------------------------

/// Compile-time: `f` is ambiguous, so this file stops compiling, if the snapshot or the id
/// gains `Default`, or the snapshot gains `Deserialize`, derived or written by hand.
#[test]
fn snapshot_has_no_default_and_no_decoding_ac5() {
    trait NoDefault<A> {
        fn f() {}
    }
    impl<T> NoDefault<()> for T {}
    impl<T: Default> NoDefault<u8> for T {}

    trait NoDecode<A> {
        fn f() {}
    }
    impl<T> NoDecode<()> for T {}
    impl<T: serde::de::DeserializeOwned> NoDecode<u8> for T {}

    <RecommendationSnapshot as NoDefault<_>>::f();
    <IdeaId as NoDefault<_>>::f();
    <RecommendationSnapshot as NoDecode<_>>::f();
}

/// The snapshot is built through its constructors only: nothing decodes or defaults it, no
/// field is open to a caller, and the module reads no clock and uses no float.
#[test]
fn snapshot_and_proposal_cannot_be_built_around_their_checks_ac5() {
    let prod = include_str!("../src/recommendation.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    let code: String = prod
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(code.contains("pub struct RecommendationSnapshot"));
    for bad in [
        "impl Default for",
        "Default,",
        "Default)",
        "DefaultHasher",
        "f64",
        "f32",
        "SystemTime",
        "Instant",
        "::now(",
        ".now()",
        "&mut self",
        // The id is reached only through `new` / `from_stored`, which check the text first.
        "pub fn idea_id_of",
        "pub(crate) fn idea_id_of",
    ] {
        assert!(!code.contains(bad), "production code mentions {bad}");
    }
    // No pub field on the snapshot or the id: from the name to the end of the item.
    for name in ["pub struct RecommendationSnapshot", "pub struct IdeaId"] {
        // The space or bracket after the name keeps `IdeaIdError` out.
        let at = [" ", "(", ";"]
            .iter()
            .filter_map(|next| code.find(&format!("{name}{next}")))
            .min()
            .expect(name);
        let rest = &code[at + name.len()..];
        let semi = rest.find(';');
        let end = match rest.find('{') {
            Some(open) if semi.is_none_or(|s| open < s) => rest.find("\n}"),
            _ => semi,
        };
        let body = &rest[..end.expect("item ends")];
        assert!(
            !body.contains("pub ") && !body.contains("pub("),
            "{name} has a pub field: {body}"
        );
    }
}

// ---- slice 0: AC-07 proposal contract, AC-06 repo port -----------------------------------

#[test]
fn proposal_carries_no_client_price_or_qty_ac7() {
    let p = ProposalRequest {
        idea_id: IdeaId::parse(BASE_ID).unwrap(),
        idempotency_key: IdempotencyKey::parse("key-0001").unwrap(),
    };
    // No `..`: adding a price, qty, stop or any other field stops this compiling.
    let ProposalRequest {
        idea_id,
        idempotency_key,
    } = p;
    assert_eq!(idea_id.as_str(), BASE_ID);
    assert_eq!(idempotency_key.as_str(), "key-0001");
}

fn body(idea_id: &str, key: &str) -> serde_json::Value {
    serde_json::json!({ "idea_id": idea_id, "idempotency_key": key })
}

fn decode(v: serde_json::Value) -> Result<ProposalRequest, serde_json::Error> {
    serde_json::from_value(v)
}

#[test]
fn proposal_refuses_client_price_or_qty_ac7() {
    let ok = decode(body(BASE_ID, "key-0001")).expect("the two fields alone are accepted");
    assert_eq!(ok.idea_id.as_str(), BASE_ID);
    assert_eq!(ok.idempotency_key.as_str(), "key-0001");

    // One extra field at a time on an otherwise valid body.
    for extra in [
        "price", "entry", "qty", "quantity", "stop", "target", "side", "symbol",
    ] {
        let mut v = body(BASE_ID, "key-0001");
        v[extra] = serde_json::json!("1");
        let err = decode(v).expect_err(extra).to_string();
        assert!(err.contains("unknown field"), "{extra}: {err}");
        assert!(err.contains(extra), "{extra}: {err}");
    }
}

/// Decoding goes through the same parsers: it is not a way around them.
#[test]
fn proposal_decoding_validates_the_id_and_key_ac7() {
    let upper = BASE_ID.to_uppercase();
    for bad in ["", &BASE_ID[..63], upper.as_str(), "../etc/passwd"] {
        let want = IdeaId::parse(bad).unwrap_err().to_string();
        let err = decode(body(bad, "key-0001")).expect_err(bad).to_string();
        assert!(err.contains(&want), "idea_id {bad:?}: {err}");
    }
    let long = "k".repeat(KEY_MAX + 1);
    for bad in ["", "short", "key 0001", "key-0001\n", long.as_str()] {
        let want = ReplayError::InvalidKey.to_string();
        let err = decode(body(BASE_ID, bad)).expect_err(bad).to_string();
        assert!(err.contains(&want), "idempotency_key {bad:?}: {err}");
    }
    // Both fields are required.
    for missing in ["idea_id", "idempotency_key"] {
        let mut v = body(BASE_ID, "key-0001");
        v.as_object_mut().unwrap().remove(missing);
        let err = decode(v).expect_err(missing).to_string();
        assert!(err.contains("missing field"), "{missing}: {err}");
        assert!(err.contains(missing), "{missing}: {err}");
    }
}

#[test]
fn proposal_idempotency_key_is_bounded_ac7() {
    assert!(IdempotencyKey::parse(&"k".repeat(KEY_MIN)).is_ok());
    assert!(IdempotencyKey::parse(&"k".repeat(KEY_MAX)).is_ok());
    let bad = [
        String::new(),
        "k".repeat(KEY_MIN - 1),
        "k".repeat(KEY_MAX + 1),
        "key 0001".to_owned(),
        "key-0001\n".to_owned(),
        "key-\u{0}001".to_owned(),
        "key-\u{e9}001".to_owned(),
    ];
    for k in &bad {
        assert_eq!(
            IdempotencyKey::parse(k).unwrap_err(),
            ReplayError::InvalidKey,
            "{k:?}"
        );
    }
}

/// AC-07: one key rule. `decision_replay::check_key` is what the approvals route and
/// `IdempotencyKey::parse` both call, so for every input they give the same answer.
#[test]
fn proposal_key_rule_is_one_shared_check_key_ac7() {
    let long = "k".repeat(KEY_MAX + 1);
    let short = "k".repeat(KEY_MIN - 1);
    let edge_lo = "k".repeat(KEY_MIN);
    let edge_hi = "k".repeat(KEY_MAX);
    let good: [&str; 2] = [&edge_lo, &edge_hi];
    let bad: [&str; 8] = [
        "",
        &short,
        &long,
        "key 0001",
        "key-0001\n",
        "key-\u{0}001",
        "key-\u{e9}001",
        "\u{1F600}\u{1F600}\u{1F600}",
    ];
    for k in good {
        assert_eq!(check_key(k), Ok(()), "{k:?}");
        assert!(IdempotencyKey::parse(k).is_ok(), "{k:?}");
    }
    for k in bad {
        assert_eq!(check_key(k), Err(ReplayError::InvalidKey), "{k:?}");
        assert_eq!(
            IdempotencyKey::parse(k).unwrap_err(),
            ReplayError::InvalidKey,
            "{k:?}"
        );
    }
}

/// AC-07: the approvals route and `IdempotencyKey` call the shared rule and keep no copy of it.
#[test]
fn approvals_route_uses_the_shared_check_key_ac7() {
    let split = |s: &'static str| s.split("#[cfg(test)]").next().unwrap();
    let approvals = split(include_str!("../../server/src/routes/approvals.rs"));
    let rec = split(include_str!("../src/recommendation.rs"));
    for (name, src) in [("approvals", approvals), ("IdempotencyKey", rec)] {
        assert!(src.contains("check_key"), "{name} does not call check_key");
        assert!(
            !src.contains("is_ascii_graphic"),
            "{name} keeps its own key rule"
        );
        assert!(
            !src.contains("KEY_MIN"),
            "{name} keeps its own length bounds"
        );
    }
}

// ---- AC-06 ------------------------------------------------------------------------------

/// O7: the exit levels are stop and target, and every exit needs approval, so there is no
/// auto-exit field. No `..`: a new field stops this compiling and has to be reviewed.
#[test]
fn snapshot_exit_fields_are_stop_and_target_only_ac6() {
    let SnapshotInput {
        strategy_id: _,
        instrument_token: _,
        symbol: _,
        side: _,
        entry: _,
        zone: _,
        stop,
        target,
        qty: _,
        charges: _,
        risk_inr: _,
        regime: _,
        why: _,
        as_of: _,
        evidence: _,
        min_trades_evidence: _,
    } = base();
    assert_eq!(stop, known("2450.00"));
    assert_eq!(target, known("2600.00"));
}

#[test]
fn snapshot_repo_fake_matches_port_doc_ac6() {
    let repo = FakeRecommendationSnapshotRepo::default();
    let first = snap(with(|i| {
        i.charges = Field::Unknown(UnknownReason::ChargesUnavailable);
        i.evidence = Field::Unknown(UnknownReason::NoEvidence);
    }));
    let id = first.idea_id().clone();

    // Unknown id: Ok(None), which is neither Unavailable nor Corrupt.
    assert_eq!(run(repo.get(&id)), Ok(None));

    // Stored and read back whole, Unknown fields and reasons included.
    assert_eq!(run(repo.put(&first)), Ok(PutOutcome::Stored));
    assert_eq!(run(repo.get(&id)), Ok(Some(first.clone())));

    // The identical snapshot again: AlreadyStored, nothing changes.
    assert_eq!(run(repo.put(&first)), Ok(PutOutcome::AlreadyStored));
    assert_eq!(run(repo.get(&id)), Ok(Some(first.clone())));

    // Same id (why is not part of it), different content: Conflict, first row kept.
    let other = snap(with(|i| {
        i.charges = Field::Unknown(UnknownReason::ChargesUnavailable);
        i.evidence = Field::Unknown(UnknownReason::NoEvidence);
        i.why = vec!["A different story.".into()];
    }));
    assert_eq!(other.idea_id(), first.idea_id());
    assert_eq!(run(repo.put(&other)), Err(RepoError::Conflict));
    assert_eq!(run(repo.get(&id)), Ok(Some(first.clone())));

    // A second idea lives beside the first.
    let second = snap(with(|i| i.symbol = "INFY".into()));
    assert_eq!(run(repo.put(&second)), Ok(PutOutcome::Stored));
    assert_eq!(run(repo.get(second.idea_id())), Ok(Some(second.clone())));
    assert_eq!(run(repo.get(&id)), Ok(Some(first)));
}

/// SEC-0-4: any content that differs outside the id (zone, why, target-free fields) is a
/// Conflict and the first row stays; the error text carries no snapshot content.
#[test]
fn snapshot_repo_conflict_on_every_non_id_field_keeps_first_row_ac6() {
    let first = snap(base());
    let id = first.idea_id().clone();
    let variants = [
        snap(with(|i| {
            i.zone = Field::Unknown(UnknownReason::NoEntryZone);
        })),
        snap(with(|i| i.why = vec!["SENTINELWHY".into()])),
        snap(with(|i| {
            i.charges = Field::Unknown(UnknownReason::ChargesUnavailable);
        })),
        snap(with(|i| {
            i.regime = Field::Unknown(UnknownReason::RegimeUnavailable);
        })),
    ];
    for other in &variants {
        let repo = FakeRecommendationSnapshotRepo::default();
        assert_eq!(run(repo.put(&first)), Ok(PutOutcome::Stored));
        assert_eq!(other.idea_id(), &id);
        let err = run(repo.put(other)).unwrap_err();
        assert_eq!(err, RepoError::Conflict);
        let shown = format!("{err} {err:?}");
        assert!(
            !shown.contains("SENTINELWHY") && !shown.contains("RELIANCE"),
            "{shown}"
        );
        assert_eq!(run(repo.get(&id)), Ok(Some(first.clone())));
        assert_eq!(run(repo.put(&first)), Ok(PutOutcome::AlreadyStored));
    }
}

/// SEC-0-2: a refused proposal names the field that refused and never repeats the input.
#[test]
fn proposal_refusals_name_the_field_and_never_echo_input_ac7() {
    let bad_id = decode(body("ZZSENTINEL-id", "key-0001"))
        .unwrap_err()
        .to_string();
    assert!(!bad_id.contains("ZZSENTINEL"), "{bad_id}");
    assert!(
        bad_id.contains("idea_id") || bad_id.contains(&IdeaId::parse("x").unwrap_err().to_string()),
        "{bad_id}"
    );
    let bad_key = decode(body(BASE_ID, "ZZSENTINEL key"))
        .unwrap_err()
        .to_string();
    assert!(!bad_key.contains("ZZSENTINEL"), "{bad_key}");
    assert!(
        bad_key.contains(&ReplayError::InvalidKey.to_string()),
        "{bad_key}"
    );
    let bad_key_dbg = format!("{:?}", IdempotencyKey::parse("ZZSENTINEL key").unwrap_err());
    assert!(!bad_key_dbg.contains("ZZSENTINEL"));
    // Valid bounds are accepted exactly through the decoder too.
    for k in ["k".repeat(KEY_MIN), "k".repeat(KEY_MAX)] {
        assert!(decode(body(BASE_ID, &k)).is_ok());
    }
    for k in ["k".repeat(KEY_MIN - 1), "k".repeat(KEY_MAX + 1)] {
        assert!(decode(body(BASE_ID, &k)).is_err());
    }
}

/// SEC-0-3 addition: a huge or non-ASCII body id gives parse's error through serde, no panic.
#[test]
fn proposal_id_decoding_matches_parse_for_huge_and_non_ascii_ac8() {
    let huge = "a".repeat(100_000);
    let accent = "\u{e9}".repeat(40);
    for bad in [huge.as_str(), accent.as_str(), "abc ", "abc\n"] {
        let want = IdeaId::parse(bad).unwrap_err();
        assert_eq!(IdeaId::try_from(bad.to_owned()), Err(want));
        let err = decode(body(bad, "key-0001")).unwrap_err().to_string();
        assert!(err.contains(&want.to_string()), "{err}");
        assert!(err.len() < 1000, "error echoes the input");
    }
}

/// The port doc states the codes the fake is held to above.
#[test]
fn snapshot_repo_port_doc_names_its_codes_ac6() {
    let src = include_str!("../src/recommendation.rs");
    let at = src
        .find("pub trait RecommendationSnapshotRepo")
        .expect("port lives in recommendation.rs");
    // The trait's own doc comment plus its body.
    let doc_start = src[..at].rfind("\n\n").unwrap_or(0);
    let end = at + src[at..].find("\n}").expect("trait body closes");
    let port = &src[doc_start..end];
    for word in ["Conflict", "None", "AlreadyStored"] {
        assert!(port.contains(word), "port doc does not mention {word}");
    }
}
