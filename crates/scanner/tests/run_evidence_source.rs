//! LIVE slice 0a2, AC-02: `EvidenceSource::run_evidence`. A fake-based test only proves the
//! contract's shape; membership, segment and the `as_of` cutoff are proven on the real adapter
//! (F9E 17b1, AC-36 and AC-70), so here the trait doc must state them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::str::FromStr;

use bazaar_core::backtest_run::{CostBasis, RunId};
use bazaar_core::evidence::{RunEvidence, RunEvidenceInput, UniverseBasis};
use bazaar_scanner::EvidenceSource;
use bazaar_scanner::types::Evidence;
use chrono::{DateTime, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use rust_decimal::Decimal;

const MEMBER: u64 = 101;
const NON_MEMBER: u64 = 999;

/// One run of one strategy over a one-stock universe.
struct OneRun;

impl EvidenceSource for OneRun {
    fn for_instrument(&self, _: &str, _: u64, _: DateTime<Tz>) -> Option<Evidence> {
        None
    }
    fn for_strategy(&self, _: &str, _: DateTime<Tz>) -> Option<Evidence> {
        None
    }
    fn run_evidence(
        &self,
        strategy_id: &str,
        instrument_token: u64,
        _as_of: DateTime<Tz>,
    ) -> Option<RunEvidence> {
        (strategy_id == "orb" && instrument_token == MEMBER).then(|| {
            RunEvidence::new(RunEvidenceInput {
                run_id: RunId::from(1),
                pooled_trades: 40,
                pooled_profit_factor: Some(Decimal::from_str("1.45").unwrap()),
                pooled_expectancy_r: Some(Decimal::from_str("0.21").unwrap()),
                walk_forward_pass: true,
                cost_basis: CostBasis::Approximate,
                universe_size: 1,
                traded_instruments: 1,
                universe_basis: UniverseBasis::CurrentMembers,
                own_trades: 40,
                own_net_after_charges: Decimal::from_str("812.40").unwrap(),
                own_expectancy_r: Some(Decimal::from_str("0.21").unwrap()),
            })
            .unwrap()
        })
    }
}

#[test]
fn run_evidence_none_for_non_member_ac2() {
    let src: &dyn EvidenceSource = &OneRun;
    let as_of = Kolkata.with_ymd_and_hms(2026, 12, 10, 15, 30, 0).unwrap();
    let hit = src
        .run_evidence("orb", MEMBER, as_of)
        .expect("a member has evidence");
    assert_eq!(hit.pooled_trades(), 40);
    assert!(src.run_evidence("orb", NON_MEMBER, as_of).is_none());
    assert!(src.run_evidence("other", MEMBER, as_of).is_none());
}

/// The `///` lines directly above `fn run_evidence`, and the signature after it.
fn declaration() -> (String, String) {
    let src = include_str!("../src/ports.rs");
    let at = src.find("fn run_evidence").expect("declared in ports.rs");
    let mut doc: Vec<&str> = src[..at]
        .lines()
        .rev()
        .map(str::trim)
        .skip_while(|l| l.is_empty())
        .take_while(|l| l.starts_with("///"))
        // Without the markers, a phrase that wraps onto the next line still matches.
        .map(|l| l.trim_start_matches('/').trim())
        .collect();
    doc.reverse();
    let signature: String = src[at..]
        .chars()
        .take_while(|c| *c != ';' && *c != '{')
        .chain(src[at..].chars().find(|c| *c == ';' || *c == '{'))
        .collect();
    (doc.join(" ").to_lowercase(), signature)
}

#[test]
fn run_evidence_is_required_with_no_default_body_ac2() {
    let (_, signature) = declaration();
    assert!(
        signature.ends_with(';'),
        "a default body would let a source skip it: {signature}"
    );
}

#[test]
fn run_evidence_doc_states_membership_segment_and_use_ac2() {
    let (doc, _) = declaration();
    for word in [
        "member",
        "universe",
        "segment",
        "cash equity",
        "daily",
        "none",
        "as_of",
        "g01",
        "pooled",
        "low_evidence",
        "shrink",
        "display",
        "walk_forward_pass",
    ] {
        assert!(
            doc.contains(word),
            "run_evidence doc does not say {word:?}: {doc}"
        );
    }
    // As a whole word: "known" must not count.
    assert!(
        words(&doc).contains(&"own"),
        "run_evidence doc does not say \"own\": {doc}"
    );
    assert_cutoff_covers_every_figure(&doc);
}

fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .collect()
}

/// QUAN-299-5: one sentence puts the run-level figures, not only the trades, before `as_of`.
fn assert_cutoff_covers_every_figure(doc: &str) {
    let sentence = doc
        .split(". ")
        .find(|s| s.contains("walk_forward_pass"))
        .expect("a sentence names walk_forward_pass");
    let words = words(sentence);
    let any = |of: &[&str]| of.iter().any(|w| words.contains(w));
    for phrase in ["closed before", "as_of", "expectancy"] {
        assert!(
            sentence.contains(phrase),
            "the cutoff sentence does not say {phrase:?}: {sentence}"
        );
    }
    assert!(
        any(&["trade", "trades"]),
        "the cutoff sentence does not name trades: {sentence}"
    );
    assert!(
        any(&["fold", "folds"]),
        "the cutoff sentence does not name folds: {sentence}"
    );
    assert!(
        any(&["pf"]) || sentence.contains("profit factor"),
        "the cutoff sentence does not name the profit factor: {sentence}"
    );
    assert!(
        any(&["m", "traded_instruments"]),
        "the cutoff sentence does not name M: {sentence}"
    );
    assert!(
        any(&["k", "universe_size"]),
        "the cutoff sentence does not name K: {sentence}"
    );
}
