//! F9E-evidence slice 15b0a, written before the code (tests first): the symbol rules of
//! `check_request` (AC-82, AC-86). Fixture candles and fakes only; nothing reads `data/`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod backtest_support;

use backtest_support::*;
use bazaar_cli::backtest::{AssembleError, MAX_SYMBOL_LEN};

fn assert_universe_refusal(e: &AssembleError, text: &str) {
    assert!(
        matches!(e, AssembleError::InvalidRequest { field } if *field == "universe"),
        "expected the universe refusal, got {e:?}"
    );
    let shown = format!("{e} | {e:?}");
    assert!(!shown.contains(text), "the symbol text was echoed: {shown}");
}

fn nothing_read(w: &World) {
    assert!(w.candles.calls.lock().unwrap().is_empty(), "candles read");
    assert!(w.history.calls.lock().unwrap().is_empty(), "history read");
}

#[tokio::test]
async fn check_request_refuses_bidi_and_overlong_symbol() {
    assert_eq!(MAX_SYMBOL_LEN, 32);
    let long = "A".repeat(MAX_SYMBOL_LEN + 1);
    let bad = [
        "QZX\u{202E}ABC".to_owned(),
        "QZX\u{2028}ABC".to_owned(),
        "QZX\tABC".to_owned(),
        "QZX\0ABC".to_owned(),
        "QZX\u{7f}ABC".to_owned(),
        "QZX\u{c9}ABC".to_owned(),
        "QZX.ABC".to_owned(),
        "QZX/ABC".to_owned(),
        "QZX,ABC".to_owned(),
        long,
    ];
    for s in &bad {
        let mut w = World::one();
        w.add(s);
        let marker = if s.starts_with("QZX") {
            "QZX"
        } else {
            s.as_str()
        };
        let e = w.refused(&request(&[s.as_str()])).await;
        assert_universe_refusal(&e, marker);
        nothing_read(&w);
        // One bad symbol among valid ones still refuses the whole request.
        let e = w.refused(&request(&["ABC", s.as_str()])).await;
        assert_universe_refusal(&e, marker);
        nothing_read(&w);
        // ... and also when the bad one comes first.
        let e = w.refused(&request(&[s.as_str(), "ABC"])).await;
        assert_universe_refusal(&e, marker);
        nothing_read(&w);
    }
    // Exactly the cap, and `&`, `-`, `_` and an inner space, are accepted.
    for ok in [
        "M&M",
        "BAJAJ-AUTO",
        "A_B",
        "A B",
        &"A".repeat(MAX_SYMBOL_LEN),
    ] {
        let mut w = World::one();
        w.add(ok);
        w.ok(&request(&[ok])).await;
    }
}

#[tokio::test]
async fn symbols_flag_canonicalised_and_request_refuses_lowercase() {
    // check_request itself: lowercase-only and padded-only are separate refusals.
    for s in ["tcs", "Tcs", " TCS", "TCS ", "\u{a0}TCS"] {
        let mut w = World::one();
        w.add(s);
        let e = w.refused(&request(&[s])).await;
        assert_universe_refusal(&e, s.trim());
        nothing_read(&w);
    }
    // A list where only the last symbol is bad is refused.
    let mut w = World::one();
    w.add("TCS");
    let e = w.refused(&request(&["ABC", "TCS", "infy"])).await;
    assert_universe_refusal(&e, "infy");
    nothing_read(&w);
    // The canonical form of the same names is accepted.
    let mut w = World::one();
    w.add("TCS");
    w.add("INFY");
    w.ok(&request(&["ABC", "TCS", "INFY"])).await;
}
