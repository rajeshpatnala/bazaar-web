//! RISK-320-1/2/3: held symbols, the typed warnings startup logs, and the date `Fresh` holds on.

use super::*;

fn held(symbols: &[&str]) -> Vec<String> {
    symbols.iter().map(|s| (*s).to_owned()).collect()
}

fn freshness(snap: &InstrumentSnapshot, symbol: &str) -> Option<SpecFreshness> {
    snap.spec(symbol).map(|s| s.freshness)
}

#[tokio::test]
async fn held_symbol_off_watchlist_loads_exit_only() {
    let (_d, cfg, store) = setup(&["NOPE"]).await;
    let h = held(&["TESTEQ", "TESTGB", "TESTU25JANFUT"]);
    let (snap, w) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(6), &h).await;
    let s = snap.spec("TESTEQ").unwrap();
    assert_eq!((s.freshness, s.lot_size), (SpecFreshness::ExitOnly, 1));
    assert_eq!(s.tick_size, "0.05".parse::<Decimal>().unwrap());
    // The same row checks: a held non-equity or derivative still has no spec.
    assert_eq!((snap.len(), freshness(&snap, "TESTGB")), (1, None));
    assert_eq!(w, [SpecWarning::NoUsableSpec(3)]);
    // On a stale master it stays exit-only, named as stale.
    let (snap, _) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(20), &h).await;
    assert_eq!(freshness(&snap, "TESTEQ"), Some(SpecFreshness::Stale));
    // Held and on a watchlist: an ordinary spec.
    write_watchlist(&cfg, &["TESTEQ"]);
    let (snap, w) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(6), &h).await;
    assert_eq!(freshness(&snap, "TESTEQ"), Some(SpecFreshness::Fresh));
    assert_eq!(w, [SpecWarning::NoUsableSpec(2)]);
}

#[tokio::test]
async fn held_symbols_load_when_watchlists_unreadable() {
    let (_d, cfg, store) = setup(&["TESTEQ"]).await;
    std::fs::remove_file(cfg.path().join("watchlists.toml")).unwrap();
    let h = held(&["TESTEQ"]);
    let (snap, w) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(6), &h).await;
    assert_eq!(freshness(&snap, "TESTEQ"), Some(SpecFreshness::ExitOnly));
    assert_eq!(
        (snap.len(), w),
        (1, vec![SpecWarning::WatchlistsUnreadable])
    );
}

#[tokio::test]
async fn held_symbols_load_beyond_max_specs() {
    let (_d, cfg, store) = setup(&[]).await;
    let list = |r: std::ops::Range<usize>| -> String {
        r.map(|i| format!("\"S{i}\"")).collect::<Vec<_>>().join(",")
    };
    std::fs::write(
        cfg.path().join("watchlists.toml"),
        format!(
            "schema_version = 1\nverified_on = \"2026-01-05\"\nsource = \"t\"\n[[watchlist]]\nname = \"a\"\nsymbols = [\"TESTEQ\",{}]\n[[watchlist]]\nname = \"b\"\nsymbols = [{}]\n",
            list(0..MAX_SPECS / 2),
            list(MAX_SPECS / 2..MAX_SPECS)
        ),
    )
    .unwrap();
    let h = held(&["TESTEQ"]);
    let (snap, w) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(6), &h).await;
    assert_eq!(freshness(&snap, "TESTEQ"), Some(SpecFreshness::ExitOnly));
    assert_eq!(
        (snap.len(), w),
        (1, vec![SpecWarning::TooManyWatchlistSymbols])
    );
    // Held symbols have their own limit: over it, none of them loads.
    write_watchlist(&cfg, &[]);
    let many: Vec<String> = (0..MAX_HELD).map(|i| format!("H{i}")).chain(h).collect();
    let (snap, w) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(6), &many).await;
    assert_eq!((snap.len(), w), (0, vec![SpecWarning::TooManyHeldSymbols]));
}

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
