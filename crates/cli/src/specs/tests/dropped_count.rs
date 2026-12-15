//! CR-372-2: with the positions unreadable, a dropped watchlist symbol left without a spec is
//! named in `WatchedNoSpec` only, never also counted in `NoUsableSpec`.

use super::*;

#[tokio::test]
async fn unreadable_dropped_symbol_without_a_spec_is_not_counted_twice() {
    let (_d, cfg, store) = setup(&["TESTEQ", "NOPE"]).await;
    let h = HeldSymbols::Unreadable;
    let (snap, w) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(6), h).await;
    assert_eq!(snap.spec("NOPE"), None);
    assert!(snap.spec("TESTEQ").is_some(), "{w:?}");
    let named = SpecWarning::WatchedNoSpec(vec!["NOPE".to_owned()], 0);
    assert!(w.contains(&named), "{w:?}");
    assert!(
        !w.iter().any(|w| matches!(w, SpecWarning::NoUsableSpec(_))),
        "{w:?}"
    );
}
