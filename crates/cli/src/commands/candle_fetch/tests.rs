#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::*;
use bazaar_core::ports::{RepoError, UpsertSummary};
use std::future::Future;

fn row(id: u64, symbol: &str, ty: InstrumentType, exchange: Exchange) -> Instrument {
    Instrument {
        instrument_token: id,
        exchange_token: id,
        tradingsymbol: symbol.to_owned(),
        name: "INFOSYS".to_owned(),
        exchange,
        instrument_type: ty,
        segment: "NSE".to_owned(),
        expiry: None,
        strike: None,
        tick_size: rust_decimal::Decimal::new(5, 2),
        lot_size: 1,
    }
}

const ARGS: CandleArgs<'static> = CandleArgs {
    symbol: "INFY",
    interval: "day",
    from: "2026-07-01",
    to: "2026-07-31",
    replace_series: false,
};

#[tokio::test]
async fn candle_master_gives_the_row_a_derivative_stand_in_or_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::compose::open_store(&dir.path().join("t.sqlite"))
        .await
        .unwrap();
    let day = NaiveDate::from_ymd_opt(2026, 8, 3).unwrap();
    let eq = row(1, "INFY", InstrumentType::Equity, Exchange::Nse);
    let mut fut = row(2, "INFY26AUGFUT", InstrumentType::Future, Exchange::Nfo);
    fut.expiry = NaiveDate::from_ymd_opt(2026, 8, 27);
    fut.lot_size = 400;
    fut.name = "INFY".to_owned(); // a derivative's name is its underlying
    store.upsert_instruments(&[eq, fut], day).await.unwrap();
    // Unlisted symbol: no rows, so the plan refuses at the instrument step.
    assert_eq!(candle_master(&store, "NOSUCH").await.unwrap().len(), 0);
    // Listed with derivatives under its name: the row plus one derivative stand-in.
    let rows = candle_master(&store, "INFY").await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[1].instrument_type.is_derivative());
    let plan = plan_candle_run(&rows, &ARGS).unwrap();
    assert_eq!(plan.request.kind, InstrumentKind::CashFno);
}

#[tokio::test]
async fn setup_failure_exits_1_before_any_request_and_names_the_cause() {
    let shipped = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let read = |name: &str| std::fs::read_to_string(shipped.join(name)).unwrap();
    // A placeholder data.toml loads without any [kite] table (a real one must have it).
    let no_kite = "schema_version = 1\nsource = \"test\"\nplaceholder = true\n".to_owned();
    let zero_timeout =
        read("data.toml").replace("connect_timeout_secs = 5", "connect_timeout_secs = 0");
    // (data.toml, calendar.toml, the data dir is a plain file, the text expected)
    let table: [(Option<String>, Option<String>, bool, &str); 6] = [
        (
            None,
            Some(read("calendar.toml")),
            false,
            "data.toml unreadable",
        ),
        (
            Some(read("data.toml")),
            None,
            false,
            "calendar.toml unreadable",
        ),
        (
            Some(no_kite),
            Some(read("calendar.toml")),
            false,
            "has no kite section",
        ),
        (
            Some(zero_timeout),
            Some(read("calendar.toml")),
            false,
            "unreadable",
        ),
        (
            Some(read("data.toml")),
            Some(read("calendar.toml")),
            true,
            "store unavailable",
        ),
        (None, None, true, "data.toml unreadable"), // configs come before the store
    ];
    for (i, (data_toml, cal_toml, data_is_file, want)) in table.iter().enumerate() {
        let (cfg, data, secrets) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        for (name, text) in [("data.toml", data_toml), ("calendar.toml", cal_toml)] {
            if let Some(text) = text {
                std::fs::write(cfg.path().join(name), text).unwrap();
            }
        }
        let data_dir = if *data_is_file {
            let file = data.path().join("f");
            std::fs::write(&file, "x").unwrap();
            file
        } else {
            data.path().to_path_buf()
        };
        let (code, text) = fetch_candles_cmd(cfg.path(), &data_dir, secrets.path(), &ARGS).await;
        assert_eq!(code, 1, "case {i}: {text}");
        assert!(
            text.starts_with("not run: setup failed"),
            "case {i}: {text}"
        );
        assert!(text.contains(want), "case {i}: {text}");
        // A refusal on config never created the store file.
        if !data_is_file {
            assert!(
                !data.path().join(super::super::DB_FILE).exists(),
                "case {i}"
            );
        }
    }
}

struct DeadRepo;
impl InstrumentRepo for DeadRepo {
    fn upsert_instruments(
        &self,
        _: &[Instrument],
        _: NaiveDate,
    ) -> impl Future<Output = Result<UpsertSummary, RepoError>> + Send {
        std::future::ready(Err(RepoError::Unavailable))
    }
    fn get(
        &self,
        _: &Exchange,
        _: &str,
    ) -> impl Future<Output = Result<Option<Instrument>, RepoError>> + Send {
        std::future::ready(Err(RepoError::Unavailable))
    }
    fn next_expiry(
        &self,
        _: &Exchange,
        _: &str,
        _: &InstrumentType,
        _: NaiveDate,
    ) -> impl Future<Output = Result<Option<NaiveDate>, RepoError>> + Send {
        std::future::ready(Err(RepoError::Unavailable))
    }
    fn is_cash_fno(&self, _: &str) -> impl Future<Output = Result<bool, RepoError>> + Send {
        std::future::ready(Err(RepoError::Unavailable))
    }
    fn last_fetched_on(&self) -> impl Future<Output = Result<Option<NaiveDate>, RepoError>> + Send {
        std::future::ready(Err(RepoError::Unavailable))
    }
    fn ping(&self) -> impl Future<Output = Result<(), RepoError>> + Send {
        std::future::ready(Err(RepoError::Unavailable))
    }
}

#[tokio::test]
async fn unreadable_master_is_a_setup_error_and_a_bad_symbol_never_reaches_it() {
    let e = candle_master(&DeadRepo, "INFY").await.unwrap_err();
    assert_eq!(e, CandleSetupError("instrument master unreadable"));
    // A malformed symbol is not looked up at all (the dead repo would fail it).
    for bad in ["", "infy", "A'; DROP TABLE x;--", &"A".repeat(33)] {
        assert!(
            candle_master(&DeadRepo, bad).await.unwrap().is_empty(),
            "{bad}"
        );
    }
}

#[test]
fn flags_parse_into_the_replace_mode_only_with_the_flag() {
    use clap::Parser;
    let base = [
        "bazaar-cli",
        "fetch-candles",
        "--symbol",
        "INFY",
        "--interval",
        "day",
        "--from",
        "2026-07-01",
        "--to",
        "2026-07-31",
    ];
    let mode = |args: &[&str]| match crate::Cli::try_parse_from(args).unwrap().command {
        Some(crate::Command::FetchCandles { replace_series, .. }) => replace_series,
        other => panic!("not fetch-candles: {other:?}"),
    };
    assert!(!mode(&base));
    let with: Vec<&str> = base.iter().copied().chain(["--replace-series"]).collect();
    assert!(mode(&with));
}

#[test]
fn a_fetch_failure_says_earlier_chunks_may_be_stored() {
    let fetch = Err(CandleCmdError::Fetch(CandleFetchError::InvalidRange));
    let text = candle_result_text(&fetch, CandleMode::Append);
    assert!(text.starts_with("stopped at fetch:"), "{text}");
    assert!(text.contains("earlier chunks may be stored"), "{text}");
    let early = Err(CandleCmdError::Login);
    assert!(candle_result_text(&early, CandleMode::Append).starts_with("not run:"));
}
