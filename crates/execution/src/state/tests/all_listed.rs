//! RISK-393-8: the test build stops here when a state is added; list it in `OrderState::ALL`
//! (which `from_label` reads), then add it to this match.

use super::*;

const _: () = match OrderState::Proposed {
    OrderState::Proposed
    | OrderState::PendingApproval
    | OrderState::Approved
    | OrderState::Sent
    | OrderState::PartiallyFilled
    | OrderState::Unknown
    | OrderState::Blocked
    | OrderState::Declined
    | OrderState::Expired
    | OrderState::Filled
    | OrderState::Rejected
    | OrderState::Cancelled => (),
};

#[test]
fn all_lists_every_state_once() {
    assert_eq!(OrderState::ALL, STATES);
}

#[test]
fn every_label_parses_back_and_an_unknown_label_is_none() {
    for s in STATES {
        assert_eq!(OrderState::from_label(s.as_str()), Some(s));
    }
    assert_eq!(OrderState::from_label("Sent"), None);
    assert_eq!(OrderState::from_label(""), None);
}
