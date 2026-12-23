use std::path::Path;
use std::str::FromStr;

use super::*;
use crate::foldvote::FoldVote;
use crate::metrics::{RunFacts, assess};
use crate::walkforward::{FoldResult, PooledMetrics};

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn cfg() -> BacktestConfig {
    BacktestConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")).unwrap()
}

/// An empty-trade result with `ran` folds that had an OOS run and `skipped` that had none.
fn result(
    c: &BacktestConfig,
    ran: usize,
    skipped: usize,
    pf: &str,
    in_run: u32,
) -> PooledWalkForwardResult {
    let m = Metrics::from_trades(&[], d("100000"), &[]).unwrap();
    let fold = |oos: bool| FoldResult {
        chosen: 0,
        is: m.clone(),
        oos: oos.then(|| m.clone()),
        skipped_in_is: !oos,
        thin: false,
    };
    let folds = (0..ran)
        .map(|_| fold(true))
        .chain((0..skipped).map(|_| fold(false)));
    let facts = RunFacts {
        folds: u32::try_from(ran).unwrap(),
        regimes: 0,
        costs_approximate: false,
        trials_in_run: in_run,
    };
    PooledWalkForwardResult {
        folds: folds.collect(),
        oos_trades: Vec::new(),
        pooled: PooledMetrics {
            trades: 0,
            r_trades: 0,
            net_pnl: Decimal::ZERO,
            profit_factor: Some(d(pf)),
            expectancy_r: Some(d("0.2")),
        },
        assessment: assess(c, &m, &facts).unwrap(),
        vote: FoldVote {
            voting_folds: 0,
            profitable_folds: 0,
            skipped_folds: 0,
            profitable_pct: None,
            vote_ok: true,
            oos_is_ratio: None,
            ratio_ok: true,
            single_fold_ok: true,
        },
        trials: c.trials.total_trials(in_run),
        param_sets: Vec::new(),
        gate_evidence: "test",
        missing: Vec::new(),
        per_instrument: Vec::new(),
        distinct_entry_dates: 0,
    }
}

fn reasons(c: &BacktestConfig, r: &PooledWalkForwardResult) -> Vec<String> {
    match build_verdict(c, r, Some(Decimal::ONE), CostBasis::Dated).verdict() {
        Verdict::Fail { reasons } => reasons.clone(),
        _ => Vec::new(),
    }
}

#[test]
fn verdict_folds_count_only_folds_with_an_oos_run() {
    let c = cfg();
    let r = result(&c, 3, 1, "2", 1);
    let why = reasons(&c, &r);
    assert!(why.contains(&"folds 3 < 4".to_owned()), "{why:?}");
}

#[test]
fn verdict_prior_trials_counted_once() {
    let mut c = cfg();
    // Total 41 is tier 2 (+0.2): bar 1.5. Counted twice (81) it would be tier 3: 1.6.
    c.trials.prior_trials = 40;
    let r = result(&c, 4, 0, "1.55", 1);
    assert_eq!(r.assessment.required_profit_factor, d("1.5"));
    let why = reasons(&c, &r);
    assert!(
        !why.iter().any(|w| w.starts_with("profit factor")),
        "{why:?}"
    );
}

#[test]
fn verdict_refuses_a_dated_pass_the_assessment_does_not_back() {
    let c = cfg();
    let mut r = result(&c, 4, 0, "2", 1);
    r.assessment.meets_pooled_bar = false;
    let why = reasons(&c, &r);
    assert!(
        why.iter().any(|w| w.starts_with("pooled assessment")),
        "{why:?}"
    );
}

#[test]
fn symbol_bidi_and_format_characters_are_stripped() {
    assert_eq!(
        clean_symbol("AB\u{202E}C\u{2066}D\u{2069}\u{200B}&-_1\n"),
        "ABCD&-_1"
    );
}

#[test]
fn symbol_allowlist_drops_line_separators_and_letter_marks() {
    assert_eq!(
        clean_symbol("M\u{2028}&M\u{2029}\u{061C}\u{00AD}\u{E0041}-X.1_"),
        "M&M-X.1_"
    );
}

#[test]
fn symbol_is_capped_at_32_characters() {
    assert_eq!(clean_symbol(&"A".repeat(100)).len(), 32);
}

/// QUAN-419-1: the fingerprint binds an `Assessed` to the result, stress figure, basis and
/// config it judged, so one built for another run (even with an equal verdict) differs.
#[test]
fn assessed_fingerprint_differs_for_another_result() {
    let c = cfg();
    let r = result(&c, 3, 1, "2", 1);
    let one = Some(Decimal::ONE);
    let base = build_verdict(&c, &r, one, CostBasis::Dated);
    assert!(base.fingerprint.is_some());
    // `Assessed` has no `PartialEq` (two `None` fingerprints must never compare equal).
    let again = build_verdict(&c, &r, one, CostBasis::Dated);
    assert_eq!(again.verdict(), base.verdict());
    assert_eq!(again.fingerprint, base.fingerprint);
    // Another result with the same verdict: only the fingerprint tells them apart.
    let other = PooledWalkForwardResult {
        gate_evidence: "another run",
        ..r.clone()
    };
    let a = build_verdict(&c, &other, one, CostBasis::Dated);
    assert_eq!(a.verdict(), base.verdict());
    assert_ne!(a.fingerprint, base.fingerprint);
    let mut c2 = cfg();
    c2.walk_forward.min_folds += 1;
    for differs in [
        build_verdict(&c, &r, Some(d("2")), CostBasis::Dated),
        build_verdict(&c, &r, None, CostBasis::Dated),
        build_verdict(&c, &r, one, CostBasis::Approximate),
        build_verdict(&c2, &r, one, CostBasis::Dated),
    ] {
        assert_ne!(differs.fingerprint, base.fingerprint, "{differs:?}");
    }
}

/// AC-117 c (RG-D4): the `None` cases cannot arise from the public API, so they are tested over
/// the one private helper that compares the two optional fingerprints. NAME ASSUMED:
/// `fingerprint_state(assessed_side: Option<u64>, draft_side: Option<u64>) -> FingerprintCheck`.
#[test]
fn fingerprint_state_over_all_combinations() {
    assert_eq!(fingerprint_state(Some(7), Some(7)), FingerprintCheck::Same);
    assert_eq!(
        fingerprint_state(Some(7), Some(8)),
        FingerprintCheck::Differs
    );
    assert_eq!(
        fingerprint_state(Some(7), None),
        FingerprintCheck::Missing,
        "draft side None"
    );
    assert_eq!(
        fingerprint_state(None, Some(7)),
        FingerprintCheck::Missing,
        "assessed side None"
    );
    assert_eq!(
        fingerprint_state(None, None),
        FingerprintCheck::Missing,
        "None vs None is never Same"
    );
}
