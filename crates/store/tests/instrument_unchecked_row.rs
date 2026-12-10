//! LIVE slice 9a, AC-94 (SEC8): a row built as a struct literal, skipping `Instrument::new`,
//! cannot get into the store.
#![allow(clippy::unwrap_used, clippy::semicolon_if_nothing_returned)]

use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{InstrumentRepo, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use rust_decimal::Decimal;

fn equity(token: u64, symbol: &str) -> Instrument {
    Instrument {
        instrument_token: token,
        exchange_token: token,
        tradingsymbol: symbol.into(),
        name: "TEST EQUITY".into(),
        exchange: Exchange::Nse,
        instrument_type: InstrumentType::Equity,
        segment: "NSE".into(),
        expiry: None,
        strike: None,
        tick_size: Decimal::new(5, 2),
        lot_size: 1,
    }
}

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2031, 1, d).unwrap()
}

#[tokio::test]
async fn ac94_store_refuses_an_unchecked_row_and_changes_nothing() {
    type Edit = fn(&mut Instrument);
    let cases: [(&str, Edit); 5] = [
        ("tick_size", |r| r.tick_size = Decimal::ZERO),
        ("tick_size", |r| r.tick_size = Decimal::new(-5, 2)),
        ("lot_size", |r| r.lot_size = 0),
        ("expiry", |r| {
            r.expiry = NaiveDate::from_ymd_opt(2031, 1, 29)
        }),
        ("name", |r| r.name = "AB\nCD".into()),
    ];
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(&dir.path().join("i.db")).await.unwrap();
    let old = equity(1, "OLD");
    store
        .upsert_instruments(std::slice::from_ref(&old), day(5))
        .await
        .unwrap();

    for (field, edit) in cases {
        let mut bad = equity(3, "BAD");
        edit(&mut bad);
        // A good row first, so writing a prefix of the batch fails the test.
        let got = store
            .upsert_instruments(&[equity(2, "NEW"), bad], day(6))
            .await;
        assert_eq!(got.unwrap_err(), RepoError::InvalidArgument(field));
        assert_eq!(
            store.get(&Exchange::Nse, "OLD").await.unwrap(),
            Some(old.clone())
        );
        for symbol in ["NEW", "BAD"] {
            assert_eq!(store.get(&Exchange::Nse, symbol).await.unwrap(), None);
        }
        assert_eq!(store.last_fetched_on().await.unwrap(), Some(day(5)));
    }
}
