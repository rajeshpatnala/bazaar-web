#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::*;
use bazaar_core::ports::{RepoError, UpsertSummary};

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
    use crate::compose::open_store as open_verified; // test-only: no running server here
    let dir = tempfile::tempdir().unwrap();
    let store = open_verified(&dir.path().join("t.sqlite")).await.unwrap();
    let day = NaiveDate::from_ymd_opt(2026, 8, 3).unwrap();
    let eq = row(1, "INFY", InstrumentType::Equity, Exchange::Nse);
    let mut fut = row(2, "INFY26AUGFUT", InstrumentType::Future, Exchange::Nfo);
    fut.expiry = NaiveDate::from_ymd_opt(2026, 8, 27);
    fut.lot_size = 400;
    fut.name = "INFY".to_owned(); // a derivative's name is its underlying
    store.upsert_instruments(&[eq, fut], day).await.unwrap();
    assert_eq!(candle_master(&store, "NOSUCH").await.unwrap().len(), 0);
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
    let no_kite = "schema_version = 1\nsource = \"test\"\nplaceholder = true\n".to_owned();
    let table: [(Option<String>, Option<String>, bool, &str); 4] = [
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
            Some(read("data.toml")),
            Some(read("calendar.toml")),
            true,
            "data_dir_lock_unavailable",
        ),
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
            text.starts_with("not run: setup failed")
                || (*data_is_file && text.starts_with("not run: data_dir_lock_unavailable")),
            "case {i}: {text}"
        );
        assert!(text.contains(want), "case {i}: {text}");
        if !data_is_file {
            assert!(
                !data.path().join(super::super::DB_FILE).exists(),
                "case {i}"
            );
        }
    }
}

struct DeadRepo;
macro_rules! dead_fns {
    ($($name:ident($($arg:ty),*) -> $ret:ty;)*) => {$(
        fn $name(&self, $(_: $arg),*) -> impl std::future::Future<Output = Result<$ret, RepoError>> + Send {
            std::future::ready(Err(RepoError::Unavailable))
        }
    )*};
}
impl InstrumentRepo for DeadRepo {
    dead_fns! {
        upsert_instruments(&[Instrument], NaiveDate) -> UpsertSummary;
        get(&Exchange, &str) -> Option<Instrument>;
        next_expiry(&Exchange, &str, &InstrumentType, NaiveDate) -> Option<NaiveDate>;
        is_cash_fno(&str) -> bool;
        last_fetched_on() -> Option<NaiveDate>;
        ping() -> ();
    }
}

#[tokio::test]
async fn unreadable_master_is_a_setup_error_and_a_bad_symbol_never_reaches_it() {
    let e = candle_master(&DeadRepo, "INFY").await.unwrap_err();
    assert_eq!(e, CandleSetupError("instrument master unreadable"));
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
    let base =
        "bazaar-cli fetch-candles --symbol INFY --interval day --from 2026-07-01 --to 2026-07-31";
    let mode = |line: String| match crate::Cli::try_parse_from(line.split(' ')).unwrap().command {
        Some(crate::Command::FetchCandles { replace_series, .. }) => replace_series,
        other => panic!("not fetch-candles: {other:?}"),
    };
    assert!(!mode(base.to_owned()));
    assert!(mode(format!("{base} --replace-series")));
}

#[test]
fn a_fetch_failure_says_earlier_chunks_may_be_stored() {
    let fetch = Err(CandleCmdError::Fetch(CandleFetchError::InvalidRange));
    let text = candle_result_text(&fetch, CandleMode::Append);
    assert!(text.starts_with("stopped at fetch:") && text.contains("earlier chunks may be stored"));
}
