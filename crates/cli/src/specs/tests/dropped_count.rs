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

/// CR-372-5: a dropped symbol with a snapshot row is given an exit-only spec and counted once in
/// `NoUsableSpec` (refused for entry); one with no row is only named.
#[tokio::test]
async fn unreadable_dropped_symbol_with_a_snapshot_is_exit_only_and_counted_once() {
    let (_d, cfg, store) = setup(&["TESTEQ", "NOPE"]).await;
    let other = Instrument {
        tradingsymbol: "OTHER".into(),
        ..row()
    };
    let day7 = chrono::NaiveDate::from_ymd_opt(2026, 1, 7).unwrap();
    store.upsert_instruments(&[other], day7).await.unwrap();
    let h = HeldSymbols::Unreadable;
    let (snap, w) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(7), h).await;
    let spec = snap.spec("TESTEQ").unwrap();
    assert_eq!(spec.freshness, bazaar_paper::fill::SpecFreshness::ExitOnly);
    assert_eq!(snap.spec("NOPE"), None);
    assert!(w.contains(&SpecWarning::NoUsableSpec(1)), "{w:?}");
    let named = SpecWarning::WatchedNoSpec(vec!["NOPE".to_owned()], 0);
    assert!(w.contains(&named), "{w:?}");
}
