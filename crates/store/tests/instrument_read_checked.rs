//! RISK-317-2 / SEC-317-1: a stored row is rebuilt through `Instrument::new`, so one that breaks
//! a rule (written before the rule, or edited by hand) is refused on read, naming the field.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{InstrumentHistoryRepo, InstrumentRepo, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::AssertSqlSafe;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

/// Keeps the `field` value of each ERROR event, the only place the refused field is named.
#[derive(Clone, Default)]
struct Errors(Arc<Mutex<Vec<String>>>);

#[derive(Default)]
struct FieldValue(String);

impl tracing::field::Visit for FieldValue {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "field" {
            value.clone_into(&mut self.0);
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

impl tracing::Subscriber for Errors {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if *event.metadata().level() == tracing::Level::ERROR {
            let mut value = FieldValue::default();
            event.record(&mut value);
            self.0.lock().unwrap().push(value.0);
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn store_read_refuses_a_stored_row_breaking_validate() {
    let errors = Errors::default();
    let _scope = tracing::subscriber::set_default(errors.clone());
    let day = NaiveDate::from_ymd_opt(2031, 1, 5).unwrap();
    let good = Instrument {
        instrument_token: 1,
        exchange_token: 1,
        tradingsymbol: "ABC".into(),
        name: "TEST EQUITY".into(),
        exchange: Exchange::Nse,
        instrument_type: InstrumentType::Equity,
        segment: "NSE".into(),
        expiry: None,
        strike: None,
        tick_size: Decimal::new(5, 2),
        lot_size: 1,
    };
    for (field, set) in [
        ("tick_size", "tick_size = '0'"),
        ("tick_size", "tick_size = '-0.05'"),
        ("lot_size", "lot_size = 0"),
        ("expiry", "expiry = '2031-01-29'"),
        ("strike", "strike = '100'"),
        ("name", "name = 'AB' || char(10) || 'CD'"),
        ("segment", "segment = 'AB' || char(8238) || 'CD'"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("i.db");
        let store = SqliteStore::open(&path).await.unwrap();
        store
            .upsert_instruments(std::slice::from_ref(&good), day)
            .await
            .unwrap();
        let raw = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&path))
            .await
            .unwrap();
        for table in ["instruments", "instrument_snapshots"] {
            let sql = AssertSqlSafe(format!("UPDATE {table} SET {set}"));
            let done = sqlx::query(sql).execute(&raw).await.unwrap();
            assert_eq!(done.rows_affected(), 1, "{table} {set}");
        }

        let got = store.get(&Exchange::Nse, "ABC").await;
        assert_eq!(got, Err(RepoError::Corrupt), "{set}");
        let named: Vec<String> = errors.0.lock().unwrap().drain(..).collect();
        assert_eq!(named, [field], "{set}");

        let history = store.snapshots_between(&Exchange::Nse, "ABC", day, day);
        assert_eq!(
            history.await.map(|_| ()),
            Err(RepoError::CorruptSnapshot(day)),
            "{set}"
        );
        errors.0.lock().unwrap().clear();
    }
}
