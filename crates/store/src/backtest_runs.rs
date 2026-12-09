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
    InstrumentBasis, MAX_FOLDS, MAX_LABEL_LEN, Pooled, RunId, RunInterval, RunKind, Verdict,
};
use bazaar_core::ports::RepoError;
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
    pooled_expectancy_r, created_at) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
const INSERT_FOLD: &str = "INSERT INTO backtest_folds (run_id, fold_index, oos_from, oos_to, \
    trades, net_before_charges, net_after_charges) VALUES (?, ?, ?, ?, ?, ?, ?)";
const INSERT_VERDICT: &str =
    "INSERT INTO backtest_verdicts (run_id, verdict, basis, reasons) VALUES (?, ?, ?, ?)";
const SELECT_LATEST: &str = "SELECT r.run_id, r.strategy_id, r.strategy_version, r.params_text, \
    r.params_sha256, r.kind, r.interval, r.data_from, r.data_to, r.universe, r.cost_basis, \
    r.instrument_basis, r.charges_config_sha256, r.backtest_config_sha256, r.charges_kind, \
    r.charges_from, r.charges_to, r.trials, r.pooled_trades, r.pooled_net_before_charges, \
    r.pooled_net_after_charges, r.pooled_profit_factor, r.pooled_expectancy_r, r.created_at, \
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

/// Refuse a lookup before any query. Names the field, never the value.
fn check_lookup(strategy_id: &str, params_hash: &str) -> Result<(), RepoError> {
    if strategy_id.trim().is_empty()
        || strategy_id.len() > MAX_LABEL_LEN
        || strategy_id.chars().any(char::is_control)
    {
        return Err(RepoError::InvalidArgument("strategy_id"));
    }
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
            .execute(&mut *tx)
            .await
            .map_err(|e| map_err(&e))?
            .last_insert_rowid();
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
        decode(&row, &fold_rows).map(Some)
    }
}

fn get<'r, T>(row: &'r SqliteRow, col: &str) -> Result<T, RepoError>
where
    T: sqlx::Decode<'r, Sqlite> + sqlx::Type<Sqlite>,
{
    row.try_get(col).map_err(|_| corrupt("column"))
}

fn decode(row: &SqliteRow, fold_rows: &[SqliteRow]) -> Result<BacktestRunRecord, RepoError> {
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
        universe: get(row, "universe")?,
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
