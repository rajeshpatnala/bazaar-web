//! SQLite impl of the core `RecommendationSnapshotRepo` (LIVE slice 1): an append-only table keyed
//! by idea id. `put` is insert-or-compare inside one `BEGIN IMMEDIATE` transaction: a new id is
//! stored, the identical stored form is `AlreadyStored`, other content is `Conflict` and the first
//! row stays. `get` is one row by primary key and goes through `RecommendationSnapshot::from_stored`,
//! so an unreadable row is `Corrupt`, never `None` or a default. The repo stores and returns the
//! idea as given; it works out no figure. Every call is bounded by `IO_TIMEOUT` (`Unavailable`).

use std::future::Future;
use std::str::FromStr;
use std::time::Duration;

use bazaar_core::backtest_run::{CostBasis, RunId};
use bazaar_core::decision_replay::PutOutcome;
use bazaar_core::evidence::{RunEvidence, RunEvidenceInput, UniverseBasis};
use bazaar_core::ports::RepoError;
use bazaar_core::recommendation::{
    Field, IdeaId, RecommendationSnapshot, Regime, Side, SnapshotInput, UnknownReason,
};
use chrono::{DateTime, SecondsFormat};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::sqlite::{SqliteStore, map_err};

/// Longest a put or get may take before it gives up as `Unavailable` (a hang stop only).
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const IST_OFFSET_SECS: i32 = 19_800;
const UNKNOWN: &str = "unknown:";
const TEXT_COLUMNS: [&str; 14] = [
    "strategy_id",
    "symbol",
    "side",
    "entry",
    "zone",
    "stop",
    "target",
    "qty",
    "charges",
    "risk_inr",
    "regime",
    "why",
    "as_of",
    "evidence",
];

const REASONS: [(UnknownReason, &str); 9] = [
    (UnknownReason::NoPrice, "no_price"),
    (UnknownReason::NoEntryZone, "no_entry_zone"),
    (UnknownReason::NoStop, "no_stop"),
    (UnknownReason::NoTarget, "no_target"),
    (UnknownReason::NotSized, "not_sized"),
    (UnknownReason::ChargesUnavailable, "charges_unavailable"),
    (UnknownReason::RiskUnavailable, "risk_unavailable"),
    (UnknownReason::RegimeUnavailable, "regime_unavailable"),
    (UnknownReason::NoEvidence, "no_evidence"),
];

const SELECT_ONE: &str = "SELECT idea_id, strategy_id, instrument_token, symbol, side, entry, \
    zone, stop, target, qty, charges, risk_inr, regime, why, as_of, evidence, min_trades_evidence \
    FROM recommendation_snapshots WHERE idea_id = ?1";

const INSERT_NEW: &str = "INSERT INTO recommendation_snapshots (idea_id, strategy_id, \
    instrument_token, symbol, side, entry, zone, stop, target, qty, charges, risk_inr, regime, \
    why, as_of, evidence, min_trades_evidence) \
    SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17 \
    WHERE NOT EXISTS (SELECT 1 FROM recommendation_snapshots WHERE idea_id = ?1)";

/// The snapshot as stored columns: this canonical text is what "identical" compares.
/// `texts` follows `TEXT_COLUMNS`.
#[derive(Debug, PartialEq, Eq)]
struct Cols {
    idea_id: String,
    texts: Vec<String>,
    token: i64,
    min_trades: i64,
}

/// The repo over the store's pool.
#[derive(Debug, Clone)]
pub struct SqliteRecommendationSnapshotRepo {
    store: SqliteStore,
    io_timeout: Duration,
}

fn repo_err(e: &sqlx::Error) -> RepoError {
    // A lock held past the busy timeout, a missing table, a read-only or unopenable file or
    // an io fault is an outage of the store, not "other". Constraint errors (19) stay apart.
    let down = e
        .as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .and_then(|c| c.parse::<i32>().ok())
        .is_some_and(|c| matches!(c & 0xff, 1 | 5 | 6 | 8 | 10 | 14));
    if down {
        RepoError::Unavailable
    } else {
        map_err(e)
    }
}

async fn within<T>(
    bound: Duration,
    work: impl Future<Output = Result<T, RepoError>>,
) -> Result<T, RepoError> {
    tokio::time::timeout(bound, work)
        .await
        .map_err(|_| RepoError::Unavailable)?
}

fn field_text<T>(f: &Field<T>, known: impl Fn(&T) -> String) -> Result<String, RepoError> {
    match f {
        Field::Known(v) => Ok(known(v)),
        // A reason with no code is refused, never stored as an `unknown:` row that reads Corrupt.
        Field::Unknown(r) => REASONS
            .iter()
            .find(|(x, _)| x == r)
            .map(|(_, c)| [UNKNOWN, c].concat())
            .ok_or(RepoError::Other),
    }
}

fn field_of<T>(text: &str, known: impl Fn(&str) -> Option<T>) -> Result<Field<T>, RepoError> {
    match text.strip_prefix(UNKNOWN) {
        Some(code) => REASONS
            .iter()
            .find(|(_, c)| *c == code)
            .map(|(r, _)| Field::Unknown(*r))
            .ok_or(RepoError::Corrupt),
        None => known(text).map(Field::Known).ok_or(RepoError::Corrupt),
    }
}

fn dec(s: &str) -> Option<Decimal> {
    Decimal::from_str(s).ok()
}

fn opt_dec(d: Option<Decimal>) -> String {
    d.map_or_else(String::new, |d| d.to_string())
}

fn regime_text(r: Regime) -> &'static str {
    match r {
        Regime::Up => "up",
        Regime::Down => "down",
        Regime::Range => "range",
        Regime::Mixed => "mixed",
    }
}

fn evidence_text(e: &RunEvidence) -> String {
    let cost = match e.cost_basis() {
        CostBasis::Dated => "dated",
        CostBasis::Approximate => "approximate",
    };
    let universe = match e.universe_basis() {
        UniverseBasis::PointInTime => "point_in_time",
        UniverseBasis::CurrentMembers => "current_members",
    };
    [
        e.run_id().get().to_string(),
        e.pooled_trades().to_string(),
        opt_dec(e.pooled_profit_factor()),
        opt_dec(e.pooled_expectancy_r()),
        u8::from(e.walk_forward_pass()).to_string(),
        cost.to_owned(),
        e.universe_size().to_string(),
        e.traded_instruments().to_string(),
        universe.to_owned(),
        e.own_trades().to_string(),
        e.own_net_after_charges().to_string(),
        opt_dec(e.own_expectancy_r()),
    ]
    .join("|")
}

fn evidence_of(text: &str) -> Option<RunEvidence> {
    let parts: Vec<&str> = text.split('|').collect();
    let [run, pooled, pf, pexp, wf, cost, k, m, ub, own, net, oexp] = parts.as_slice() else {
        return None;
    };
    let opt = |s: &str| {
        if s.is_empty() {
            Some(None)
        } else {
            dec(s).map(Some)
        }
    };
    RunEvidence::new(RunEvidenceInput {
        run_id: RunId::from(run.parse::<i64>().ok()?),
        pooled_trades: pooled.parse().ok()?,
        pooled_profit_factor: opt(pf)?,
        pooled_expectancy_r: opt(pexp)?,
        walk_forward_pass: match *wf {
            "1" => true,
            "0" => false,
            _ => return None,
        },
        cost_basis: match *cost {
            "dated" => CostBasis::Dated,
            "approximate" => CostBasis::Approximate,
            _ => return None,
        },
        universe_size: k.parse().ok()?,
        traded_instruments: m.parse().ok()?,
        universe_basis: match *ub {
            "point_in_time" => UniverseBasis::PointInTime,
            "current_members" => UniverseBasis::CurrentMembers,
            _ => return None,
        },
        own_trades: own.parse().ok()?,
        own_net_after_charges: dec(net)?,
        own_expectancy_r: opt(oexp)?,
    })
    .ok()
}

fn to_cols(s: &RecommendationSnapshot) -> Result<Cols, RepoError> {
    let money = |f: &Field<Decimal>| field_text(f, Decimal::to_string);
    let side = match s.side() {
        Side::Buy => "BUY",
        Side::Sell => "SELL",
    };
    let zone = field_text(s.zone(), |(lo, hi)| {
        [lo.to_string(), hi.to_string()].join("|")
    })?;
    let why = serde_json::to_string(s.why()).map_err(|_| RepoError::Other)?;
    let as_of = s
        .as_of()
        .with_timezone(&Kolkata)
        .to_rfc3339_opts(SecondsFormat::AutoSi, false);
    Ok(Cols {
        idea_id: s.idea_id().as_str().to_owned(),
        texts: vec![
            s.strategy_id().to_owned(),
            s.symbol().to_owned(),
            side.to_owned(),
            money(s.entry())?,
            zone,
            money(s.stop())?,
            money(s.target())?,
            field_text(s.qty(), u32::to_string)?,
            money(s.charges())?,
            money(s.risk_inr())?,
            field_text(s.regime(), |r| regime_text(*r).to_owned())?,
            why,
            as_of,
            field_text(s.evidence(), evidence_text)?,
        ],
        token: i64::try_from(s.instrument_token()).map_err(|_| RepoError::Other)?,
        min_trades: i64::from(s.min_trades_evidence()),
    })
}

fn read_cols(row: &SqliteRow) -> Result<Cols, RepoError> {
    let text = |n: &str| row.try_get::<String, _>(n).map_err(|_| RepoError::Corrupt);
    let int = |n: &str| row.try_get::<i64, _>(n).map_err(|_| RepoError::Corrupt);
    Ok(Cols {
        idea_id: text("idea_id")?,
        texts: TEXT_COLUMNS
            .iter()
            .map(|n| text(n))
            .collect::<Result<_, _>>()?,
        token: int("instrument_token")?,
        min_trades: int("min_trades_evidence")?,
    })
}

fn from_cols(id: &IdeaId, c: &Cols) -> Result<RecommendationSnapshot, RepoError> {
    let [
        strategy_id,
        symbol,
        side,
        entry,
        zone,
        stop,
        target,
        qty,
        charges,
        risk,
        regime,
        why,
        as_of,
        evidence,
    ] = c.texts.as_slice()
    else {
        return Err(RepoError::Corrupt);
    };
    let money = |t: &str| field_of(t, dec);
    let stamp = DateTime::parse_from_rfc3339(as_of).map_err(|_| RepoError::Corrupt)?;
    if stamp.offset().local_minus_utc() != IST_OFFSET_SECS {
        return Err(RepoError::Corrupt);
    }
    let input = SnapshotInput {
        strategy_id: strategy_id.clone(),
        instrument_token: u64::try_from(c.token).map_err(|_| RepoError::Corrupt)?,
        symbol: symbol.clone(),
        side: match side.as_str() {
            "BUY" => Side::Buy,
            "SELL" => Side::Sell,
            _ => return Err(RepoError::Corrupt),
        },
        entry: money(entry)?,
        zone: field_of(zone, |t| {
            let (lo, hi) = t.split_once('|')?;
            Some((dec(lo)?, dec(hi)?))
        })?,
        stop: money(stop)?,
        target: money(target)?,
        qty: field_of(qty, |t| t.parse().ok())?,
        charges: money(charges)?,
        risk_inr: money(risk)?,
        regime: field_of(regime, |t| {
            [Regime::Up, Regime::Down, Regime::Range, Regime::Mixed]
                .into_iter()
                .find(|r| regime_text(*r) == t)
        })?,
        why: serde_json::from_str(why).map_err(|_| RepoError::Corrupt)?,
        as_of: stamp.with_timezone(&Kolkata),
        evidence: field_of(evidence, evidence_of)?,
        min_trades_evidence: u32::try_from(c.min_trades).map_err(|_| RepoError::Corrupt)?,
    };
    RecommendationSnapshot::from_stored(id, input).map_err(|_| RepoError::Corrupt)
}

impl SqliteRecommendationSnapshotRepo {
    #[must_use]
    pub fn new(store: SqliteStore) -> Self {
        Self {
            store,
            io_timeout: IO_TIMEOUT,
        }
    }

    /// Store the snapshot, or compare it with the row already there.
    ///
    /// # Errors
    /// `Conflict` for the same id with other content; `Unavailable` on a store fault, a held
    /// write lock or the io timeout; `Corrupt` when the stored row cannot be read.
    pub(crate) async fn put(
        &self,
        snapshot: &RecommendationSnapshot,
    ) -> Result<PutOutcome, RepoError> {
        let cols = to_cols(snapshot)?;
        within(self.io_timeout, self.put_cols(&cols)).await
    }

    /// The snapshot stored for `id`, if any.
    ///
    /// # Errors
    /// `Unavailable` on a store fault or the io timeout; `Corrupt` (the id only is logged) when
    /// the row fails `from_stored`.
    pub(crate) async fn get(
        &self,
        id: &IdeaId,
    ) -> Result<Option<RecommendationSnapshot>, RepoError> {
        within(self.io_timeout, self.get_one(id)).await
    }

    async fn put_cols(&self, c: &Cols) -> Result<PutOutcome, RepoError> {
        let mut tx = self
            .store
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|e| repo_err(&e))?;
        let mut insert = sqlx::query(INSERT_NEW).bind(&c.idea_id);
        for (i, t) in c.texts.iter().enumerate() {
            // The token sits after the strategy id (column 3) and the minimum count is last.
            if i == 1 {
                insert = insert.bind(c.token);
            }
            insert = insert.bind(t);
        }
        let done = insert
            .bind(c.min_trades)
            .execute(&mut *tx)
            .await
            .map_err(|e| repo_err(&e))?;
        if done.rows_affected() == 1 {
            tx.commit().await.map_err(|e| repo_err(&e))?;
            return Ok(PutOutcome::Stored);
        }
        let row = sqlx::query(SELECT_ONE)
            .bind(&c.idea_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| repo_err(&e))?;
        // Nothing was written: the transaction ends by rollback when it drops.
        if read_cols(&row)? == *c {
            Ok(PutOutcome::AlreadyStored)
        } else {
            Err(RepoError::Conflict)
        }
    }

    async fn get_one(&self, id: &IdeaId) -> Result<Option<RecommendationSnapshot>, RepoError> {
        let row = sqlx::query(SELECT_ONE)
            .bind(id.as_str())
            .fetch_optional(&self.store.pool)
            .await
            .map_err(|e| repo_err(&e))?;
        let Some(row) = row else { return Ok(None) };
        read_cols(&row)
            .and_then(|c| from_cols(id, &c))
            .map(Some)
            .inspect_err(|_| {
                tracing::warn!(idea_id = id.as_str(), "stored snapshot is unreadable");
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bazaar_core::recommendation::{MAX_WHY_LEN, SnapshotError};
    use chrono::TimeZone;

    async fn repo() -> SqliteRecommendationSnapshotRepo {
        SqliteRecommendationSnapshotRepo::new(SqliteStore::open_in_memory().await.unwrap())
    }

    fn id() -> IdeaId {
        IdeaId::parse(&"a".repeat(64)).unwrap()
    }

    #[tokio::test]
    async fn closed_pool_is_unavailable_never_none() {
        let r = repo().await;
        r.store.pool.close().await;
        assert_eq!(r.get(&id()).await, Err(RepoError::Unavailable));
    }

    #[tokio::test]
    async fn get_past_the_timeout_is_unavailable() {
        // The only connection is held, so `get` waits; the repo's short bound makes it give up.
        let mut r = repo().await;
        r.io_timeout = Duration::from_millis(50);
        let _held = r.store.pool.acquire().await.unwrap();
        let out = tokio::time::timeout(Duration::from_secs(2), r.get(&id())).await;
        assert_eq!(out, Ok(Err(RepoError::Unavailable)));
    }

    /// A valid snapshot with one why line; every figure that may be Unknown is.
    fn snapshot(why: String) -> Result<RecommendationSnapshot, SnapshotError> {
        RecommendationSnapshot::new(SnapshotInput {
            strategy_id: "orb".into(),
            instrument_token: 1,
            symbol: "INFY".into(),
            side: Side::Buy,
            entry: Field::Unknown(UnknownReason::NoPrice),
            zone: Field::Unknown(UnknownReason::NoEntryZone),
            stop: Field::Unknown(UnknownReason::NoStop),
            target: Field::Unknown(UnknownReason::NoTarget),
            qty: Field::Unknown(UnknownReason::NotSized),
            charges: Field::Unknown(UnknownReason::ChargesUnavailable),
            risk_inr: Field::Unknown(UnknownReason::RiskUnavailable),
            regime: Field::Unknown(UnknownReason::RegimeUnavailable),
            why: vec![why],
            as_of: Kolkata.with_ymd_and_hms(2026, 12, 10, 15, 30, 0).unwrap(),
            evidence: Field::Unknown(UnknownReason::NoEvidence),
            min_trades_evidence: 30,
        })
    }

    #[tokio::test]
    async fn put_past_the_timeout_is_unavailable() {
        // The only connection is held in an open transaction, so `put` waits for the write;
        // the repo's short bound makes it give up.
        let mut r = repo().await;
        r.io_timeout = Duration::from_millis(50);
        let s = snapshot("why".into()).unwrap();
        let _held = r.store.pool.begin().await.unwrap();
        let out = tokio::time::timeout(Duration::from_secs(2), r.put(&s)).await;
        assert_eq!(out, Ok(Err(RepoError::Unavailable)));
    }

    #[tokio::test]
    async fn put_rejects_oversized_why() {
        // The core constructor caps why (and the names); an over-long line never reaches `put`.
        let over = snapshot("a".repeat(MAX_WHY_LEN + 1));
        assert_eq!(over, Err(SnapshotError::BadText { field: "why" }));
        let at_cap = snapshot("a".repeat(MAX_WHY_LEN)).unwrap();
        assert_eq!(repo().await.put(&at_cap).await, Ok(PutOutcome::Stored));
    }

    #[test]
    fn every_unknown_reason_has_a_distinct_code() {
        let mut codes: Vec<&str> = REASONS.iter().map(|(_, c)| *c).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), 9);
    }
}
