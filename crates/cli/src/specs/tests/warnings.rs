//! RISK-320-2/3: the typed warnings startup logs, and the date `Fresh` holds on.

use super::*;

/// SEC-320-1: the log fields name the unreadable symbol, never the store error or a path.
#[tokio::test]
async fn log_fields_name_the_symbol_never_the_store_error_or_a_path() {
    let (d, cfg, store) = setup(&["TESTEQ", "BROKEN"]).await;
    let repo = FlakyGet(&store, "BROKEN");
    let (_, w) = InstrumentSnapshot::load_held(&repo, cfg.path(), &clock(6), &[]).await;
    let f = w[0].log_fields();
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(
        (f.category, f.count, f.symbols.as_str()),
        ("store_read_failed", 1, "BROKEN")
    );
    let all = format!("{f:?}").to_lowercase();
    let err = RepoErr::Unavailable.to_string().to_lowercase();
    let paths = [d.path(), cfg.path()].map(|p| p.to_str().unwrap().to_lowercase());
    for bad in [err.as_str(), "unavailable", "/"]
        .into_iter()
        .chain(paths.iter().map(String::as_str))
    {
        assert!(!all.contains(bad), "{bad} in {all}");
    }
    let (_, w) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(20), &[]).await;
    let f = w[0].log_fields();
    assert_eq!(
        (f.category, f.message),
        (
            "master_stale",
            "instrument master stale: entries refused, exits only"
        )
    );
}

/// RISK-320-3: `Fresh` holds only on the date it was judged on.
#[tokio::test]
async fn fresh_holds_only_on_the_checked_date() {
    let (_d, cfg, store) = setup(&["TESTEQ"]).await;
    let (snap, _) = InstrumentSnapshot::load(&store, cfg.path(), &clock(6)).await;
    let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 1, d).unwrap();
    let on = |d| snap.spec_on("TESTEQ", day(d)).map(|s| s.freshness);
    assert_eq!(on(6), Some(SpecFreshness::Fresh));
    assert_eq!(
        (on(7), on(5)),
        (Some(SpecFreshness::Stale), Some(SpecFreshness::Stale))
    );
    assert_eq!(InstrumentSnapshot::empty().spec_on("TESTEQ", day(6)), None);
}
