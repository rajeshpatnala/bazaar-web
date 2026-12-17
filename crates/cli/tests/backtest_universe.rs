//! F9E slice 15a: `UniverseSpec`, the universe the one `BacktestRunInput` site takes (for 14c).

#![allow(clippy::expect_used, clippy::panic)]

use bazaar_cli::backtest::{AssembleError, UniverseSource, UniverseSpec};
use bazaar_core::evidence::UniverseBasis;

fn adhoc(label: &str, members: Vec<u64>) -> Result<UniverseSpec, AssembleError> {
    UniverseSpec::new(
        UniverseSource::AdHoc,
        label.to_owned(),
        members,
        UniverseBasis::CurrentMembers,
    )
}

fn field(r: Result<UniverseSpec, AssembleError>) -> &'static str {
    match r {
        Err(AssembleError::InvalidRequest { field }) => field,
        other => panic!("expected InvalidRequest, got {other:?}"),
    }
}

#[test]
fn universe_hash_is_sha256_of_comma_joined_tokens() {
    let u = adhoc("ABC,XYZ", vec![101, 205]).expect("valid");
    // `printf '101,205' | shasum -a 256`, computed outside the code.
    assert_eq!(
        u.sha256(),
        "ea294763e6f2a7d2b51c5f79918b489827d0cac188057469e223d0444f6e23c1"
    );
    assert_eq!(u.members(), &[101, 205]);
    assert_eq!(u.label(), "ABC,XYZ");
    assert_eq!(u.basis(), UniverseBasis::CurrentMembers);
    assert_eq!(u.source(), &UniverseSource::AdHoc);
}

#[test]
fn universe_refuses_empty_unsorted_or_repeated_members() {
    assert_eq!(field(adhoc("A", vec![])), "universe_members");
    assert_eq!(field(adhoc("A,B", vec![205, 101])), "universe_members");
    assert_eq!(field(adhoc("A,B", vec![101, 101])), "universe_members");
}

#[test]
fn universe_refuses_bad_label_and_unmatched_name() {
    assert_eq!(field(adhoc(" ", vec![1])), "universe");
    assert_eq!(field(adhoc("A\nB", vec![1])), "universe");
    let named = UniverseSpec::new(
        UniverseSource::ConfigNamed {
            name: "nifty".to_owned(),
        },
        "other".to_owned(),
        vec![1],
        UniverseBasis::CurrentMembers,
    );
    assert_eq!(field(named), "universe");
}
