//! AC-95: `Field::known` gives the value only when there is one.

use bazaar_core::field::{Field, UnknownReason};

#[test]
fn field_known_is_none_for_unknown() {
    assert_eq!(Field::Known(7).known(), Some(&7));
    assert_eq!(Field::<i32>::Unknown(UnknownReason::NoPrice).known(), None);
}
