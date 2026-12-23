//! The gate stamp (AC-115): proof that `run` produced an output while a `GatePolicy` holding a
//! runner-issued `GateEnv` judged every entry. A hash of that env's identity and of the output's
//! content, so an output edited after minting, or one minted under another window's or member's
//! env, no longer matches. Only `run` mints one; there is no constructor and no `Default`.

use std::fmt::{Debug, Write};
use std::hash::{DefaultHasher, Hasher};

use rust_decimal::Decimal;

use super::RunOutput;

/// The stamp itself, private to the engine: the hash, and the slippage multiplier of the spec
/// the engine ran (AC-118), which the hash covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GateStamp(u64, Decimal);

/// Sealed argument of `EntryPolicy::gate_identity`: unnameable outside this crate, so no policy
/// but `GatePolicy` can claim (or forward) an identity.
#[derive(Debug)]
pub struct Seal;

/// Feeds `value`'s `Debug` text to `h`; `None` when formatting fails (callers fail closed).
pub(crate) fn hash_debug(h: &mut DefaultHasher, value: &dyn Debug) -> Option<()> {
    struct Feed<'a>(&'a mut DefaultHasher);
    impl Write for Feed<'_> {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0.write(s.as_bytes());
            Ok(())
        }
    }
    write!(Feed(h), "{value:?}").ok()
}

impl RunOutput {
    /// The stamp of the env `identity` at `multiplier` over every field but the stamp.
    fn stamp_of(&self, identity: u64, multiplier: Decimal) -> Option<GateStamp> {
        let mut h = DefaultHasher::new();
        h.write_u64(identity);
        hash_debug(&mut h, &multiplier)?;
        let content = (
            &self.trades,
            &self.equity,
            self.skipped,
            self.order_cap_skips,
            &self.lot_skips,
            &self.snapshot_dates,
            &self.close_method_changes,
            self.capital,
        );
        hash_debug(&mut h, &content)?;
        Some(GateStamp(h.finish(), multiplier))
    }

    /// Stamps the output with the policy's env identity, if it has one, and the slippage
    /// multiplier of the spec it ran (only `run` calls this).
    pub(super) fn mint(mut self, identity: Option<u64>, multiplier: Decimal) -> Self {
        self.gate = identity.and_then(|id| self.stamp_of(id, multiplier));
        self
    }

    /// The stamped slippage multiplier, only when the engine stamped exactly this content under
    /// the env whose identity is `identity` (an unstamped output, or no identity, is `None`).
    pub(crate) fn stamped_for(&self, identity: Option<u64>) -> Option<Decimal> {
        let GateStamp(_, m) = self.gate?;
        (identity.and_then(|id| self.stamp_of(id, m)) == self.gate).then_some(m)
    }
}

/// Test kit only (`test-util`, other crates' dev-dependencies): hand-built fixtures for the
/// runners' figure tests. Never compiled into a production build.
#[cfg(any(test, feature = "test-util"))]
impl RunOutput {
    /// An unstamped output with these trades and nothing else: every gated runner refuses it.
    #[must_use]
    pub fn hand_built(trades: Vec<crate::types::Trade>, capital: rust_decimal::Decimal) -> Self {
        Self {
            trades,
            equity: Vec::new(),
            skipped: 0,
            order_cap_skips: 0,
            lot_skips: Vec::new(),
            snapshot_dates: Vec::new(),
            close_method_changes: Vec::new(),
            capital,
            gate: None,
        }
    }

    /// This output stamped as the engine would under `env` at multiplier 1 (call it after the
    /// last edit).
    #[must_use]
    pub fn stamped_for_test(self, env: &crate::gate_policy::GateEnv<'_>) -> Self {
        self.stamped_for_test_at(env, Decimal::ONE)
    }

    /// As [`Self::stamped_for_test`], as if the spec ran at slippage `multiplier`.
    #[must_use]
    pub fn stamped_for_test_at(
        self,
        env: &crate::gate_policy::GateEnv<'_>,
        multiplier: Decimal,
    ) -> Self {
        self.mint(env.identity(), multiplier)
    }
}
