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
