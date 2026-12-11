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

/// AC-119: a held watchlist symbol whose master row could not be read gets no spec (no
/// snapshot fallback) and is named; a held name failing the ledger rule keeps no spec either.
#[tokio::test]
async fn held_symbol_with_a_master_read_error_or_a_bad_name_gets_no_spec() {
    let (_d, cfg, store) = setup(&["TESTEQ"]).await;
    let repo = FlakyGet(&store, "TESTEQ");
    let h = held(&["TESTEQ", "BAD\nNAME"]);
    let (snap, w) = InstrumentSnapshot::load_held(&repo, cfg.path(), &clock(6), h).await;
    assert_eq!((snap.spec("TESTEQ"), snap.spec("BAD\nNAME")), (None, None));
    let named = SpecWarning::HeldNoSpec(vec!["TESTEQ".to_owned()], 1);
    assert!(w.contains(&named), "{w:?}");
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
