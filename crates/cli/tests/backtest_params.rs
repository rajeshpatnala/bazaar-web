//! F9E slice 15a3 acceptance tests (AC-56): the canonical params text and its SHA-256.
//!
//! Names assumed (not in the criteria): `bazaar_cli::backtest::params_text(
//! sets: &[Vec<(String, String)>]) -> Result<String, AssembleError>` (one set for a plain run,
//! several for walk-forward); `params_sha256(text: &str) -> String` (lowercase hex);
//! `AssembleError::Param { key: String, rule: ParamRule }`;
//! `ParamRule::{Separator, EmptyKey, DuplicateKey}`.
//! `sha2` is the normal dependency the slice adds to `bazaar-cli`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fmt::Write as _;

use bazaar_cli::backtest::{AssembleError, ParamRule, params_sha256, params_text};
use sha2::{Digest, Sha256};

type Set = Vec<(String, String)>;

fn set(p: &[(&str, &str)]) -> Set {
    p.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn texts(sets: &[Set]) -> String {
    match params_text(sets) {
        Ok(t) => t,
        Err(e) => panic!("{sets:?} refused: {e:?}"),
    }
}

fn text(p: &[(&str, &str)]) -> String {
    texts(&[set(p)])
}

fn hash(p: &[(&str, &str)]) -> String {
    params_sha256(&text(p))
}

/// SHA-256 computed here, so the helper is not checked against itself.
fn sha(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .fold(String::new(), |mut out, b| {
            write!(out, "{b:02x}").unwrap();
            out
        })
}

const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

#[test]
fn run_assembler_hashes_params_text() {
    assert_eq!(params_sha256("abc"), ABC);
    assert_eq!(sha("abc"), ABC);

    let want = "fast=5,mode=x,slow=20,stop=1.5";
    let one: &[(&str, &str)] = &[
        ("slow", "20.0"),
        ("mode", "x"),
        ("stop", "1.50"),
        ("fast", "5"),
    ];
    let other: &[(&str, &str)] = &[
        ("fast", "5"),
        ("stop", "1.5"),
        ("slow", "20"),
        ("mode", "x"),
    ];
    for p in [one, other] {
        assert_eq!(text(p), want);
        assert_eq!(hash(p), sha(want));
    }
    assert_eq!(text(&[("b", "2.50"), ("a", "1")]), "a=1,b=2.5");
    // Trailing zeros of a whole number are not decimals.
    assert_eq!(text(&[("n", "100")]), "n=100");
}

#[test]
fn run_assembler_hashes_params_text_without_collisions() {
    assert_eq!(text(&[("n", "1.50")]), text(&[("n", "1.5")]));
    assert_eq!(text(&[("n", "-0.0")]), text(&[("n", "0")]));
    for (a, b) in [("1.5", "1.05"), ("20", "200"), ("1", "-1"), ("x", "X")] {
        assert_ne!(hash(&[("n", a)]), hash(&[("n", b)]), "{a} vs {b}");
    }
    assert_ne!(hash(&[("a", "1")]), hash(&[("b", "1")]));
    // More digits than a Decimal holds: never rounded into each other.
    assert_ne!(
        hash(&[("n", "1.00000000000000000000000000000001")]),
        hash(&[("n", "1.00000000000000000000000000000002")])
    );
    assert_ne!(
        hash(&[("n", "1.00000000000000000000000000000001")]),
        hash(&[("n", "1")])
    );
}

#[test]
fn run_assembler_hashes_params_text_for_walk_forward_sets() {
    let (two, one_long, one) = (
        set(&[("n", "2"), ("m", "7")]),
        set(&[("m", "7"), ("n", "1.50")]),
        set(&[("n", "1.5"), ("m", "7")]),
    );
    // Distinct sets only, their texts sorted, joined by `;`.
    let want = "m=7,n=1.5;m=7,n=2";
    for sets in [
        vec![two.clone(), one_long.clone(), one.clone()],
        vec![one.clone(), two.clone()],
        vec![one_long, two.clone(), two.clone()],
    ] {
        assert_eq!(texts(&sets), want, "{sets:?}");
        assert_eq!(params_sha256(&texts(&sets)), sha(want));
    }
    let changed = texts(&[one, set(&[("n", "3"), ("m", "7")])]);
    assert_ne!(params_sha256(&changed), sha(want));
}

fn assert_refused(sets: &[Set], key: &str, rule: ParamRule) {
    match params_text(sets) {
        Err(AssembleError::Param { key: k, rule: r }) => {
            assert_eq!((k.as_str(), r), (key, rule), "{sets:?}");
        }
        other => panic!("{sets:?}: expected a params refusal, got {other:?}"),
    }
}

#[test]
fn run_assembler_hashes_params_text_and_refuses_separators() {
    let good = set(&[("a", "1")]);
    for c in [",", ";", "="] {
        let bad_key = format!("k{c}x");
        let bad_value = format!("1{c}2");
        for (bad, key) in [
            (set(&[(&bad_key, "1")]), bad_key.as_str()),
            (set(&[("k", &bad_value)]), "k"),
        ] {
            assert_refused(std::slice::from_ref(&bad), key, ParamRule::Separator);
            // Also when it is the second walk-forward set, and not the first key of its set.
            assert_refused(&[good.clone(), bad.clone()], key, ParamRule::Separator);
            let mut second = good.clone();
            second.extend(bad);
            assert_refused(&[second], key, ParamRule::Separator);
        }
    }
    // A value that would forge a second pair.
    assert_refused(
        &[set(&[("fast", "20,slow=50")])],
        "fast",
        ParamRule::Separator,
    );
}

#[test]
fn run_assembler_hashes_params_text_and_refuses_a_blank_or_repeated_key() {
    assert_refused(&[set(&[("", "1")])], "", ParamRule::EmptyKey);
    // Never last-one-wins, whether or not the two values agree.
    for second in ["2", "1"] {
        let twice = set(&[("k", "1"), ("a", "0"), ("k", second)]);
        assert_refused(
            std::slice::from_ref(&twice),
            "k",
            ParamRule::DuplicateKey,
        );
        assert_refused(&[set(&[("k", "1")]), twice], "k", ParamRule::DuplicateKey);
    }
}
