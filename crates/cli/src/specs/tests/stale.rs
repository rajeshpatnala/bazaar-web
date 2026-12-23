//! AC-97 (slice 9a1): a stale master still loads the last valid stored specs, marked stale; a
//! missing master, or one whose age cannot be judged, loads none.

use bazaar_paper::fill::SpecFreshness;

use super::*;

/// AC-97: the same staleness rule as `check-connections`, but the stored specs still load,
/// marked stale, and the warning still names the category.
#[tokio::test]
async fn ac97_stale_master_loads_the_stored_specs_marked_stale_with_a_stale_warning() {
    let (_d, cfg, store) = setup(&["TESTEQ"]).await;
    let (snap, warnings) = InstrumentSnapshot::load(&store, cfg.path(), &clock(20)).await;
    let s = snap.spec("TESTEQ").unwrap();
    assert_eq!(s.freshness, SpecFreshness::Stale);
    assert_eq!((s.lot_size, s.tick_size), (1, "0.05".parse().unwrap()));
    assert_eq!(s.segment, Segment::Equity);
    assert_eq!(s.kind, InstrumentKind::CashNonFno);
    assert_eq!(snap.len(), 1);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("master stale"), "{warnings:?}");
    let dir = cfg.path().to_str().unwrap();
    assert!(!warnings[0].contains(dir), "no paths: {warnings:?}");
}

/// AC-97: fresh on the day it was fetched; stale from the next trading day (a skipped import).
#[tokio::test]
async fn ac97_fresh_master_specs_are_not_marked_stale() {
    let (_d, cfg, store) = setup(&["TESTEQ"]).await;
    let (snap, warnings) = InstrumentSnapshot::load(&store, cfg.path(), &clock(6)).await;
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(snap.spec("TESTEQ").unwrap().freshness, SpecFreshness::Fresh);
    let (snap, _) = InstrumentSnapshot::load(&store, cfg.path(), &clock(7)).await;
    assert_eq!(snap.spec("TESTEQ").unwrap().freshness, SpecFreshness::Stale);
}

/// The real store with one fault: a damaged row for some symbols, or an unreadable fetch date.
struct Faulty<'a> {
    store: &'a SqliteStore,
    no_fetch_date: bool,
}

impl InstrumentRepo for Faulty<'_> {
    async fn upsert_instruments(
        &self,
        rows: &[Instrument],
        on: chrono::NaiveDate,
    ) -> Result<bazaar_core::ports::UpsertSummary, RepoErr> {
        self.store.upsert_instruments(rows, on).await
    }
    async fn get(&self, ex: &Exchange, s: &str) -> Result<Option<Instrument>, RepoErr> {
        let mut r = Instrument {
            tradingsymbol: s.to_owned(),
            ..row()
        };
        match s {
            "ZEROLOT" => r.lot_size = 0,
            "ZEROTICK" => r.tick_size = Decimal::ZERO,
            "FUTURE" => r.instrument_type = InstrumentType::Future,
            "BSEROW" => r.exchange = Exchange::Bse,
            "EXPIRING" => r.expiry = chrono::NaiveDate::from_ymd_opt(2026, 1, 29),
            _ => return self.store.get(ex, s).await,
        }
        Ok(Some(r))
    }
    /// The rows of `get`, dated the latest import.
    async fn get_dated(
        &self,
        ex: &Exchange,
        s: &str,
    ) -> Result<Option<bazaar_core::ports::InstrumentSnapshot>, RepoErr> {
        let Some(fetched_on) = self.store.last_fetched_on().await? else {
            return Ok(None);
        };
        let row = self.get(ex, s).await?;
        Ok(
            row.map(|instrument| bazaar_core::ports::InstrumentSnapshot {
                fetched_on,
                instrument,
            }),
        )
    }
    async fn next_expiry(
        &self,
        ex: &Exchange,
        u: &str,
        k: &InstrumentType,
        d: chrono::NaiveDate,
    ) -> Result<Option<chrono::NaiveDate>, RepoErr> {
        self.store.next_expiry(ex, u, k, d).await
    }
    async fn is_cash_fno(&self, s: &str) -> Result<bool, RepoErr> {
        self.store.is_cash_fno(s).await
    }
    async fn last_fetched_on(&self) -> Result<Option<chrono::NaiveDate>, RepoErr> {
        if self.no_fetch_date {
            return Err(RepoErr::Unavailable);
        }
        self.store.last_fetched_on().await
    }
    async fn ping(&self) -> Result<(), RepoErr> {
        self.store.ping().await
    }
}

/// AC-97 (C3, L7): the stale mark never revives a row `map_row` rejects.
#[tokio::test]
async fn ac97_stale_row_failing_map_row_gives_no_spec() {
    let bad = ["ZEROLOT", "ZEROTICK", "FUTURE", "BSEROW", "EXPIRING"];
    let mut symbols = bad.to_vec();
    symbols.push("TESTEQ");
    let (_d, cfg, store) = setup(&symbols).await;
    let repo = Faulty {
        store: &store,
        no_fetch_date: false,
    };
    let (snap, w) = InstrumentSnapshot::load(&repo, cfg.path(), &clock(20)).await;
    assert_eq!(snap.spec("TESTEQ").unwrap().freshness, SpecFreshness::Stale);
    for s in bad {
        assert_eq!(snap.spec(s), None, "{s}");
    }
    assert_eq!(snap.len(), 1);
    assert!(w.iter().any(|w| w.contains("master stale")), "{w:?}");
    assert!(
        w.iter().any(|w| w.starts_with("5 watchlist symbol")),
        "{w:?}"
    );
}

/// AC-97: on a stale master a per-symbol read error still refuses that symbol.
#[tokio::test]
async fn ac97_stale_master_with_a_store_read_error_refuses_that_symbol() {
    let (_d, cfg, store) = setup(&["TESTEQ", "BROKEN"]).await;
    let repo = FlakyGet(&store, "BROKEN");
    let (snap, w) = InstrumentSnapshot::load(&repo, cfg.path(), &clock(20)).await;
    assert_eq!(snap.spec("TESTEQ").unwrap().freshness, SpecFreshness::Stale);
    assert_eq!(snap.spec("BROKEN"), None);
    assert!(
        w.iter()
            .any(|w| w.starts_with("instrument store read failed for 1")),
        "{w:?}"
    );
}

/// RISK-317-4, the minimum the finding asks for: a held symbol whose stored row is refused on
/// read does not lose its exit path silently, because the load names it. It gets no spec, so
/// entries stay refused. A fake returns the read error, standing in for the store re-check that
/// refuses such a row. Letting that exit through needs the owner's decision.
#[tokio::test]
async fn exit_of_held_symbol_when_stored_row_refused_on_read() {
    let (_d, cfg, store) = setup(&["TESTEQ", "BROKEN"]).await;
    let repo = FlakyGet(&store, "BROKEN");
    let (snap, w) = InstrumentSnapshot::load(&repo, cfg.path(), &clock(20)).await;
    assert_eq!(snap.spec("BROKEN"), None);
    assert_eq!(snap.spec("TESTEQ").unwrap().freshness, SpecFreshness::Stale);
    assert!(
        w.iter()
            .any(|w| w.starts_with("instrument store read failed") && w.contains("BROKEN")),
        "the warning names the symbol that cannot be exited: {w:?}"
    );
}

/// No specs at all, and one warning that names the master category `cat`.
fn assert_none((snap, w): (InstrumentSnapshot, Vec<String>), cat: Option<&str>) {
    assert!(snap.is_empty(), "{cat:?}");
    assert_eq!(snap.spec("TESTEQ"), None, "{cat:?}");
    assert_eq!(w.len(), 1, "{cat:?}: {w:?}");
    let got = w[0].strip_prefix("instrument specs unavailable: master ");
    match cat {
        Some(cat) => assert_eq!(got, Some(cat), "{w:?}"),
        None => assert!(got.is_some_and(|c| c != "stale"), "{w:?}"),
    }
}

/// AC-97: only "stale" loads specs. A master never fetched, or whose age cannot be judged (fetch
/// date unreadable; calendar out of range, placeholder or missing), loads none, even though the
/// rows are in the store.
#[tokio::test]
async fn no_specs_when_master_missing() {
    let (_d, cfg, store) = setup(&["TESTEQ"]).await;
    let data = tempfile::tempdir().unwrap();
    let never = open_verified(&data.path().join(DB_FILE)).await.unwrap();
    assert_none(
        InstrumentSnapshot::load(&never, cfg.path(), &clock(6)).await,
        Some("empty"),
    );
    let repo = Faulty {
        store: &store,
        no_fetch_date: true,
    };
    // The category is the store's own safe reason.
    assert_none(
        InstrumentSnapshot::load(&repo, cfg.path(), &clock(20)).await,
        None,
    );
    let later = FakeClock::at(Kolkata.with_ymd_and_hms(2040, 1, 20, 10, 0, 0).unwrap());
    assert_none(
        InstrumentSnapshot::load(&store, cfg.path(), &later).await,
        Some("calendar_out_of_range"),
    );
    let cal = cfg.path().join("calendar.toml");
    let text = std::fs::read_to_string(&cal).unwrap();
    // A placeholder file must not claim verification, so the date goes.
    let marked = text.replacen("verified_on = \"2026-01-05\"", "placeholder = true", 1);
    assert_ne!(marked, text, "placeholder edit was a no-op");
    std::fs::write(&cal, marked).unwrap();
    assert_none(
        InstrumentSnapshot::load(&store, cfg.path(), &clock(20)).await,
        Some("calendar_placeholder"),
    );
    std::fs::remove_file(&cal).unwrap();
    assert_none(
        InstrumentSnapshot::load(&store, cfg.path(), &clock(20)).await,
        Some("calendar_unreadable"),
    );
}
