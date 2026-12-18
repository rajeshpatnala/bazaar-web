use super::*;

#[test]
fn pending_outcomes_max_is_bounded_one_to_a_thousand() {
    let key = "pending_outcomes_max";
    let (lo, hi) = PENDING_OUTCOMES_MAX_RANGE;
    let ok =
        |v: u32| parse_str::<RiskConfig>(&with(&format!("{key} = 64"), &format!("{key} = {v}")));
    assert_eq!(ok(lo).unwrap().execution.pending_outcomes_max, lo);
    assert_eq!(ok(hi).unwrap().execution.pending_outcomes_max, hi);
    for bad in [lo - 1, hi + 1] {
        assert!(ok(bad).unwrap_err().to_string().contains(key), "{bad}");
    }
}

#[test]
fn pending_outcomes_max_missing_is_refused_naming_the_key() {
    let key = "pending_outcomes_max";
    let text = with(&format!("{key} = 64\n"), "");
    assert!(!text.contains(key), "the key line must be removed");
    // No default fills the gap: the missing-field (Parse) rule refuses, not the 1..=1000 range rule.
    let err = parse_str::<RiskConfig>(&text).expect_err("a missing bound must not load");
    assert!(
        matches!(&err, ConfigError::Parse { file, .. } if *file == RiskConfig::FILE),
        "{err:?}"
    );
    let shown = err.to_string();
    assert!(shown.contains(key) && shown.contains("missing"), "{shown}");
}
