#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::*;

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
    let (cfg, data, secrets) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    // No data.toml in the config dir: setup refuses (1), not a step code, never 0.
    let (code, text) = fetch_candles_cmd(cfg.path(), data.path(), secrets.path(), &ARGS).await;
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("data.toml unreadable"), "{text}");
    // A data dir that is a file: the store cannot open.
    let file = data.path().join("f");
    std::fs::write(&file, "x").unwrap();
    let (code, text) = fetch_candles_cmd(cfg.path(), &file, secrets.path(), &ARGS).await;
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("store unavailable"), "{text}");
}
