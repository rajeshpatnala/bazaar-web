//! F9E slice 15a2 (developer's tests): the assembler does not trust the repo's row order. The
//! earliest row is found by date, not by position, for widening (AC-18) and for the date a
//! refusal names (AC-57).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod backtest_support;

use backtest_support::*;
use bazaar_cli::backtest::{AssembleError, assemble};
use bazaar_core::backtest_run::InstrumentBasis;
use bazaar_core::instrument::{Exchange, InstrumentType};
use bazaar_core::ports::{InstrumentHistoryRepo, InstrumentSnapshot, RepoError};
use chrono::NaiveDate;

/// The fake history's rows, handed back newest first.
struct NewestFirst(FakeHistory);

impl InstrumentHistoryRepo for NewestFirst {
    async fn snapshots_between(
        &self,
        exchange: &Exchange,
        tradingsymbol: &str,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<Vec<InstrumentSnapshot>, RepoError> {
        let mut rows = self
            .0
            .snapshots_between(exchange, tradingsymbol, from, to)
            .await?;
        rows.reverse();
        Ok(rows)
    }
}

async fn run(w: World) -> Result<bazaar_cli::backtest::Assembly, AssembleError> {
    let repo = NewestFirst(w.history);
    assemble(
        &request(&["ABC"]),
        w.config.path(),
        &w.candles,
        &repo,
        &w.clock,
    )
    .await
}

#[tokio::test]
async fn widening_uses_the_earliest_row_whatever_the_repo_order() {
    let days = World::one().days();
    // (rows, the earliest date, its lot): inside the range, and both after `to`.
    let cases = [
        ([(days[3], 5), (days[8], 7)], days[3], 5),
        (
            [(date(2026, 12, 28), 3), (date(2027, 1, 4), 50)],
            date(2026, 12, 28),
            3,
        ),
    ];
    for (rows, earliest, want) in cases {
        let mut w = World::one();
        let rows: Vec<_> = rows.iter().map(|r| (r.0, "EQ", "0.05", r.1)).collect();
        w.rows("ABC", &rows);
        let a = run(w).await.unwrap();
        assert_eq!(a.widened_from("ABC"), Some(earliest));
        assert_eq!(a.instrument_basis(), InstrumentBasis::Approximate);
        let lot = a.history("ABC").unwrap().as_of(from()).unwrap().lot_size;
        assert_eq!(lot, want, "{earliest}");
    }
}

#[tokio::test]
async fn a_non_equity_refusal_names_the_earliest_bad_row_whatever_the_repo_order() {
    let days = World::one().days();
    let mut w = World::one();
    w.rows(
        "ABC",
        &[(days[3], "FUT", "0.05", 1), (days[6], "CE", "0.05", 1)],
    );
    let e = run(w).await.unwrap_err();
    assert!(
        matches!(&e, AssembleError::NonEquity { symbol, on, instrument_type, segment }
            if symbol == "ABC" && *on == days[3]
                && *instrument_type == InstrumentType::Future && segment == "NSE"),
        "{e:?}"
    );
}
