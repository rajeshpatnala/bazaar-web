//! F10 slice 10 / 3a, AC-62 and AC-63 (code-reviewer note on 183c617): an MIS position held since an
//! earlier day in a symbol on no watchlist squares off after a restart through its exit-only spec.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod restore_common;

use bazaar_execution::executor::ExecError;
use bazaar_execution::types::Product;
use bazaar_risk::types::Side;
use restore_common::{Env, MON};
use rust_decimal::Decimal;

#[tokio::test]
async fn restored_off_watchlist_mis_squares_off_on_its_exit_only_spec() {
    let env = Env::new().await;
    env.import_master(&["ABC", "XYZ", "HELD"]).await;
    env.fill(1, MON, true, "HELD", "mis", 5, "100", "10").await;
    let rt = env.start_ok("restart holding an off-watchlist MIS").await;
    let mut desk = env.desk(&rt).await;
    let exit_only = ExecError::InvalidInput("exit-only held symbol");
    let buy = desk.order(Side::Buy, "HELD", Product::Mis, 1, "100").await;
    assert_eq!(buy, Err(exit_only), "the spec is the exit-only one");
    let (driver, _) = env.driver(&rt);
    driver.on_timer().await;
    assert_eq!(rt.paper.working_count(), 1, "square-off queued at once");
    let (rows, cash) = (env.rows().await.0.len(), env.cash().await);
    driver
        .on_tick(&env.next_tick("HELD", "99", 1_000_000))
        .await;
    assert_eq!(rt.paper.position("HELD", Product::Mis), 0);
    let new = env.rows().await.0;
    assert_eq!(new.len(), rows + 2, "one charge and one sell");
    let amounts: Decimal = new[rows..]
        .iter()
        .map(|r| restore_common::d(r.split('|').nth(3).unwrap()))
        .sum();
    assert_eq!(env.cash().await, cash + amounts);
    let zero = Decimal::ZERO;
    assert_eq!(env.pool("HELD", "mis").await, (0, zero, zero));
}
