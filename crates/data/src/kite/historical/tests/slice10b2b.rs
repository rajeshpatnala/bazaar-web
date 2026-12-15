//! LIVE slice 10b2b acceptance tests (AC-516): `kite::replace_series`, the one way out of a
//! `BasisMismatch`. Same fakes as the parent module (the fake Kite always answers
//! 100.5 / 102.0 / 99.5 / 101.05 for every bar).
//!
//! Names assumed (not in the criteria): `replace_series` takes the same arguments as
//! `fetch_candles` and returns `Result<_, CandleFetchError>`; `CandleSink::replace_candles(&self,
//! range: &CandleRange, candles: &[Candle]) -> Result<u64, RepoError>` (the range names symbol,
//! interval, flag and window; an empty batch is `RepoError::Conflict`). The error variant of a
//! short or empty re-fetch is not named by the criteria: those cases assert "an error that is
//! not a `BasisMismatch` and carries no secret" until the developer names it in the list.

use super::*;
use crate::kite::replace_series;

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

type StoredRow = (String, Interval, bool, DateTime<Tz>, [Decimal; 4], u64);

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

impl Rig {
    async fn replace(&self, req: &CandleRequest) -> Result<(), CandleFetchError> {
        let client = KiteClient::build(&self.config, Scheme::LoopbackHttp).unwrap();
        let api_key = Secret::new(API_KEY.to_owned());
        let access_token = Secret::new(ACCESS.to_owned());
        let credentials = KiteCredentials {
            api_key: &api_key,
            access_token: &access_token,
        };
        let cal = calendar(self.kite.hours);
        tokio::time::timeout(
            Duration::from_secs(30),
            replace_series(
                &client,
                &self.config,
                credentials,
                &cal,
                &self.kite.clock,
                &self.store,
                req,
            ),
        )
        .await
        .expect("a replace ends")
        .map(|_| ())
    }

    fn put(&self, symbol: &str, c: Candle) {
        self.store.rows.lock().unwrap().insert(
            (
                symbol.to_owned(),
                c.interval(),
                c.adjusted(),
                c.close_time(),
            ),
            c,
        );
    }
}

/// A stored bar on the old price basis (close 101.00, volume 7).
fn old_bar(close: DateTime<Tz>, interval: Interval, adjusted: bool) -> Candle {
    Candle::new(
        close,
        interval,
        [dec("100.60"), dec("102.50"), dec("99.00"), dec("101.00")],
        7,
        adjusted,
    )
    .unwrap()
}

fn request_range() -> CandleRequest {
    daily(day(8, 3), day(8, 14))
}

/// Daily bars for 3 to 14 Aug on the old basis, plus bystanders that must never change:
/// other symbol, other interval, other adjusted flag (two rows each), a stale in-range row
/// the new Kite no longer has (a Saturday close), and nothing outside the range (that is refused).
async fn seeded() -> Rig {
    let rig = rig().await;
    let flag = rig.config.historical_adjusted;
    for close in daily_closes(SHORT, day(8, 3), day(8, 14)) {
        rig.put(SYMBOL, old_bar(close, Interval::Day, flag));
    }
    for d in [day(8, 3), day(8, 4)] {
        let close = daily_closes(SHORT, d, d)[0];
        rig.put("OTHERSYM", old_bar(close, Interval::Day, flag));
        rig.put(SYMBOL, old_bar(close, Interval::Min15, flag));
        rig.put(SYMBOL, old_bar(close, Interval::Day, !flag));
    }
    // In range but not a trading day: stale, must go with the swap.
    rig.put(
        SYMBOL,
        old_bar(ist(day(8, 8), 14, 0, 0), Interval::Day, flag),
    );
    rig
}

fn series(rig: &Rig) -> Vec<StoredRow> {
    let flag = rig.config.historical_adjusted;
    all_fields(rig)
        .into_iter()
        .filter(|r| r.0 == SYMBOL && r.1 == Interval::Day && r.2 == flag)
        .collect()
}

fn bystanders(rows: Vec<StoredRow>, flag: bool) -> Vec<StoredRow> {
    rows.into_iter()
        .filter(|r| !(r.0 == SYMBOL && r.1 == Interval::Day && r.2 == flag))
        .collect()
}

#[tokio::test]
async fn replace_series_after_corporate_action_is_one_basis() {
    let rig = seeded().await;
    let flag = rig.config.historical_adjusted;
    let before = all_fields(&rig);
    // The resume path refuses first (the stored last bar is on the old basis).
    assert!(matches!(
        rig.fetch(&request_range()).await,
        Err(CandleFetchError::BasisMismatch { .. })
    ));

    rig.replace(&request_range()).await.unwrap();

    let after = series(&rig);
    let in_range = daily_closes(SHORT, day(8, 3), day(8, 14));
    // Every bar of the range is on the new basis, the stale Saturday row is gone, and no
    // old-basis row is left anywhere in the series.
    let new: Vec<_> = after
        .iter()
        .filter(|r| r.3 >= in_range[0] && r.3 <= *in_range.last().unwrap())
        .collect();
    assert_eq!(new.len(), in_range.len(), "{new:?}");
    for r in &new {
        assert_eq!(
            r.4,
            [dec("100.5"), dec("102.0"), dec("99.5"), dec("101.05")]
        );
        assert!(
            in_range.contains(&r.3),
            "stale in-range row survived: {r:?}"
        );
    }
    let outside: Vec<_> = after.iter().filter(|r| !in_range.contains(&r.3)).collect();
    assert_eq!(outside.len(), 0, "an old-basis row is left: {outside:?}");
    // Other symbols, intervals and flags: identical rows.
    assert_eq!(bystanders(all_fields(&rig), flag), bystanders(before, flag));
    // And the next resume goes on (one basis now).
    rig.fetch(&request_range()).await.unwrap();
}

#[tokio::test]
async fn replace_series_failure_leaves_every_old_row_and_field_as_it_was() {
    type Setup = fn(&Rig);
    let high_below_low = json!(["2026-08-12T00:00:00+0530", 100.0, 99.0, 101.0, 100.0, 10]);
    let cases: Vec<(&str, Setup, u8)> = vec![
        (
            "short re-fetch",
            |r| r.withhold_days(day(8, 10), day(8, 10)),
            0,
        ),
        (
            "empty re-fetch",
            |r| r.withhold_days(day(8, 3), day(8, 14)),
            0,
        ),
        (
            "failed re-fetch",
            |r| {
                r.fault(1, Fault::Reply(ResponseTemplate::new(500)));
            },
            1,
        ),
        (
            "failed swap",
            |r| *r.store.fail_replace.lock().unwrap() = true,
            2,
        ),
    ];
    for (name, setup, want) in cases {
        let mut rig = seeded().await;
        rig.config.max_retries = 0;
        let before = all_fields(&rig);
        setup(&rig);
        let result = rig.replace(&request_range()).await;
        let err = result.expect_err(name);
        let ok = matches!(
            (&err, want),
            (
                CandleFetchError::Chunk {
                    cause: ChunkCause::BadResponse(_),
                    ..
                },
                0,
            ) | (
                CandleFetchError::Chunk {
                    cause: ChunkCause::Kite(_),
                    ..
                },
                1,
            ) | (
                CandleFetchError::Chunk {
                    cause: ChunkCause::Store(_),
                    ..
                },
                2,
            )
        );
        assert!(ok, "{name}: wrong variant: {err:?}");
        assert_eq!(all_fields(&rig), before, "{name}: every row and field");
        let text = format!("{err} {err:?}");
        assert!(
            !text.contains(API_KEY) && !text.contains(ACCESS),
            "{name}: {text}"
        );
    }
    // An invalid bar (high below low) in the re-fetch names the bad-response rule.
    let mut rig = seeded().await;
    rig.config.max_retries = 0;
    let before = all_fields(&rig);
    rig.fault(1, Fault::Row(high_below_low));
    match rig.replace(&request_range()).await {
        Err(CandleFetchError::Chunk {
            cause: ChunkCause::BadResponse(_),
            ..
        }) => {}
        other => panic!("expected Chunk/BadResponse, got {other:?}"),
    }
    assert_eq!(all_fields(&rig), before, "invalid bar: every row and field");
}

#[tokio::test]
async fn replace_series_failed_http_refetch_names_the_kite_chunk_cause() {
    let mut rig = seeded().await;
    rig.config.max_retries = 0;
    rig.fault(0, Fault::Reply(ResponseTemplate::new(500)));
    assert!(matches!(
        rig.replace(&request_range()).await,
        Err(CandleFetchError::Chunk {
            cause: ChunkCause::Kite(_),
            ..
        })
    ));
    assert_eq!(rig.store.replaces.lock().unwrap().len(), 0, "no swap tried");
}

#[tokio::test]
async fn replace_series_swaps_once_with_the_whole_range_in_one_call() {
    let rig = seeded().await;
    rig.replace(&request_range()).await.unwrap();
    {
        let calls = rig.store.replaces.lock().unwrap();
        assert_eq!(calls.len(), 1, "one transaction, not one per chunk");
        let (range, batch) = &calls[0];
        assert_eq!(range.symbol, SYMBOL);
        assert_eq!(range.interval, Interval::Day);
        assert_eq!(range.adjusted, rig.config.historical_adjusted);
        assert_eq!(
            batch.len(),
            daily_closes(SHORT, day(8, 3), day(8, 14)).len()
        );
    }
    // Chunked fetch (span 7 days) still ends in one swap.
    assert!(rig.windows_len_ge(2).await);
}

impl Rig {
    async fn windows_len_ge(&self, n: usize) -> bool {
        self.windows().await.len() >= n
    }
}

#[tokio::test]
async fn replace_series_no_fetch_resume_or_retry_calls_the_swap() {
    // A mismatch run, a clean run, a failed chunk with retries: zero swaps each time.
    let mut rig = seeded().await;
    assert!(matches!(
        rig.fetch(&request_range()).await,
        Err(CandleFetchError::BasisMismatch { .. })
    ));
    rig.config.max_retries = 2;
    rig.fault(1, Fault::Reply(ResponseTemplate::new(500)));
    assert!(rig.fetch(&request_range()).await.is_err());
    rig.heal();
    let clean = rig_with_nothing().await;
    clean.fetch(&request_range()).await.unwrap();
    assert_eq!(rig.store.replaces.lock().unwrap().len(), 0);
    assert_eq!(clean.store.replaces.lock().unwrap().len(), 0);
}

async fn rig_with_nothing() -> Rig {
    rig().await
}

#[test]
fn replace_series_is_called_only_from_its_own_entry_point_source_scan() {
    // Library code (not tests): exactly one `replace_candles(` call, inside `replace_series`.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../");
    let mut calls = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                if !["target", "tests", ".git", "node_modules"].contains(&name.as_str()) {
                    stack.push(p);
                }
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                for (i, l) in text.lines().enumerate() {
                    if l.contains("replace_candles(")
                        && !l.contains("fn replace_candles(")
                        && !l.trim_start().starts_with("//")
                    {
                        calls.push((p.clone(), i, text.clone()));
                    }
                }
            }
        }
    }
    assert_eq!(calls.len(), 1, "one library call site, got {}", calls.len());
    let (path, line, text) = &calls[0];
    assert!(path.ends_with("kite/historical.rs"), "{path:?}");
    let head = text
        .lines()
        .collect::<Vec<_>>()
        .into_iter()
        .take(*line)
        .rposition(|l| {
            l.starts_with("pub async fn ")
                || l.starts_with("async fn ")
                || l.starts_with("fn ")
                || l.starts_with("pub fn ")
        })
        .expect("inside a function");
    assert!(
        text.lines()
            .nth(head)
            .unwrap()
            .contains("fn replace_series"),
        "the swap is called from {:?}",
        text.lines().nth(head)
    );
}

#[tokio::test]
async fn replace_candles_default_refuses_with_a_named_error() {
    struct Plain;
    impl CandleSink for Plain {
        async fn write_candles(&self, _: &str, _: &[Candle]) -> Result<u64, RepoError> {
            Ok(0)
        }
    }
    let range = CandleRange::new(
        SYMBOL,
        Interval::Day,
        ist(day(8, 3), 0, 0, 0),
        ist(day(8, 14), 23, 0, 0),
        true,
    );
    let one = old_bar(ist(day(8, 4), 14, 0, 0), Interval::Day, true);
    let err = Plain.replace_candles(&range, &[one]).await.unwrap_err();
    // The refusal is "this store cannot swap", not a generic failure that a caller may retry.
    assert!(
        !matches!(err, RepoError::Other | RepoError::Corrupt),
        "{err:?}"
    );
}

#[tokio::test]
async fn replace_series_refusal_and_success_carry_no_secret() {
    let rig = seeded().await;
    rig.withhold_days(day(8, 3), day(8, 14));
    let err = rig.replace(&request_range()).await.unwrap_err();
    let text = format!("{err} {err:?}");
    for secret in [API_KEY, ACCESS] {
        assert!(!text.contains(secret), "{text}");
    }
    assert!(!text.to_lowercase().contains("authorization"), "{text}");
    // No request line or header was copied into it either.
    assert!(!text.contains("token "), "{text}");
}

#[tokio::test]
async fn replace_series_refuses_or_widens_when_old_basis_rows_lie_outside_the_range() {
    let flag = {
        let rig = seeded().await;
        rig.config.historical_adjusted
    };
    for (d, h) in [(day(8, 2), 14), (day(8, 20), 14)] {
        let rig = seeded().await;
        rig.put(SYMBOL, old_bar(ist(d, h, 0, 0), Interval::Day, flag));
        let before = all_fields(&rig);
        let err = rig.replace(&request_range()).await.expect_err("refused");
        assert!(
            matches!(
                err,
                CandleFetchError::Chunk {
                    cause: ChunkCause::BadResponse(_),
                    ..
                }
            ),
            "{err:?}"
        );
        assert_eq!(all_fields(&rig), before, "{d}: nothing changed");
        assert_eq!(rig.store.replaces.lock().unwrap().len(), 0, "no swap tried");
    }
}
