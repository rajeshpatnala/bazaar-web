//! Append-only backtest runs (F9E 14b): `BacktestRunRepo` for [`SqliteStore`].
//!
//! `insert_run` writes the run, fold and verdict rows in one transaction (all or nothing) and
//! refuses a record whose `params_sha256` is not the SHA-256 of its `params_text`. Every read goes
//! through `BacktestRunRecord::from_stored`, so a row that breaks a record rule, an unknown enum
//! text, a bad decimal or a hash that no longer matches its text is `RepoError::Corrupt`: never
//! served, skipped or defaulted. This detects accidental or partial damage to the matched row; it
//! is not tamper evidence (a row whose key columns are damaged no longer matches the lookup).
//! Ordering is by run id.
//! Decimals are stored as text and decoded exactly. There is no statement here that changes or
//! removes a stored row; the migration's triggers refuse them too.

use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, BacktestRunRepo, ChargesRange, CostBasis, FoldRow,
    InstrumentBasis, InstrumentRow, MAX_FOLDS, MAX_LABEL_LEN, MAX_UNIVERSE_MEMBERS,
    MAX_UNIVERSES_LISTED, Pooled, RunId, RunInterval, RunKind, UniverseSource, Verdict,
    WorstDrawdown,
};
use bazaar_core::evidence::UniverseBasis;
use bazaar_core::ports::RepoError;
use bazaar_core::text_guard::text_ok;
use chrono::{DateTime, FixedOffset, NaiveDate};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, Sqlite, Transaction};

use crate::sqlite::{SqliteStore, map_err};

const IST_OFFSET_SECS: i32 = 19_800;

const INSERT_RUN: &str = "INSERT INTO backtest_runs (strategy_id, strategy_version, params_text, \
    params_sha256, kind, interval, data_from, data_to, universe, cost_basis, instrument_basis, \
    charges_config_sha256, backtest_config_sha256, charges_kind, charges_from, charges_to, trials, \
    pooled_trades, pooled_net_before_charges, pooled_net_after_charges, pooled_profit_factor, \
    pooled_expectancy_r, created_at, universe_source, universe_sha256, universe_basis, \
    pooled_distinct_entry_dates, pooled_skipped, pooled_order_cap_skips, worst_drawdown_token, \
    worst_drawdown_abs, worst_drawdown_pct) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, \
    ?, ?, ?, ?, ?, ?, ?, ?, ?)";
const INSERT_MEMBER: &str = "INSERT INTO backtest_universe_members (run_id, token) VALUES (?, ?)";
const INSERT_INSTRUMENT: &str = "INSERT INTO backtest_instrument_rows (run_id, token, trades, \
    net_after_charges, sum_r) VALUES (?, ?, ?, ?, ?)";
const SELECT_MEMBERS: &str =
    "SELECT token FROM backtest_universe_members WHERE run_id = ? ORDER BY token LIMIT ?";
const SELECT_INSTRUMENTS: &str = "SELECT token, trades, net_after_charges, sum_r \
    FROM backtest_instrument_rows WHERE run_id = ? ORDER BY token LIMIT ?";
const SELECT_UNIVERSES: &str = "SELECT r.universe_sha256 FROM backtest_runs r \
    JOIN backtest_verdicts v ON v.run_id = r.run_id \
    WHERE r.strategy_id = ? AND r.strategy_version = ? AND v.verdict IN ('pass', 'fail') \
    GROUP BY r.universe_sha256 ORDER BY MIN(r.run_id) LIMIT ?";
const INSERT_FOLD: &str = "INSERT INTO backtest_folds (run_id, fold_index, oos_from, oos_to, \
    trades, net_before_charges, net_after_charges) VALUES (?, ?, ?, ?, ?, ?, ?)";
const INSERT_VERDICT: &str =
    "INSERT INTO backtest_verdicts (run_id, verdict, basis, reasons) VALUES (?, ?, ?, ?)";
const SELECT_LATEST: &str = "SELECT r.run_id, r.strategy_id, r.strategy_version, r.params_text, \
    r.params_sha256, r.kind, r.interval, r.data_from, r.data_to, r.universe, r.cost_basis, \
    r.instrument_basis, r.charges_config_sha256, r.backtest_config_sha256, r.charges_kind, \
    r.charges_from, r.charges_to, r.trials, r.pooled_trades, r.pooled_net_before_charges, \
    r.pooled_net_after_charges, r.pooled_profit_factor, r.pooled_expectancy_r, r.created_at, \
    r.universe_source, r.universe_sha256, r.universe_basis, r.pooled_distinct_entry_dates, \
    r.pooled_skipped, r.pooled_order_cap_skips, r.worst_drawdown_token, r.worst_drawdown_abs, \
    r.worst_drawdown_pct, \
    v.verdict, v.basis, v.reasons \
    FROM backtest_runs r LEFT JOIN backtest_verdicts v ON v.run_id = r.run_id \
    WHERE r.strategy_id = ? AND r.strategy_version = ? AND r.params_sha256 = ? \
    AND NOT (r.kind = 'plain' AND v.verdict IS 'not_assessed' AND v.basis IS NULL AND v.reasons IS NULL) \
    ORDER BY r.run_id DESC LIMIT 1";
const SELECT_FOLDS: &str = "SELECT fold_index, oos_from, oos_to, trades, net_before_charges, \
    net_after_charges FROM backtest_folds WHERE run_id = ? ORDER BY fold_index LIMIT ?";

fn sha256_hex(text: &str) -> String {
    use std::fmt::Write;
    Sha256::digest(text.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn is_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn date_text(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

fn corrupt(what: &'static str) -> RepoError {
    tracing::warn!(what, "stored backtest run is unreadable");
    RepoError::Corrupt
}

fn date_from(s: &str) -> Result<NaiveDate, RepoError> {
    let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| corrupt("date"))?;
    if date_text(d) == s {
        Ok(d)
    } else {
        Err(corrupt("date"))
    }
}

/// Plain decimal text only: optional '-', digits, optional '.' and digits (no exponent, space,
/// '+' or separator), then exact `Decimal` parsing.
fn dec_from(s: &str) -> Result<Decimal, RepoError> {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = body.split_once('.').unwrap_or((body, "0"));
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || !digits(frac) {
        return Err(corrupt("decimal"));
    }
    Decimal::from_str_exact(s).map_err(|_| corrupt("decimal"))
}

fn opt_dec_from(s: Option<&str>) -> Result<Option<Decimal>, RepoError> {
    s.map(dec_from).transpose()
}

fn to_u32(v: i64) -> Result<u32, RepoError> {
    u32::try_from(v).map_err(|_| corrupt("integer"))
}

const fn cost_text(b: CostBasis) -> &'static str {
    match b {
        CostBasis::Dated => "dated",
        CostBasis::Approximate => "approximate",
    }
}

fn cost_from(s: &str) -> Result<CostBasis, RepoError> {
    match s {
        "dated" => Ok(CostBasis::Dated),
        "approximate" => Ok(CostBasis::Approximate),
        _ => Err(corrupt("cost_basis")),
    }
}

/// Refuse a strategy id before any query (blank, long, control or hidden characters).
fn check_strategy_id(strategy_id: &str) -> Result<(), RepoError> {
    if text_ok(strategy_id, MAX_LABEL_LEN) {
        Ok(())
    } else {
        Err(RepoError::InvalidArgument("strategy_id"))
    }
}

/// Refuse a lookup before any query. Names the field, never the value.
fn check_lookup(strategy_id: &str, params_hash: &str) -> Result<(), RepoError> {
    check_strategy_id(strategy_id)?;
    if !is_hash(params_hash) {
        return Err(RepoError::InvalidArgument("params_hash"));
    }
    Ok(())
}

async fn write_folds_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
    run_id: i64,
    folds: &[FoldRow],
) -> Result<(), RepoError> {
    for f in folds {
        sqlx::query(INSERT_FOLD)
            .bind(run_id)
            .bind(i64::from(f.index))
            .bind(date_text(f.oos_from))
            .bind(date_text(f.oos_to))
            .bind(i64::from(f.trades))
            .bind(f.net_before_charges.to_string())
            .bind(f.net_after_charges.to_string())
            .execute(&mut **tx)
            .await
            .map_err(|e| map_err(&e))?;
    }
    Ok(())
}

fn token_i64(token: u64) -> Result<i64, RepoError> {
    i64::try_from(token).map_err(|_| RepoError::InvalidArgument("universe_members"))
}

/// The member and per-stock child rows; only ever called inside `insert_run`'s transaction.
async fn write_universe_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
    run_id: i64,
    record: &BacktestRunRecord,
) -> Result<(), RepoError> {
    for &token in record.universe_members() {
        sqlx::query(INSERT_MEMBER)
            .bind(run_id)
            .bind(token_i64(token)?)
            .execute(&mut **tx)
            .await
            .map_err(|e| map_err(&e))?;
    }
    for r in record.instrument_rows() {
        sqlx::query(INSERT_INSTRUMENT)
            .bind(run_id)
            .bind(token_i64(r.token)?)
            .bind(i64::from(r.trades))
            .bind(r.net_after_charges.to_string())
            .bind(r.sum_r.to_string())
            .execute(&mut **tx)
            .await
            .map_err(|e| map_err(&e))?;
    }
    Ok(())
}

async fn write_verdict_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
    run_id: i64,
    verdict: &Verdict,
) -> Result<(), RepoError> {
    let (kind, basis, reasons) = match verdict {
        Verdict::NotAssessed => ("not_assessed", None, None),
        Verdict::Pass { basis } => ("pass", Some(cost_text(*basis)), None),
        Verdict::Fail { reasons } => (
            "fail",
            None,
            Some(serde_json::to_string(reasons).map_err(|_| RepoError::Other)?),
        ),
    };
    sqlx::query(INSERT_VERDICT)
        .bind(run_id)
        .bind(kind)
        .bind(basis)
        .bind(reasons)
        .execute(&mut **tx)
        .await
        .map_err(|e| map_err(&e))?;
    Ok(())
}

impl BacktestRunRepo for SqliteStore {
    async fn insert_run(&self, record: &BacktestRunRecord) -> Result<RunId, RepoError> {
        if sha256_hex(record.params_text()) != record.params_sha256() {
            return Err(RepoError::InvalidArgument("params_sha256"));
        }
        let (charges_kind, from, to) = match record.charges() {
            ChargesRange::Range { from, to } => {
                ("range", Some(date_text(from)), Some(date_text(to)))
            }
            ChargesRange::NoneLevied => ("none", None, None),
        };
        let pooled = record.pooled();
        let worst = pooled.worst_drawdown.as_ref();
        let mut tx = self.pool.begin().await.map_err(|e| map_err(&e))?;
        let run_id = sqlx::query(INSERT_RUN)
            .bind(record.strategy_id())
            .bind(i64::from(record.strategy_version()))
            .bind(record.params_text())
            .bind(record.params_sha256())
            .bind(match record.kind() {
                RunKind::Plain => "plain",
                RunKind::WalkForward => "walk_forward",
            })
            .bind(match record.interval() {
                RunInterval::Day => "day",
            })
            .bind(date_text(record.data_from()))
            .bind(date_text(record.data_to()))
            .bind(record.universe())
            .bind(cost_text(record.cost_basis()))
            .bind(match record.instrument_basis() {
                InstrumentBasis::AsOf => "as_of",
                InstrumentBasis::Approximate => "approximate",
            })
            .bind(record.charges_config_sha256())
            .bind(record.backtest_config_sha256())
            .bind(charges_kind)
            .bind(from)
            .bind(to)
            .bind(i64::from(record.trials()))
            .bind(i64::from(pooled.trades))
            .bind(pooled.net_before_charges.to_string())
            .bind(pooled.net_after_charges.to_string())
            .bind(pooled.profit_factor.map(|d| d.to_string()))
            .bind(pooled.expectancy_r.map(|d| d.to_string()))
            .bind(record.created_at().to_rfc3339())
            .bind(match record.universe_source() {
                UniverseSource::ConfigNamed { .. } => "config_named",
                UniverseSource::AdHoc => "ad_hoc",
            })
            .bind(record.universe_sha256())
            .bind(match record.universe_basis() {
                UniverseBasis::PointInTime => "point_in_time",
                UniverseBasis::CurrentMembers => "current_members",
            })
            .bind(i64::from(pooled.distinct_entry_dates))
            .bind(i64::from(pooled.skipped))
            .bind(i64::from(pooled.order_cap_skips))
            .bind(worst.map(|w| token_i64(w.token)).transpose()?)
            .bind(worst.map(|w| w.max_drawdown.to_string()))
            .bind(worst.map(|w| w.max_drawdown_pct.to_string()))
            .execute(&mut *tx)
            .await
            .map_err(|e| map_err(&e))?
            .last_insert_rowid();
        write_universe_in_tx(&mut tx, run_id, record).await?;
        write_folds_in_tx(&mut tx, run_id, record.folds()).await?;
        write_verdict_in_tx(&mut tx, run_id, record.verdict()).await?;
        tx.commit().await.map_err(|e| map_err(&e))?;
        Ok(RunId::from(run_id))
    }

    async fn latest_assessed(
        &self,
        strategy_id: &str,
        strategy_version: u32,
        params_hash: &str,
    ) -> Result<Option<BacktestRunRecord>, RepoError> {
        check_lookup(strategy_id, params_hash)?;
        let mut tx = self.pool.begin().await.map_err(|e| map_err(&e))?;
        let Some(row) = sqlx::query(SELECT_LATEST)
            .bind(strategy_id)
            .bind(i64::from(strategy_version))
            .bind(params_hash)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| map_err(&e))?
        else {
            return Ok(None);
        };
        let run_id: i64 = row.try_get("run_id").map_err(|e| map_err(&e))?;
        let fold_rows = sqlx::query(SELECT_FOLDS)
            .bind(run_id)
            .bind(i64::try_from(MAX_FOLDS + 1).unwrap_or(i64::MAX))
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| map_err(&e))?;
        // One row past the cap, so an over-cap list reaches `from_stored` and is refused there.
        let limit = i64::try_from(MAX_UNIVERSE_MEMBERS + 1).unwrap_or(i64::MAX);
        let members = sqlx::query(SELECT_MEMBERS)
            .bind(run_id)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| map_err(&e))?;
        let instruments = sqlx::query(SELECT_INSTRUMENTS)
            .bind(run_id)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| map_err(&e))?;
        decode(&row, &fold_rows, &members, &instruments).map(Some)
    }

    async fn assessed_universes(
        &self,
        strategy_id: &str,
        strategy_version: u32,
    ) -> Result<Vec<String>, RepoError> {
        check_strategy_id(strategy_id)?;
        let rows: Vec<Option<String>> = sqlx::query_scalar(SELECT_UNIVERSES)
            .bind(strategy_id)
            .bind(i64::from(strategy_version))
            .bind(i64::try_from(MAX_UNIVERSES_LISTED + 1).unwrap_or(i64::MAX))
            .fetch_all(&self.pool)
            .await
            .map_err(|e| map_err(&e))?;
        if rows.len() > MAX_UNIVERSES_LISTED {
            return Err(RepoError::TooLarge);
        }
        rows.into_iter()
            .map(|h| {
                h.filter(|h| is_hash(h))
                    .ok_or_else(|| corrupt("universe_sha256"))
            })
            .collect()
    }
}

fn get<'r, T>(row: &'r SqliteRow, col: &str) -> Result<T, RepoError>
where
    T: sqlx::Decode<'r, Sqlite> + sqlx::Type<Sqlite>,
{
    row.try_get(col).map_err(|_| corrupt("column"))
}

/// A column added after the first runs were written: NULL (a legacy row) is corrupt, never 0
/// (sqlx decodes a SQLite NULL as 0 for a plain integer).
fn required_u32(row: &SqliteRow, col: &str) -> Result<u32, RepoError> {
    let v = get::<Option<i64>>(row, col)?.ok_or_else(|| corrupt("legacy_column"))?;
    to_u32(v)
}

fn token_u64(row: &SqliteRow) -> Result<u64, RepoError> {
    u64::try_from(get::<i64>(row, "token")?).map_err(|_| corrupt("token"))
}

/// The stock list of a stored run: source, basis, members, their hash, the per-stock rows and the
/// worst drawdown, each checked against what the run row says.
struct Listed {
    source: UniverseSource,
    basis: UniverseBasis,
    members: Vec<u64>,
    sha256: String,
    rows: Vec<InstrumentRow>,
    worst_drawdown: Option<WorstDrawdown>,
}

fn decode_universe(
    row: &SqliteRow,
    member_rows: &[SqliteRow],
    instrument_rows: &[SqliteRow],
) -> Result<Listed, RepoError> {
    let universe: String = get(row, "universe")?;
    let universe_source = match get::<String>(row, "universe_source")?.as_str() {
        "config_named" => UniverseSource::ConfigNamed {
            name: universe.clone(),
        },
        "ad_hoc" => UniverseSource::AdHoc,
        _ => return Err(corrupt("universe_source")),
    };
    let universe_basis = match get::<String>(row, "universe_basis")?.as_str() {
        "point_in_time" => UniverseBasis::PointInTime,
        "current_members" => UniverseBasis::CurrentMembers,
        _ => return Err(corrupt("universe_basis")),
    };
    let universe_members = member_rows
        .iter()
        .map(token_u64)
        .collect::<Result<Vec<_>, _>>()?;
    let universe_sha256: String = get(row, "universe_sha256")?;
    let canonical = universe_members
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    if sha256_hex(&canonical) != universe_sha256 {
        return Err(corrupt("universe_sha256"));
    }
    let mut instrument_list = Vec::with_capacity(instrument_rows.len());
    for r in instrument_rows {
        instrument_list.push(InstrumentRow {
            token: token_u64(r)?,
            trades: to_u32(get(r, "trades")?)?,
            net_after_charges: dec_from(&get::<String>(r, "net_after_charges")?)?,
            sum_r: dec_from(&get::<String>(r, "sum_r")?)?,
        });
    }
    let worst_drawdown = match (
        get::<Option<i64>>(row, "worst_drawdown_token")?,
        get::<Option<String>>(row, "worst_drawdown_abs")?,
        get::<Option<String>>(row, "worst_drawdown_pct")?,
    ) {
        (None, None, None) => None,
        (Some(t), Some(a), Some(p)) => Some(WorstDrawdown {
            token: u64::try_from(t).map_err(|_| corrupt("worst_drawdown"))?,
            max_drawdown: dec_from(&a)?,
            max_drawdown_pct: dec_from(&p)?,
        }),
        _ => return Err(corrupt("worst_drawdown")),
    };
    Ok(Listed {
        source: universe_source,
        basis: universe_basis,
        members: universe_members,
        sha256: universe_sha256,
        rows: instrument_list,
        worst_drawdown,
    })
}

fn decode_folds(fold_rows: &[SqliteRow]) -> Result<Vec<FoldRow>, RepoError> {
    let mut folds = Vec::with_capacity(fold_rows.len());
    for f in fold_rows {
        folds.push(FoldRow {
            index: to_u32(get(f, "fold_index")?)?,
            oos_from: date_from(&get::<String>(f, "oos_from")?)?,
            oos_to: date_from(&get::<String>(f, "oos_to")?)?,
            trades: to_u32(get(f, "trades")?)?,
            net_before_charges: dec_from(&get::<String>(f, "net_before_charges")?)?,
            net_after_charges: dec_from(&get::<String>(f, "net_after_charges")?)?,
        });
    }
    Ok(folds)
}

fn decode(
    row: &SqliteRow,
    fold_rows: &[SqliteRow],
    member_rows: &[SqliteRow],
    instrument_rows: &[SqliteRow],
) -> Result<BacktestRunRecord, RepoError> {
    let universe: String = get(row, "universe")?;
    let listed = decode_universe(row, member_rows, instrument_rows)?;
    let params_text: String = get(row, "params_text")?;
    let params_sha256: String = get(row, "params_sha256")?;
    if sha256_hex(&params_text) != params_sha256 {
        return Err(corrupt("params_sha256"));
    }
    let kind = match get::<String>(row, "kind")?.as_str() {
        "plain" => RunKind::Plain,
        "walk_forward" => RunKind::WalkForward,
        _ => return Err(corrupt("kind")),
    };
    let interval = match get::<String>(row, "interval")?.as_str() {
        "day" => RunInterval::Day,
        _ => return Err(corrupt("interval")),
    };
    let instrument_basis = match get::<String>(row, "instrument_basis")?.as_str() {
        "as_of" => InstrumentBasis::AsOf,
        "approximate" => InstrumentBasis::Approximate,
        _ => return Err(corrupt("instrument_basis")),
    };
    let charges = match (
        get::<String>(row, "charges_kind")?.as_str(),
        get::<Option<String>>(row, "charges_from")?,
        get::<Option<String>>(row, "charges_to")?,
    ) {
        ("range", Some(f), Some(t)) => ChargesRange::Range {
            from: date_from(&f)?,
            to: date_from(&t)?,
        },
        ("none", None, None) => ChargesRange::NoneLevied,
        _ => return Err(corrupt("charges")),
    };
    let verdict = match (
        get::<Option<String>>(row, "verdict")?.as_deref(),
        get::<Option<String>>(row, "basis")?,
        get::<Option<String>>(row, "reasons")?,
    ) {
        (Some("not_assessed"), None, None) => Verdict::NotAssessed,
        (Some("pass"), Some(b), None) => Verdict::Pass {
            basis: cost_from(&b)?,
        },
        (Some("fail"), None, Some(r)) => Verdict::Fail {
            reasons: serde_json::from_str(&r).map_err(|_| corrupt("reasons"))?,
        },
        _ => return Err(corrupt("verdict")),
    };
    let folds = decode_folds(fold_rows)?;
    let created_at =
        DateTime::<FixedOffset>::parse_from_rfc3339(&get::<String>(row, "created_at")?)
            .map_err(|_| corrupt("created_at"))?;
    if created_at.offset().local_minus_utc() != IST_OFFSET_SECS {
        return Err(corrupt("created_at"));
    }
    let input = BacktestRunInput {
        strategy_id: get(row, "strategy_id")?,
        strategy_version: to_u32(get(row, "strategy_version")?)?,
        params_text,
        params_sha256,
        kind,
        interval,
        data_from: date_from(&get::<String>(row, "data_from")?)?,
        data_to: date_from(&get::<String>(row, "data_to")?)?,
        universe,
        universe_source: listed.source,
        universe_members: listed.members,
        universe_sha256: listed.sha256,
        universe_basis: listed.basis,
        instrument_rows: listed.rows,
        cost_basis: cost_from(&get::<String>(row, "cost_basis")?)?,
        instrument_basis,
        charges_config_sha256: get(row, "charges_config_sha256")?,
        backtest_config_sha256: get(row, "backtest_config_sha256")?,
        charges,
        trials: to_u32(get(row, "trials")?)?,
        folds,
        pooled: Pooled {
            trades: to_u32(get(row, "pooled_trades")?)?,
            net_before_charges: dec_from(&get::<String>(row, "pooled_net_before_charges")?)?,
            net_after_charges: dec_from(&get::<String>(row, "pooled_net_after_charges")?)?,
            profit_factor: opt_dec_from(
                get::<Option<String>>(row, "pooled_profit_factor")?.as_deref(),
            )?,
            expectancy_r: opt_dec_from(
                get::<Option<String>>(row, "pooled_expectancy_r")?.as_deref(),
            )?,
            distinct_entry_dates: required_u32(row, "pooled_distinct_entry_dates")?,
            skipped: required_u32(row, "pooled_skipped")?,
            order_cap_skips: required_u32(row, "pooled_order_cap_skips")?,
            worst_drawdown: listed.worst_drawdown,
        },
        verdict,
    };
    BacktestRunRecord::from_stored(input, created_at.with_timezone(&Kolkata)).map_err(|e| {
        tracing::warn!(
            field = e.field(),
            "stored backtest run breaks a record rule"
        );
        RepoError::Corrupt
    })
}
