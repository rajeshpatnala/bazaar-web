//! LIVE slice 10b2 acceptance tests (AC-508): the overlap check on resume (the whole-series
//! replace is AC-516, slice 10b2b). Same fakes as the parent module (the fake Kite always answers
//! 100.5 / 102.0 / 99.5 / 101.05 for every bar).
//!
//! Names assumed (not in the criteria): `CandleFetchError::BasisMismatch { date: NaiveDate,
//! stored_close: Decimal, fetched_close: Decimal }` (the refusal, naming the date and both
//! closes).

use super::*;

/// A rewrite of one stored bar's open, high, low and close.
type Change = fn(&Candle) -> [Decimal; 4];

/// Every field of a stored row: symbol, interval, adjusted flag, close time, OHLC, volume.
type StoredRow = (String, Interval, bool, DateTime<Tz>, [Decimal; 4], u64);

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

impl Rig {
    /// Rewrites stored bars in place with `f`, as if Kite had adjusted its history since.
    fn rewrite(&self, f: impl Fn(&Candle) -> [Decimal; 4]) {
        let mut rows = self.store.rows.lock().unwrap();
        for c in rows.values_mut() {
            *c = Candle::new(c.close_time(), c.interval(), f(c), c.volume(), c.adjusted()).unwrap();
        }
    }

    fn stored(&self) -> Vec<Candle> {
        self.store.candles()
    }
}

fn mismatch(result: Result<CandleReport, CandleFetchError>) -> (NaiveDate, Decimal, Decimal) {
    match result {
        Err(CandleFetchError::BasisMismatch {
            date,
            stored_close,
            fetched_close,
        }) => (date, stored_close, fetched_close),
        other => panic!("expected BasisMismatch, got {other:?}"),
    }
}

/// Three bars stored (3 to 5 Aug), then the same bars rewritten with one field changed.
async fn seeded_with(f: impl Fn(&Candle) -> [Decimal; 4]) -> Rig {
    let rig = rig().await;
    rig.fetch(&daily(day(8, 3), day(8, 5))).await.unwrap();
    assert_eq!(rig.stored().len(), 3);
    rig.rewrite(f);
    rig
}

fn same(c: &Candle) -> [Decimal; 4] {
    [c.open(), c.high(), c.low(), c.close()]
}

// ---------------------------------------------------------------- overlap check

#[tokio::test]
async fn resume_after_corporate_action_never_mixes_bases() {
    // Each of open, high, low and close differing alone is a mismatch.
    let changes: [(&str, Change); 4] = [
        ("open", |c| [dec("100.60"), c.high(), c.low(), c.close()]),
        ("high", |c| [c.open(), dec("102.50"), c.low(), c.close()]),
        ("low", |c| [c.open(), c.high(), dec("99.00"), c.close()]),
        ("close", |c| [c.open(), c.high(), c.low(), dec("101.00")]),
    ];
    for (field, change) in changes {
        let rig = seeded_with(change).await;
        let before = rig.stored();
        let writes = rig.store.write_count();

        let result = rig.fetch(&daily(day(8, 3), day(8, 14))).await;
        let (date, stored_close, fetched_close) = mismatch(result);
        // The last stored bar is the one checked, and both closes are named.
        assert_eq!(date, day(8, 5), "{field}");
        assert_eq!(stored_close, before[2].close(), "{field}");
        assert_eq!(fetched_close, dec("101.05"), "{field}");
        // Nothing written for it, rows untouched.
        assert_eq!(rig.store.write_count(), writes, "{field}: no write");
        assert_eq!(rig.stored(), before, "{field}");
    }
}

#[tokio::test]
async fn resume_with_an_identical_last_bar_goes_on() {
    let rig = seeded_with(same).await;
    let report = rig.fetch(&daily(day(8, 3), day(8, 14))).await.unwrap();
    assert_eq!(report.gaps, Vec::new());
    assert_eq!(rig.store.closes(), daily_closes(SHORT, day(8, 3), day(8, 14)));
}

#[tokio::test]
async fn resume_checks_only_the_last_bar_and_a_first_run_has_nothing_to_check() {
    // Nothing stored: no overlap bar, the run just stores.
    let rig = rig().await;
    rig.fetch(&daily(day(8, 3), day(8, 5))).await.unwrap();
    assert_eq!(rig.stored().len(), 3);
    // Only the last stored bar is compared, so a differing older bar does not refuse the run.
    let rig = seeded_with(same).await;
    {
        let mut rows = rig.store.rows.lock().unwrap();
        let first = rows.values_mut().next().unwrap();
        *first = Candle::new(
            first.close_time(),
            first.interval(),
            [dec("90.10"), dec("91.00"), dec("90.00"), dec("90.50")],
            first.volume(),
            first.adjusted(),
        )
        .unwrap();
    }
    rig.fetch(&daily(day(8, 3), day(8, 14))).await.unwrap();
}

#[tokio::test]
async fn resume_mismatch_refuses_that_symbol_and_goes_on_with_the_next() {
    let rig = seeded_with(|c| [c.open(), c.high(), c.low(), dec("101.00")]).await;
    let refused = rig.fetch(&daily(day(8, 3), day(8, 14))).await;
    mismatch(refused);
    // The same store and client carry on with another symbol: it is not poisoned.
    let mut other = daily(day(8, 3), day(8, 14));
    other.symbol = "OTHERSYM".to_owned();
    let report = rig.fetch(&other).await.unwrap();
    assert_eq!(report.gaps, Vec::new());
    let other_rows = rig
        .store
        .rows
        .lock()
        .unwrap()
        .keys()
        .filter(|k| k.0 == "OTHERSYM")
        .count();
    assert_eq!(other_rows, daily_closes(SHORT, day(8, 3), day(8, 14)).len());
}

#[tokio::test]
async fn resume_mismatch_error_carries_no_reply_text() {
    let rig = seeded_with(|c| [c.open(), c.high(), c.low(), dec("101.00")]).await;
    let text = format!("{:?} {}", rig.fetch(&daily(day(8, 3), day(8, 14))).await, {
        match rig.fetch(&daily(day(8, 3), day(8, 14))).await {
            Err(e) => e.to_string(),
            Ok(_) => String::new(),
        }
    });
    assert!(!text.contains(API_KEY) && !text.contains(ACCESS), "{text}");
}

// ---------------------------------------------------------------- reviewers' additions

/// Every field of every stored row, so a changed volume or flag shows too.
fn all_fields(rig: &Rig) -> Vec<StoredRow> {
    let rows = rig.store.rows.lock().unwrap();
    rows.iter()
        .map(|(k, c)| {
            (
                k.0.clone(),
                c.interval(),
                c.adjusted(),
                c.close_time(),
                [c.open(), c.high(), c.low(), c.close()],
                c.volume(),
            )
        })
        .collect()
}

fn old_basis(c: &Candle) -> [Decimal; 4] {
    [c.open(), c.high(), c.low(), dec("101.00")]
}

#[tokio::test]
async fn resume_overlap_fetch_failing_writes_nothing_and_is_not_a_match() {
    let rig = seeded_with(old_basis).await;
    let before = all_fields(&rig);
    let writes = rig.store.write_count();
    rig.fault(0, Fault::Reply(ResponseTemplate::new(500)));
    let result = rig.fetch(&daily(day(8, 3), day(8, 14))).await;
    // Not Ok (a failed check is never a match) and not a BasisMismatch (nothing was compared).
    assert!(
        matches!(result, Err(ref e) if !matches!(e, CandleFetchError::BasisMismatch { .. })),
        "{result:?}"
    );
    assert_eq!(rig.store.write_count(), writes);
    assert_eq!(all_fields(&rig), before);
    // The next symbol still goes on.
    rig.heal();
    let mut other = daily(day(8, 3), day(8, 14));
    other.symbol = "OTHERSYM".to_owned();
    rig.fetch(&other).await.unwrap();
}

#[tokio::test]
async fn resume_mismatch_does_exactly_one_overlap_fetch_and_repeats_the_refusal() {
    let rig = seeded_with(old_basis).await;
    let sent = rig.requests().await.len();
    let first = mismatch(rig.fetch(&daily(day(8, 3), day(8, 14))).await);
    assert_eq!(rig.requests().await.len(), sent + 1, "one overlap fetch, no chunk fetches");
    let second = mismatch(rig.fetch(&daily(day(8, 3), day(8, 14))).await);
    assert_eq!(first, second);
    assert_eq!(rig.requests().await.len(), sent + 2);
}

