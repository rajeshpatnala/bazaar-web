//! The universe a run covered (F9E slice 15a, for slice 14c): [`UniverseSpec`] is what the one
//! `BacktestRunInput` construction site (`Assembly::run_input`) takes, so the universe is never a
//! free string. Members are instrument tokens, ascending and distinct; the hash is SHA-256 of
//! them joined by `,` (AC-62). 14c adds the core record fields and reads them from here.

use bazaar_backtest::provenance::hash_hex;
use bazaar_core::backtest_run::MAX_LABEL_LEN;
use bazaar_core::evidence::UniverseBasis;

use super::AssembleError;

/// Where the member list came from (AC-60).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UniverseSource {
    /// A named `[[watchlist]]`; the record's universe label is the name.
    ConfigNamed {
        /// The watchlist name.
        name: String,
    },
    /// Symbols typed by hand: never evidence (14c refuses `Pass`).
    AdHoc,
}

/// One run's universe: source, member tokens, their hash and the basis. Fields are private and
/// there is no `Default`, so no site can leave one out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UniverseSpec {
    source: UniverseSource,
    label: String,
    members: Vec<u64>,
    sha256: String,
    basis: UniverseBasis,
}

impl UniverseSpec {
    /// `label` is the name for `ConfigNamed` (any other text is refused) and the joined symbols
    /// for `AdHoc`. `members` must be non-empty, ascending and distinct.
    ///
    /// # Errors
    /// `InvalidRequest` naming `universe` (a blank, control-character or over-long label, or a
    /// `ConfigNamed` label that is not its name) or `universe_members` (empty, unsorted or
    /// repeated tokens).
    pub fn new(
        source: UniverseSource,
        label: String,
        members: Vec<u64>,
        basis: UniverseBasis,
    ) -> Result<Self, AssembleError> {
        let bad = |field| AssembleError::InvalidRequest { field };
        let name_ok = match &source {
            UniverseSource::ConfigNamed { name } => *name == label,
            UniverseSource::AdHoc => true,
        };
        if !name_ok
            || label.trim().is_empty()
            || label.len() > MAX_LABEL_LEN
            || label.chars().any(char::is_control)
        {
            return Err(bad("universe"));
        }
        if members.is_empty() || !members.windows(2).all(|w| w[0] < w[1]) {
            return Err(bad("universe_members"));
        }
        let text: Vec<String> = members.iter().map(u64::to_string).collect();
        let sha256 = hash_hex(text.join(",").as_bytes());
        Ok(Self {
            source,
            label,
            members,
            sha256,
            basis,
        })
    }

    /// The record's universe label.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }
    /// Where the members came from.
    #[must_use]
    pub const fn source(&self) -> &UniverseSource {
        &self.source
    }
    /// Instrument tokens, ascending and distinct.
    #[must_use]
    pub fn members(&self) -> &[u64] {
        &self.members
    }
    /// SHA-256 of the tokens joined by `,`, 64 lowercase hex.
    #[must_use]
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    /// Which stock list the members are.
    #[must_use]
    pub const fn basis(&self) -> UniverseBasis {
        self.basis
    }
}

impl super::Assembly {
    /// The spec of `symbols` (every assembled symbol, or the walk-forward's one): `AdHoc` and
    /// `CurrentMembers` until a named watchlist and a point-in-time list exist (AC-64, 15b2).
    /// The label is the symbols joined by `,`, as before.
    pub(super) fn universe_spec(&self, symbols: &[&str]) -> Result<UniverseSpec, AssembleError> {
        let mut members = Vec::new();
        for s in symbols {
            let inputs = self
                .symbols
                .get(*s)
                .ok_or(AssembleError::InvalidRequest { field: "universe" })?;
            members.push(inputs.history.token());
        }
        members.sort_unstable();
        UniverseSpec::new(
            UniverseSource::AdHoc,
            symbols.join(","),
            members,
            UniverseBasis::CurrentMembers,
        )
    }
}
