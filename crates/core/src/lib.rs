//! Domain types, `Money`, IST `Clock`, `MarketCalendar` and config loading; depends on no internal crate.
//!
//! The module list is frozen by F1 slice 0; later slices fill their own files only.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

/// Read-only getters over the private field `$at` of a checked value; `ref` ones borrow.
macro_rules! getters {
    ($at:tt; ref $($name:ident: $t:ty),* $(,)?) => {
        $( #[must_use] pub fn $name(&self) -> &$t { &self.$at.$name } )*
    };
    ($at:tt; $($name:ident: $t:ty),* $(,)?) => {
        $( #[must_use] pub fn $name(&self) -> $t { self.$at.$name } )*
    };
}

pub mod backtest_run;
pub mod calendar;
pub mod candle;
pub mod clock;
pub mod config;
pub mod dataview;
pub mod decision_replay;
pub mod disclaimer;
pub mod error;
pub mod evidence;
pub mod field;
pub mod instrument;
pub mod mode;
pub mod money;
pub mod ports;
pub mod recommendation;
pub mod secret;
pub mod segment;
#[cfg(feature = "test-util")]
pub mod testutil;
pub mod text_guard;
