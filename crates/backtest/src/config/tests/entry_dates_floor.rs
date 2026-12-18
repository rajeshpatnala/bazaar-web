use super::*;

#[test]
fn min_distinct_entry_dates_below_floor_is_refused() {
    let r = with(
        "walk_forward",
        "min_distinct_entry_dates",
        Value::Integer(29),
    );
    assert_eq!(key_of(r), "walk_forward.min_distinct_entry_dates");
    assert!(
        with(
            "walk_forward",
            "min_distinct_entry_dates",
            Value::Integer(30)
        )
        .is_ok()
    );
}
