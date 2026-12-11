//! RISK-320-1, AC-119: held symbols load exit-only, past the watchlist limits.

use super::*;

fn held(symbols: &[&str]) -> HeldSymbols {
    HeldSymbols::Read(symbols.iter().map(|s| (*s).to_owned()).collect())
}

fn freshness(snap: &InstrumentSnapshot, symbol: &str) -> Option<SpecFreshness> {
    snap.spec(symbol).map(|s| s.freshness)
}

#[tokio::test]
async fn held_symbols_load_when_watchlists_unreadable() {
    let (_d, cfg, store) = setup(&["TESTEQ"]).await;
    std::fs::remove_file(cfg.path().join("watchlists.toml")).unwrap();
    let h = held(&["TESTEQ"]);
    let (snap, w) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(6), h).await;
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
    let (snap, w) = InstrumentSnapshot::load_held(&store, cfg.path(), &clock(6), h).await;
    assert_eq!(freshness(&snap, "TESTEQ"), Some(SpecFreshness::ExitOnly));
    assert_eq!(
        (snap.len(), w),
        (1, vec![SpecWarning::TooManyWatchlistSymbols])
    );
}
