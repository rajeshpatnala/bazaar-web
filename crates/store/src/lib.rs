//! SQLite and Parquet/DuckDB repositories implementing the `core` ports.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod anchor;
#[cfg(test)]
mod anchor_tests;
mod approvals;
mod audit;
#[cfg(test)]
mod audit_tests;
mod backtest_runs;
mod candles;
mod decision_replays;
mod duck;
mod killswitch;
mod ledger;
mod ledger_block;
mod orders;
mod parquet;
mod port_impls;
mod recommendation_snapshots;
#[cfg(test)]
mod session_events_tests;
#[cfg(test)]
#[path = "tests/session_events.rs"]
mod session_line_count_tests;
mod sqlite;

pub use anchor::{AdoptReport, AnchorFault, AnchorStatus};
pub use approvals::{ApprovalDecision, ApprovalRow};
pub use duck::DuckStore;
pub use killswitch::KillSwitchRow;
pub use ledger::AllSessions;
pub use orders::{OrderEvent, OrderRow, OrderTransition};
pub use parquet::ParquetStore;
pub use recommendation_snapshots::SqliteRecommendationSnapshotRepo;
pub use sqlite::SqliteStore;
