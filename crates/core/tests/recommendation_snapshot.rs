//! LIVE slice 0, AC-03..AC-06: `RecommendationSnapshot`, the idea id, the proposal contract and
//! the repo port. Written before the code: every name below is assumed (see the shared test list);
//! adjust `base()` / `evidence()` in ONE place if a name moves.
//!
//! Idea id formula the vectors below pin: lowercase hex SHA-256 of these nine parts joined by
//! `\n`, no trailing newline: `v1`, strategy id, symbol, `BUY`|`SELL`, entry, stop, target, qty,
//! scan `as_of` (RFC 3339 with `+05:30`). Decimals are normalized (`2500.50` -> `2500.5`); an
//! Unknown value is `?`. Text fields refuse newlines, so the parts cannot run into each other.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::str::FromStr;
use std::task::{Context, Poll, Waker};

use bazaar_core::backtest_run::{CostBasis, RunId};
use bazaar_core::decision_replay::{KEY_MAX, KEY_MIN, ReplayError};
use bazaar_core::evidence::{RunEvidence, RunEvidenceInput, UniverseBasis};
use bazaar_core::ports::RepoError;
use bazaar_core::recommendation::{
    Field, IDEA_ID_LEN, IdeaId, IdeaIdError, IdempotencyKey, Proposal, RecommendationRepo,
    RecommendationSnapshot, Regime, Side, SnapshotError, SnapshotInput, UnknownReason,
};
use bazaar_core::testutil::FakeRecommendationRepo;
use chrono::{DateTime, Duration, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use rust_decimal::Decimal;

/// `printf 'v1\norb\nRELIANCE\nBUY\n2500.5\n2450\n2600\n8\n2026-12-10T15:30:00+05:30' | shasum -a 256`
const BASE_ID: &str = "623829c28be3338e866adf04f248ae89489c85845d406fff01841d84a04bb24a";
/// Same, with entry and qty Unknown:
/// `printf 'v1\norb\nRELIANCE\nBUY\n?\n2450\n2600\n?\n2026-12-10T15:30:00+05:30' | shasum -a 256`
const UNSIZED_ID: &str = "0586e4b7ad66c763ab23aa9c81113297089b8346d0205327040d38bc346423c6";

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
        own_net_after_charges: dec("812.40"),
        own_expectancy_r: (own > 0).then(|| dec("0.12")),
    })
    .unwrap()
}

fn base() -> SnapshotInput {
    SnapshotInput {
        strategy_id: "orb".into(),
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
    assert_eq!(IDEA_ID_LEN, 64);
    assert_eq!(id_of(base()), BASE_ID, "known input vector");
    assert_eq!(id_of(base()), id_of(base()), "equal inputs, equal id");

    let changed = [
        ("strategy_id", with(|i| i.strategy_id = "orc".into())),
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

#[test]
fn idea_id_parse_refuses_hostile_text_ac5() {
    assert_eq!(
        IdeaId::parse(BASE_ID).unwrap(),
        snap(base()).idea_id().clone()
    );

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

    let hostile = format!("ZZSENTINEL{}", &BASE_ID[10..]);
    let err = IdeaId::parse(&hostile).unwrap_err();
    let shown = format!("{err} {err:?}");
    assert!(!shown.contains("ZZSENTINEL"), "error echoed the input");
}

#[test]
fn proposal_carries_no_client_price_or_qty_ac5() {
    let p = Proposal {
        idea_id: IdeaId::parse(BASE_ID).unwrap(),
        idempotency_key: IdempotencyKey::parse("key-0001").unwrap(),
    };
    // No `..`: adding a price, qty, stop or any other field stops this compiling.
    let Proposal {
        idea_id,
        idempotency_key,
    } = p;
    assert_eq!(idea_id.as_str(), BASE_ID);
    assert_eq!(idempotency_key.as_str(), "key-0001");
}

#[test]
fn proposal_idempotency_key_is_bounded_ac5() {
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

/// The contracts are built through their constructors only: nothing decodes or defaults them.
#[test]
fn snapshot_and_proposal_cannot_be_built_around_their_checks_ac5() {
    let prod = include_str!("../src/recommendation.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    for line in prod.lines().map(str::trim) {
        if line.starts_with("#[derive(") {
            assert!(!line.contains("Default"), "derived Default: {line}");
            assert!(!line.contains("Deserialize"), "derived Deserialize: {line}");
        }
    }
    assert!(!prod.contains("impl Default for"));
    for bad in [
        "DefaultHasher",
        "f64",
        "f32",
        "SystemTime",
        "Utc::now",
        "Local::now",
        "Instant::now",
    ] {
        assert!(!prod.contains(bad), "production code mentions {bad}");
    }
}

// ---- AC-06 ------------------------------------------------------------------------------

/// O7: the exit levels are stop and target, and every exit needs approval, so there is no
/// auto-exit field. No `..`: a new field stops this compiling and has to be reviewed.
#[test]
fn snapshot_exit_fields_are_stop_and_target_only_ac6() {
    let SnapshotInput {
        strategy_id: _,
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
    let repo = FakeRecommendationRepo::default();
    let first = snap(with(|i| {
        i.charges = Field::Unknown(UnknownReason::ChargesUnavailable);
        i.evidence = Field::Unknown(UnknownReason::NoEvidence);
    }));
    let id = first.idea_id().clone();

    // Unknown id: Ok(None), which is neither Unavailable nor Corrupt.
    assert_eq!(run(repo.get_snapshot(&id)), Ok(None));

    // Stored and read back whole, Unknown fields and reasons included.
    assert_eq!(run(repo.put_snapshot(&first)), Ok(()));
    assert_eq!(run(repo.get_snapshot(&id)), Ok(Some(first.clone())));

    // The identical snapshot again: accepted, nothing changes.
    assert_eq!(run(repo.put_snapshot(&first)), Ok(()));
    assert_eq!(run(repo.get_snapshot(&id)), Ok(Some(first.clone())));

    // Same id (why is not part of it), different content: Conflict, first row kept.
    let other = snap(with(|i| {
        i.charges = Field::Unknown(UnknownReason::ChargesUnavailable);
        i.evidence = Field::Unknown(UnknownReason::NoEvidence);
        i.why = vec!["A different story.".into()];
    }));
    assert_eq!(other.idea_id(), first.idea_id());
    assert_eq!(run(repo.put_snapshot(&other)), Err(RepoError::Conflict));
    assert_eq!(run(repo.get_snapshot(&id)), Ok(Some(first.clone())));

    // A second idea lives beside the first.
    let second = snap(with(|i| i.symbol = "INFY".into()));
    assert_eq!(run(repo.put_snapshot(&second)), Ok(()));
    assert_eq!(
        run(repo.get_snapshot(second.idea_id())),
        Ok(Some(second.clone()))
    );
    assert_eq!(run(repo.get_snapshot(&id)), Ok(Some(first)));
}

/// The port doc states the codes the fake is held to above.
#[test]
fn snapshot_repo_port_doc_names_its_codes_ac6() {
    let src = include_str!("../src/recommendation.rs");
    let at = src
        .find("pub trait RecommendationRepo")
        .expect("port lives in recommendation.rs");
    // The trait's own doc comment plus its body.
    let doc_start = src[..at].rfind("\n\n").unwrap_or(0);
    let end = at + src[at..].find("\n}").expect("trait body closes");
    let port = &src[doc_start..end];
    for word in ["Conflict", "None"] {
        assert!(port.contains(word), "port doc does not mention {word}");
    }
}
