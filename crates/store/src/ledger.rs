//! Append-only paper ledger (`PaperLedgerRepo` shape as inherent methods, like the other store
//! repos). `ledger_append_many` is one SQL transaction: all entries or none.

use bazaar_core::ports::{
    AuditDraft, ChainFn, LEDGER_OPENING_KIND, LedgerEntry, LedgerFill, LedgerSince,
    PAPER_RESET_AUDIT_KIND, RepoError,
};
use chrono::{DateTime, NaiveDate};
use rust_decimal::Decimal;
use serde::Deserialize;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::audit::append_in_tx;
use crate::parquet::safe_symbol;
use crate::sqlite::{SqliteStore, map_err};

const MAX_KIND: usize = 64;
const MAX_TS: usize = 64;
const MAX_SINCE: usize = 10_000;
const SINCE_PAGE: i64 = 1_000;
/// `execution::Product` labels (this crate cannot see the type); the 0011 trigger repeats them.
const PRODUCTS: [&str; 3] = ["cnc", "mis", "nrml"];

const INSERT: &str = "INSERT INTO paper_ledger \
    (epoch, kind, amount, ref_id, ts_ist, symbol, qty, product) VALUES (?, ?, ?, ?, ?, ?, ?, ?)";
const INSERT_OPENED: &str = "INSERT INTO paper_session_events \
    (session, event, ts_ist, actor, audit_seq) VALUES (?, 'opened', ?, ?, ?)";

fn is_trade(kind: &str) -> bool {
    matches!(kind, "buy" | "sell")
}

/// Only a trade line carries a fill, and only a valid one.
fn fill_ok(kind: &str, f: &LedgerFill) -> bool {
    is_trade(kind) && f.qty > 0 && PRODUCTS.contains(&f.product.as_str()) && safe_symbol(&f.symbol)
}

fn check(e: &LedgerEntry) -> Result<(), RepoError> {
    if e.kind.is_empty() || e.epoch == 0 {
        return Err(RepoError::Other);
    }
    if e.kind.len() > MAX_KIND || e.ts_ist_rfc3339.len() > MAX_TS {
        return Err(RepoError::TooLarge);
    }
    // A new trade line must carry its fill; only old rows may lack one.
    let fill = e.fill.as_ref();
    if !fill.map_or(!is_trade(&e.kind), |f| fill_ok(&e.kind, f)) {
        return Err(RepoError::Other);
    }
    // Cash direction: a charge or a buy debits, a sell credits; zero moves nothing. An opening
    // balance is above zero.
    let sign_ok = match e.kind.as_str() {
        "charge" | "buy" => e.amount < Decimal::ZERO,
        "sell" | "opening" => e.amount > Decimal::ZERO,
        _ => true,
    };
    // Never write text the reader would call `Corrupt` (both write paths come through here).
    if !sign_ok || exact_amount(&e.amount.to_string()).is_err() {
        return Err(RepoError::Other);
    }
    Ok(())
}

/// Stored amount text read exactly as `Decimal::to_string` writes it: `-?digits[.digits]`, at
/// most 28 digits, round-tripping unchanged. Anything else is `Corrupt`, never rounded.
fn exact_amount(text: &str) -> Result<Decimal, RepoError> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (int, frac) = match digits.split_once('.') {
        Some((i, f)) if plain(i) && plain(f) => (i, f),
        None if plain(digits) => (digits, ""),
        _ => return Err(RepoError::Corrupt),
    };
    if int.trim_start_matches('0').len() + frac.len() > 28 {
        return Err(RepoError::Corrupt);
    }
    Decimal::from_str_exact(text)
        .ok()
        .filter(|d| d.to_string() == text)
        .ok_or(RepoError::Corrupt)
}

fn bind<'q>(
    e: &LedgerEntry,
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    sqlx::query(INSERT)
        .bind(i64::from(e.epoch))
        .bind(e.kind.clone())
        .bind(e.amount.to_string())
        .bind(e.ref_id.map(|v| v.to_string()))
        .bind(e.ts_ist_rfc3339.clone())
        .bind(e.fill.as_ref().map(|f| f.symbol.clone()))
        .bind(e.fill.as_ref().map(|f| i64::from(f.qty)))
        .bind(e.fill.as_ref().map(|f| f.product.clone()))
}

/// Highest ledger line id, 0 on an empty ledger. A negative id is `Corrupt`.
async fn ledger_tail(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>) -> Result<u64, RepoError> {
    let id: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM paper_ledger")
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| map_err(&e))?;
    u64::try_from(id).map_err(|_| RepoError::Corrupt)
}

/// `(id, session, event, audit_seq, audit kind, audit payload)`; no audit row: the last two
/// `None`.
type SessionEvent = (
    i64,
    i64,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
);

/// The audit payload field that names the session. A derived struct refuses a repeated key.
#[derive(Deserialize)]
struct NamedSession {
    epoch: i64,
}

/// True only when `payload` is a JSON object whose one `epoch` is the integer `session`.
fn names_session(payload: &str, session: i64) -> bool {
    // A derived struct would also read an array, so only an object gets through.
    payload.trim_start().starts_with('{')
        && serde_json::from_str::<NamedSession>(payload).is_ok_and(|p| p.epoch == session)
}

/// Session numbers from one `ledger_session_events` read; both 0 on an empty ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sessions {
    /// Session of the event with the highest event id: never by time or session number.
    active: i64,
    /// Highest session number over events and ledger.
    highest: i64,
}

/// Checks session events against the ledger and audit log on the caller's transaction, for
/// every ledger read and write. Each epoch with lines needs an opening line and exactly one
/// `opened` event; no event may name another session. An event's `audit_seq` must link the
/// `paper_reset` row naming its session; only NULL (the 0010 backfill) is exempt. Any
/// `resumed` is refused until slice 8, which must require an earlier `opened`. Else `Corrupt`.
/// Reads one row per epoch and per event (bounded by the session count, not the line count);
/// SQLite still visits every ledger line to group them.
async fn ledger_session_events(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
) -> Result<Sessions, RepoError> {
    let epochs: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT epoch, MAX(kind = ?) FROM paper_ledger GROUP BY epoch ORDER BY epoch",
    )
    .bind(LEDGER_OPENING_KIND)
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| map_err(&e))?;
    let events: Vec<SessionEvent> = sqlx::query_as(
        "SELECT e.id, e.session, e.event, e.audit_seq, a.kind, a.payload \
         FROM paper_session_events e LEFT JOIN audit_log a ON a.seq = e.audit_seq \
         ORDER BY e.session, e.id",
    )
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| map_err(&e))?;
    // With every event an `opened`, equal lists mean exactly one per epoch.
    let one_each = events.iter().map(|e| e.1).eq(epochs.iter().map(|e| e.0));
    let all_opened = epochs.iter().all(|&(_, has_opening)| has_opening == 1);
    let each_ok = events
        .iter()
        .all(|(_, session, event, link, kind, payload)| {
            event == "opened"
                && (link.is_none()
                    || (kind.as_deref() == Some(PAPER_RESET_AUDIT_KIND)
                        && payload
                            .as_deref()
                            .is_some_and(|p| names_session(p, *session))))
        });
    if !(one_each && all_opened && each_ok) {
        return Err(RepoError::Corrupt);
    }
    let numbers = events.iter().map(|e| e.1).chain(epochs.iter().map(|e| e.0));
    Ok(Sessions {
        active: events.iter().max_by_key(|e| e.0).map_or(0, |e| e.1),
        highest: numbers.max().unwrap_or(0),
    })
}

fn decode(r: &SqliteRow) -> Result<LedgerEntry, RepoError> {
    let g = |e: sqlx::Error| map_err(&e);
    let epoch: i64 = r.try_get("epoch").map_err(g)?;
    let amount: String = r.try_get("amount").map_err(g)?;
    let ref_id: Option<String> = r.try_get("ref_id").map_err(g)?;
    let kind: String = r.try_get("kind").map_err(g)?;
    let symbol: Option<String> = r.try_get("symbol").map_err(g)?;
    let qty: Option<i64> = r.try_get("qty").map_err(g)?;
    let product: Option<String> = r.try_get("product").map_err(g)?;
    // All three or none; a trade line from before 0011 reads as `None`.
    let fill = match (symbol, qty, product) {
        (None, None, None) => None,
        (Some(symbol), Some(qty), Some(product)) => Some(LedgerFill {
            symbol,
            qty: u32::try_from(qty).map_err(|_| RepoError::Corrupt)?,
            product,
        }),
        _ => return Err(RepoError::Corrupt),
    };
    if fill.as_ref().is_some_and(|f| !fill_ok(&kind, f)) {
        return Err(RepoError::Corrupt);
    }
    Ok(LedgerEntry {
        epoch: u32::try_from(epoch).map_err(|_| RepoError::Corrupt)?,
        kind,
        amount: exact_amount(&amount)?,
        ref_id: ref_id
            .map(|s| s.parse::<u128>().map_err(|_| RepoError::Corrupt))
            .transpose()?,
        ts_ist_rfc3339: r.try_get("ts_ist").map_err(g)?,
        fill,
    })
}

/// What [`SqliteStore::ledger_all_sessions`] read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllSessions {
    /// Every line of every session; `active` is 0 on an empty ledger.
    Lines {
        active: u32,
        lines: Vec<LedgerEntry>,
    },
    /// The lowest session over the bound; nothing was read.
    OverBound { session: u32 },
}

/// True only for a well-formed `+05:30` timestamp dated before `day`. Anything else is kept.
fn dated_before(ts: &str, day: NaiveDate) -> bool {
    ts.ends_with("+05:30") && DateTime::parse_from_rfc3339(ts).is_ok_and(|t| t.date_naive() < day)
}

impl SqliteStore {
    /// Append one entry, which is never a whole fill, so it is always refused.
    ///
    /// Errors: as [`Self::ledger_append_many`] for a one-line batch.
    pub async fn ledger_append(&self, entry: &LedgerEntry) -> Result<(), RepoError> {
        self.ledger_append_many(std::slice::from_ref(entry)).await
    }

    /// Append one fill in one transaction; on any error nothing is stored. The only batch taken
    /// is a `charge` line then its `buy` or `sell`, with one `ref_id` and session; anything
    /// else, an opening line included, is `Other`. A pair on an empty ledger is `Conflict`:
    /// only [`Self::ledger_new_epoch`], which audits, starts an epoch. `Corrupt` when the
    /// session-event check fails (events disagree with the ledger or audit log).
    pub async fn ledger_append_many(&self, entries: &[LedgerEntry]) -> Result<(), RepoError> {
        entries.iter().try_for_each(check)?;
        let [charge, trade] = entries else {
            return Err(RepoError::Other);
        };
        let paired = charge.kind == "charge"
            && is_trade(&trade.kind)
            && charge.ref_id.is_some()
            && charge.ref_id == trade.ref_id
            && charge.epoch == trade.epoch;
        if !paired {
            return Err(RepoError::Other);
        }
        let mut tx = self.pool.begin().await.map_err(|e| map_err(&e))?;
        // Appends go to the active session only. An empty ledger reads as 0, which `check` never
        // lets an entry carry. Any other session is a `Conflict` and nothing is stored.
        let active = ledger_session_events(&mut tx).await?.active;
        if entries.iter().any(|e| i64::from(e.epoch) != active) {
            return Err(RepoError::Conflict);
        }
        for e in entries {
            bind(e).execute(&mut *tx).await.map_err(|e| map_err(&e))?;
        }
        tx.commit().await.map_err(|e| map_err(&e))
    }

    /// Entries of the active session (the latest event id's), in insertion order. `Corrupt` when
    /// the session-event check fails.
    pub async fn ledger_current_epoch(&self) -> Result<Vec<LedgerEntry>, RepoError> {
        let mut tx = self.pool.begin().await.map_err(|e| map_err(&e))?;
        let active = ledger_session_events(&mut tx).await?.active;
        let rows = sqlx::query(
            "SELECT epoch, kind, amount, ref_id, ts_ist, symbol, qty, product \
             FROM paper_ledger WHERE epoch = ? ORDER BY id",
        )
        .bind(active)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| map_err(&e))?;
        tx.commit().await.map_err(|e| map_err(&e))?;
        rows.iter().map(decode).collect()
    }

    /// Lines of the active session, chosen as in [`Self::ledger_current_epoch`], by `COUNT(*)`
    /// so the P17 caps never load the rows (CR-373-1). `Corrupt` when the session check fails.
    pub async fn ledger_active_line_count(&self) -> Result<u64, RepoError> {
        let mut tx = self.pool.begin().await.map_err(|e| map_err(&e))?;
        let active = ledger_session_events(&mut tx).await?.active;
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM paper_ledger WHERE epoch = ?")
            .bind(active)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| map_err(&e))?;
        tx.commit().await.map_err(|e| map_err(&e))?;
        u64::try_from(n).map_err(|_| RepoError::Corrupt)
    }

    /// Every session's lines in id order with the active session, for the restore at startup.
    /// The session-event check and every row come from one read transaction. A session with
    /// more than `bound` lines is named instead and no row is read, so the caller never gets a
    /// partial ledger. `Corrupt` when the check or a row decode fails; no row text is returned.
    pub async fn ledger_all_sessions(&self, bound: usize) -> Result<AllSessions, RepoError> {
        let mut tx = self.pool.begin().await.map_err(|e| map_err(&e))?;
        let active = ledger_session_events(&mut tx).await?.active;
        let over: Option<i64> = sqlx::query_scalar(
            "SELECT epoch FROM paper_ledger GROUP BY epoch HAVING COUNT(*) > ? \
             ORDER BY epoch LIMIT 1",
        )
        .bind(i64::try_from(bound).map_err(|_| RepoError::Other)?)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| map_err(&e))?;
        let session = |n: i64| u32::try_from(n).map_err(|_| RepoError::Corrupt);
        if let Some(epoch) = over {
            tx.commit().await.map_err(|e| map_err(&e))?;
            return Ok(AllSessions::OverBound {
                session: session(epoch)?,
            });
        }
        let rows = sqlx::query(
            "SELECT epoch, kind, amount, ref_id, ts_ist, symbol, qty, product \
             FROM paper_ledger ORDER BY id",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| map_err(&e))?;
        tx.commit().await.map_err(|e| map_err(&e))?;
        Ok(AllSessions::Lines {
            active: session(active)?,
            lines: rows.iter().map(decode).collect::<Result<_, _>>()?,
        })
    }

    /// See `PaperLedgerRepo::lines_since`. The tail and every row come from one read
    /// transaction. Rows are filtered here, not in SQL, so only a timestamp that really parses
    /// can be dropped; every row is decoded, so a corrupt one of any date fails the read.
    /// `Corrupt` also when the session-event check fails.
    pub async fn ledger_lines_since(&self, day: NaiveDate) -> Result<LedgerSince, RepoError> {
        let mut tx = self.pool.begin().await.map_err(|e| map_err(&e))?;
        ledger_session_events(&mut tx).await?;
        let tail = ledger_tail(&mut tx).await?;
        let mut lines = Vec::new();
        let mut from = i64::MIN;
        loop {
            let rows = sqlx::query(
                "SELECT id, epoch, kind, amount, ref_id, ts_ist, symbol, qty, product \
                 FROM paper_ledger WHERE id >= ? ORDER BY id LIMIT ?",
            )
            .bind(from)
            .bind(SINCE_PAGE)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| map_err(&e))?;
            for r in &rows {
                let line = decode(r)?;
                if !dated_before(&line.ts_ist_rfc3339, day) {
                    if lines.len() == MAX_SINCE {
                        return Err(RepoError::TooLarge);
                    }
                    lines.push(line);
                }
            }
            let Some(last) = rows.last() else { break };
            let id: i64 = last.try_get("id").map_err(|e| map_err(&e))?;
            let Some(next) = id.checked_add(1) else { break };
            from = next;
        }
        tx.commit().await.map_err(|e| map_err(&e))?;
        Ok(LedgerSince { lines, tail })
    }

    /// Audited reset: the opening line of epoch `opening.epoch`, the audit row and the
    /// session's `opened` event (linked to that row, timed by the line) in ONE transaction.
    /// `opening.epoch` must be the highest session number (events and ledger, not the active
    /// one) + 1, else `Conflict` (a racing second reset loses). The ledger tail must still be
    /// `expected_tail` inside this transaction, else `Conflict` (a line landed after the
    /// caller's decision). On any error nothing is stored. Old entries stay. `Corrupt` when the
    /// session-event check fails, before or after the new rows.
    pub async fn ledger_new_epoch(
        &self,
        opening: &LedgerEntry,
        expected_tail: u64,
        audit: &AuditDraft,
        chain: ChainFn,
    ) -> Result<u32, RepoError> {
        check(opening)?;
        if opening.kind != LEDGER_OPENING_KIND || audit.kind != PAPER_RESET_AUDIT_KIND {
            return Err(RepoError::Other);
        }
        let mut tx = self.pool.begin().await.map_err(|e| map_err(&e))?;
        let highest = ledger_session_events(&mut tx).await?.highest;
        if ledger_tail(&mut tx).await? != expected_tail {
            return Err(RepoError::Conflict);
        }
        if i64::from(opening.epoch) != highest.checked_add(1).ok_or(RepoError::Other)? {
            return Err(RepoError::Conflict);
        }
        bind(opening)
            .execute(&mut *tx)
            .await
            .map_err(|e| map_err(&e))?;
        let seq = append_in_tx(&mut tx, audit, chain).await?;
        sqlx::query(INSERT_OPENED)
            .bind(i64::from(opening.epoch))
            .bind(&opening.ts_ist_rfc3339)
            .bind(&audit.actor)
            .bind(i64::try_from(seq).map_err(|_| RepoError::Other)?)
            .execute(&mut *tx)
            .await
            .map_err(|e| map_err(&e))?;
        // Again with the new rows: nothing is stored that the next read would refuse.
        ledger_session_events(&mut tx).await?;
        tx.commit().await.map_err(|e| map_err(&e))?;
        self.anchor_after_commit().await;
        Ok(opening.epoch)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::audit::{test_chain, test_draft, test_reset_draft};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use std::str::FromStr;

    /// The one batch the store takes: `line` as a charge, then a buy of the same fill.
    pub(crate) fn pair(line: LedgerEntry) -> [LedgerEntry; 2] {
        let charge = LedgerEntry {
            kind: "charge".into(),
            ref_id: line.ref_id.or(Some(1)),
            ..line
        };
        let (symbol, product) = ("INFY".into(), "cnc".into());
        let fill = Some(LedgerFill {
            symbol,
            qty: 1,
            product,
        });
        let trade = LedgerEntry {
            kind: "buy".into(),
            fill,
            ..charge.clone()
        };
        [charge, trade]
    }

    fn entry(epoch: u32, kind: &str, amt: &str, r: Option<u128>) -> LedgerEntry {
        LedgerEntry {
            epoch,
            kind: kind.into(),
            amount: Decimal::from_str(amt).unwrap(),
            ref_id: r,
            ts_ist_rfc3339: "2026-11-22T09:15:00+05:30".into(),
            fill: None,
        }
    }

    async fn store() -> SqliteStore {
        SqliteStore::open_in_memory().await.unwrap()
    }

    /// A store whose epoch 1 was opened the only allowed way (writes one audit row).
    async fn opened() -> SqliteStore {
        let s = store().await;
        s.ledger_new_epoch(
            &entry(1, "opening", "5", None),
            0,
            &test_reset_draft(1),
            test_chain,
        )
        .await
        .unwrap();
        s
    }

    /// For raw-row fixtures: the linked `opened` event the session check needs for `epoch`.
    async fn attest(s: &SqliteStore, epoch: i64) {
        let mut draft = test_draft("paper_reset");
        draft.payload = format!("{{\"epoch\":{epoch}}}");
        let mut tx = s.pool.begin().await.unwrap();
        let seq = append_in_tx(&mut tx, &draft, test_chain).await.unwrap();
        sqlx::query(INSERT_OPENED)
            .bind(epoch)
            .bind("t")
            .bind("tester")
            .bind(i64::try_from(seq).unwrap())
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    /// A store holding one hand-written opening line for `epoch`, with its event.
    async fn forged(epoch: i64) -> SqliteStore {
        let s = store().await;
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) \
             VALUES (?, 'opening', '5', 't')",
        )
        .bind(epoch)
        .execute(&s.pool)
        .await
        .unwrap();
        attest(&s, epoch).await;
        s
    }

    async fn line_count(s: &SqliteStore) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM paper_ledger")
            .fetch_one(&s.pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn append_many_roundtrips_in_order_with_exact_decimals() {
        let s = opened().await;
        let mut es = pair(entry(1, "charge", "-12.345", Some(u128::MAX)));
        es[1].amount = Decimal::from_str("-100000.00").unwrap();
        s.ledger_append_many(&es).await.unwrap();
        assert_eq!(s.ledger_current_epoch().await.unwrap()[1..], es);
    }

    /// Pre-PR major: an amount the reader would call `Corrupt` (over 28 digits) is never written,
    /// on either write path; 28 digits write and read back.
    #[tokio::test]
    async fn amount_the_reader_refuses_is_never_written() {
        let s = opened().await;
        let max = "-9999999999999999999999999999";
        for over in [
            "-79228162514264337593543950335",
            "-1.0000000000000000000000000000",
        ] {
            let es = pair(entry(1, "charge", over, Some(7)));
            assert_eq!(
                s.ledger_append_many(&es).await,
                Err(RepoError::Other),
                "{over}"
            );
            let draft = test_reset_draft(2);
            let open = entry(2, "opening", &over[1..], None);
            let got = s.ledger_new_epoch(&open, 1, &draft, test_chain).await;
            assert_eq!(got, Err(RepoError::Other), "{over}");
        }
        // RISK-286-2: an opening of zero or below is refused by the store's own sign rule.
        for bad in ["0", "-5"] {
            let draft = test_reset_draft(2);
            let open = entry(2, "opening", bad, None);
            let got = s.ledger_new_epoch(&open, 1, &draft, test_chain).await;
            assert_eq!(got, Err(RepoError::Other), "opening {bad}");
        }
        assert_eq!(line_count(&s).await, 1);
        let es = pair(entry(1, "charge", max, Some(7)));
        s.ledger_append_many(&es).await.unwrap();
        assert_eq!(s.ledger_current_epoch().await.unwrap()[1..], es);
    }

    #[tokio::test]
    async fn append_many_is_all_or_nothing() {
        let s = opened().await;
        // Both lines name session 0, so only the line check can answer `Other`.
        let es = pair(entry(0, "charge", "-1", None));
        assert_eq!(s.ledger_append_many(&es).await, Err(RepoError::Other));
        assert_eq!(line_count(&s).await, 1);
        // A failure inside the transaction rolls the earlier rows back.
        sqlx::query(
            "CREATE TRIGGER boom BEFORE INSERT ON paper_ledger WHEN NEW.kind = 'buy' \
             BEGIN SELECT RAISE(ABORT, 'x'); END",
        )
        .execute(&s.pool)
        .await
        .unwrap();
        let es = pair(entry(1, "charge", "-1", None));
        assert_eq!(s.ledger_append_many(&es).await, Err(RepoError::Other));
        assert_eq!(line_count(&s).await, 1);
    }

    #[tokio::test]
    async fn appends_must_target_the_current_epoch() {
        let s = opened().await;
        let fill = |epoch| pair(entry(epoch, "charge", "-1", None));
        for epoch in [2, u32::MAX] {
            let got = s.ledger_append_many(&fill(epoch)).await;
            assert_eq!(got, Err(RepoError::Conflict));
        }
        assert_eq!(s.ledger_current_epoch().await.unwrap().len(), 1);
        s.ledger_new_epoch(
            &entry(2, "opening", "9", None),
            1,
            &test_reset_draft(2),
            test_chain,
        )
        .await
        .unwrap();
        let old = s.ledger_append_many(&fill(1)).await;
        assert_eq!(old, Err(RepoError::Conflict));
        assert_eq!(s.ledger_append_many(&fill(2)).await, Ok(()));
    }

    /// RISK-176-3 / CR-176-2 / SEC-176-1: no epoch can be started without an audit row.
    #[tokio::test]
    async fn append_on_an_empty_ledger_is_refused_for_any_epoch() {
        let s = store().await;
        for epoch in [1, 2] {
            let fill = pair(entry(epoch, "charge", "-1", None));
            assert_eq!(s.ledger_append_many(&fill).await, Err(RepoError::Conflict));
        }
        assert_eq!((line_count(&s).await, audit_count(&s).await), (0, 0));
    }

    #[tokio::test]
    async fn append_refuses_an_opening_line_alone_or_in_a_batch() {
        for s in [store().await, opened().await] {
            let before = (line_count(&s).await, audit_count(&s).await);
            let opening = entry(1, "opening", "100000", Some(1));
            assert_eq!(s.ledger_append(&opening).await, Err(RepoError::Other));
            let mixed = [entry(1, "charge", "-1", Some(1)), opening];
            assert_eq!(s.ledger_append_many(&mixed).await, Err(RepoError::Other));
            assert_eq!((line_count(&s).await, audit_count(&s).await), before);
        }
    }

    #[tokio::test]
    async fn new_epoch_requires_an_opening_line_and_a_paper_reset_audit_row() {
        let s = opened().await;
        // The charge is a valid debit, so only the opening-line check can refuse it.
        for (line, amount, audit) in [
            ("charge", "-1", "paper_reset"),
            ("adjust", "100000", "paper_reset"),
            ("opening", "100000", "approve"),
        ] {
            assert_eq!(
                s.ledger_new_epoch(
                    &entry(2, line, amount, None),
                    1,
                    &AuditDraft {
                        kind: audit.into(),
                        ..test_reset_draft(2)
                    },
                    test_chain
                )
                .await,
                Err(RepoError::Other),
                "{line}/{audit}"
            );
        }
        assert_eq!((line_count(&s).await, audit_count(&s).await), (1, 1));
    }

    /// AC-17: both reads of the check come from the caller's snapshot. A second session committed
    /// through the pool after the first read must not show on the same transaction.
    #[tokio::test]
    async fn session_check_reads_only_the_callers_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.db");
        let mut s = SqliteStore::open(&path).await.unwrap();
        // The app's pool has one connection; a second lets a write land beside the open read.
        s.pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(SqliteConnectOptions::new().filename(&path))
            .await
            .unwrap();
        let (one, two) = (
            entry(1, "opening", "5", None),
            entry(2, "opening", "9", None),
        );
        s.ledger_new_epoch(&one, 0, &test_reset_draft(1), test_chain)
            .await
            .unwrap();
        let mut tx = s.pool.begin().await.unwrap();
        let first = ledger_session_events(&mut tx).await;
        let only_one = Sessions {
            active: 1,
            highest: 1,
        };
        assert_eq!(first, Ok(only_one));
        s.ledger_new_epoch(&two, 1, &test_reset_draft(2), test_chain)
            .await
            .unwrap();
        assert_eq!(ledger_session_events(&mut tx).await, first);
        tx.commit().await.unwrap();
        // The second session really was committed.
        assert_eq!(s.ledger_current_epoch().await, Ok(vec![two]));
    }

    /// TS-176-2: a failing INSERT on either side stores neither the epoch line nor the audit row.
    #[tokio::test]
    async fn new_epoch_insert_failure_on_either_table_rolls_back_both() {
        for trigger in [
            "CREATE TRIGGER boom BEFORE INSERT ON paper_ledger BEGIN SELECT RAISE(ABORT, 'x'); END",
            "CREATE TRIGGER boom BEFORE INSERT ON audit_log BEGIN SELECT RAISE(ABORT, 'x'); END",
        ] {
            let s = opened().await;
            let before = s.ledger_current_epoch().await.unwrap();
            let rows = s.audit_read_all().await.unwrap();
            sqlx::query(trigger).execute(&s.pool).await.unwrap();
            assert_eq!(
                s.ledger_new_epoch(
                    &entry(2, "opening", "9", None),
                    1,
                    &test_reset_draft(2),
                    test_chain
                )
                .await,
                Err(RepoError::Other),
                "{trigger}"
            );
            assert_eq!(s.ledger_current_epoch().await.unwrap(), before, "{trigger}");
            assert_eq!(line_count(&s).await, 1, "{trigger}");
            assert_eq!(s.audit_read_all().await.unwrap(), rows, "{trigger}");
        }
    }

    #[tokio::test]
    async fn caps_accept_exactly_the_maximum() {
        let s = opened().await;
        // A kind at the cap is not too large, only not a fill.
        let at_max = entry(1, &"k".repeat(MAX_KIND), "1", None);
        assert_eq!(s.ledger_append(&at_max).await, Err(RepoError::Other));
        let mut long = entry(1, "charge", "-1", None);
        long.ts_ist_rfc3339 = "t".repeat(MAX_TS);
        assert_eq!(s.ledger_append_many(&pair(long.clone())).await, Ok(()));
        long.ts_ist_rfc3339.push('t');
        let over = s.ledger_append_many(&pair(long)).await;
        assert_eq!(over, Err(RepoError::TooLarge));
        assert_eq!(line_count(&s).await, 3);
    }

    async fn raw(s: &SqliteStore, epoch: i64, amount: &str, ref_id: Option<&str>) {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) \
             VALUES (?, 'opening', ?, ?, 't')",
        )
        .bind(epoch)
        .bind(amount)
        .bind(ref_id)
        .execute(&s.pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn corrupt_stored_values_fail_closed() {
        // Each store passes the session check, so only decoding the row can refuse it.
        let bad_amount = opened().await;
        raw(&bad_amount, 1, "not-a-number", None).await;
        assert_eq!(
            bad_amount.ledger_current_epoch().await,
            Err(RepoError::Corrupt)
        );
        let bad_ref = opened().await;
        raw(&bad_ref, 1, "1", Some("xyz")).await;
        assert_eq!(
            bad_ref.ledger_current_epoch().await,
            Err(RepoError::Corrupt)
        );
        let big_epoch = forged(4_294_967_296).await;
        assert_eq!(
            big_epoch.ledger_current_epoch().await,
            Err(RepoError::Corrupt)
        );
    }

    async fn audit_count(s: &SqliteStore) -> usize {
        s.audit_read_all().await.unwrap().len()
    }

    #[tokio::test]
    async fn new_epoch_failures_store_nothing() {
        let s = opened().await;
        let (d, c) = (test_reset_draft(2), test_chain);
        // Invalid line, stale epoch and a jumped epoch: refused, no ledger line, no audit row.
        assert_eq!(
            s.ledger_new_epoch(&entry(2, "", "9", None), 1, &d, c).await,
            Err(RepoError::Other)
        );
        for e in [1, 3] {
            assert_eq!(
                s.ledger_new_epoch(&entry(e, "opening", "9", None), 1, &d, c)
                    .await,
                Err(RepoError::Conflict)
            );
        }
        // An audit row that cannot be appended rolls the epoch line back too.
        let mut huge = d.clone();
        huge.payload = "x".repeat(1_000_000);
        assert_eq!(
            s.ledger_new_epoch(&entry(2, "opening", "9", None), 1, &huge, c)
                .await,
            Err(RepoError::TooLarge)
        );
        let cur = s.ledger_current_epoch().await.unwrap();
        assert_eq!((cur.len(), cur[0].epoch), (1, 1));
        assert_eq!(audit_count(&s).await, 1);
        // The epoch counter at u32::MAX cannot advance (no wrap).
        let o = forged(i64::from(u32::MAX)).await;
        assert_eq!(
            o.ledger_new_epoch(&entry(u32::MAX, "opening", "1", None), 1, &d, c)
                .await,
            Err(RepoError::Conflict)
        );
        assert_eq!((line_count(&o).await, audit_count(&o).await), (1, 1));
    }

    #[tokio::test]
    async fn racing_resets_one_wins_and_writes_one_audit_row() {
        let s = store().await;
        let draft = test_reset_draft(1);
        let o = entry(1, "opening", "9", None);
        let (first, second) = tokio::join!(
            s.ledger_new_epoch(&o, 0, &draft, test_chain),
            s.ledger_new_epoch(&o, 0, &draft, test_chain)
        );
        assert_eq!(u8::from(first.is_ok()) + u8::from(second.is_ok()), 1);
        assert_eq!(first.and(second), Err(RepoError::Conflict), "the loser");
        assert_eq!(audit_count(&s).await, 1);
        assert_eq!(s.ledger_current_epoch().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn sql_checks_back_the_app_caps() {
        let s = store().await;
        let ins = |kind: String, ts: String| {
            sqlx::query(
                "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (1, ?, '-1', ?)",
            )
            .bind(kind)
            .bind(ts)
            .execute(&s.pool)
        };
        // Every kind outside the four known ones is refused, at any length.
        for len in [0, MAX_KIND, MAX_KIND + 1] {
            let got = ins("k".repeat(len), "t".into()).await;
            let err = got.expect_err("kind").to_string();
            assert!(err.contains("paper_ledger unknown kind"), "{len}: {err}");
        }
        let over = ins("charge".into(), "t".repeat(MAX_TS + 1)).await;
        assert!(over.expect_err("ts").to_string().contains("CHECK"));
        assert!(ins("charge".into(), "t".repeat(MAX_TS)).await.is_ok());
    }

    #[tokio::test]
    async fn caps_and_empty_batch() {
        let s = store().await;
        assert_eq!(s.ledger_append_many(&[]).await, Err(RepoError::Other));
        let long = entry(1, &"k".repeat(MAX_KIND + 1), "1", None);
        assert_eq!(s.ledger_append(&long).await, Err(RepoError::TooLarge));
        // The shape rule refuses an empty kind too, so the line check is asked directly.
        let empty = entry(1, "", "1", None);
        assert_eq!(check(&empty), Err(RepoError::Other));
    }

    #[tokio::test]
    async fn new_epoch_keeps_old_entries_and_is_append_only() {
        let s = opened().await;
        let n = s
            .ledger_new_epoch(
                &entry(2, "opening", "9", None),
                1,
                &test_reset_draft(2),
                test_chain,
            )
            .await
            .unwrap();
        assert_eq!(n, 2);
        assert_eq!(audit_count(&s).await, 2);
        let cur = s.ledger_current_epoch().await.unwrap();
        assert_eq!(cur.len(), 1);
        assert_eq!(cur[0].epoch, 2);
        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM paper_ledger")
            .fetch_one(&s.pool)
            .await
            .unwrap();
        assert_eq!(total, 2);
        assert!(
            sqlx::query("DELETE FROM paper_ledger")
                .execute(&s.pool)
                .await
                .is_err()
        );
        assert!(
            sqlx::query("UPDATE paper_ledger SET kind = 'x'")
                .execute(&s.pool)
                .await
                .is_err()
        );
    }

    /// A debit or credit is plain decimal text: a point needs a digit each side, and only one.
    #[tokio::test]
    async fn amount_sign_trigger_refuses_malformed_decimal_text() {
        let s = store().await;
        let ins = |kind: &'static str, amount: &'static str| {
            let sql = match kind {
                "sell" => {
                    "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist, symbol, qty, product) \
                     VALUES (1, ?, ?, 't', 'INFY', 1, 'cnc')"
                }
                _ => "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (1, ?, ?, 't')",
            };
            sqlx::query(sql).bind(kind).bind(amount).execute(&s.pool)
        };
        ins("charge", "-0.5").await.expect("debit control");
        ins("sell", "0.5").await.expect("credit control");
        for (kind, amount) in [
            ("charge", "-.5"),
            ("charge", "-1.2.3"),
            ("charge", "-1."),
            ("sell", ".5"),
            ("sell", "1.2.3"),
            ("sell", "1."),
        ] {
            let err = ins(kind, amount).await.expect_err(amount).to_string();
            let why = "paper_ledger amount sign invalid";
            assert!(err.contains(why), "{kind} {amount}: {err}");
        }
    }

    async fn raw_ts(s: &SqliteStore, ts: &str) {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (1, 'charge', '-1', ?)",
        )
        .bind(ts)
        .execute(&s.pool)
        .await
        .unwrap();
    }

    /// `n` rows dated `ts`, ids appended after the existing ones.
    async fn bulk(s: &SqliteStore, n: usize, ts: &str) {
        sqlx::query(
            "WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < ?) \
             INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) \
             SELECT 1, 'charge', '-1', ? FROM c",
        )
        .bind(i64::try_from(n).unwrap())
        .bind(ts)
        .execute(&s.pool)
        .await
        .unwrap();
    }

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 25).unwrap()
    }

    /// RISK-176-2: the tail is rechecked inside the write transaction. The epoch number is
    /// right in every refused call, so only the tail check can refuse it.
    #[tokio::test]
    async fn new_epoch_refuses_a_tail_that_is_not_the_ledger_tail() {
        let s = opened().await;
        let judged = s.ledger_lines_since(day()).await.unwrap().tail;
        let fill = pair(entry(1, "charge", "-1", None));
        s.ledger_append_many(&fill).await.unwrap();
        let (next, d) = (entry(2, "opening", "9", None), test_reset_draft(2));
        // Moved by an append; `Initial` (0) on a non-empty ledger; a tail ahead of the ledger.
        for stale in [judged, 0, 4] {
            assert_eq!(
                s.ledger_new_epoch(&next, stale, &d, test_chain).await,
                Err(RepoError::Conflict),
                "tail {stale}"
            );
        }
        assert_eq!((line_count(&s).await, audit_count(&s).await), (3, 1));
        assert_eq!(s.ledger_new_epoch(&next, 3, &d, test_chain).await, Ok(2));
    }

    /// An unreadable tail is never taken as "empty": nothing is written.
    #[tokio::test]
    async fn new_epoch_with_a_negative_tail_is_corrupt() {
        let s = store().await;
        // 0012 refuses such a key now; a database written before it can still hold one.
        sqlx::query("DROP TRIGGER paper_ledger_key_positive")
            .execute(&s.pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO paper_ledger (id, epoch, kind, amount, ts_ist) \
             VALUES (-1, 1, 'opening', '1', 't')",
        )
        .execute(&s.pool)
        .await
        .unwrap();
        attest(&s, 1).await;
        // The session check passes, so only the tail can refuse.
        assert_eq!(s.ledger_current_epoch().await.map(|l| l.len()), Ok(1));
        let (next, d) = (entry(2, "opening", "9", None), test_reset_draft(2));
        assert_eq!(
            s.ledger_new_epoch(&next, 0, &d, test_chain).await,
            Err(RepoError::Corrupt)
        );
        assert_eq!((line_count(&s).await, audit_count(&s).await), (1, 1));
        assert_eq!(s.ledger_lines_since(day()).await, Err(RepoError::Corrupt));
    }

    #[tokio::test]
    async fn lines_since_spans_epochs_in_id_order_with_openings_and_the_tail() {
        let s = store().await;
        let empty = s.ledger_lines_since(day()).await.unwrap();
        assert_eq!((empty.lines, empty.tail), (Vec::new(), 0));
        let s = opened().await;
        let [charge, trade] = pair(entry(1, "charge", "-1.25", Some(7)));
        let fill = [charge.clone(), trade.clone()];
        s.ledger_append_many(&fill).await.unwrap();
        s.ledger_new_epoch(
            &entry(2, "opening", "9", None),
            3,
            &test_reset_draft(2),
            test_chain,
        )
        .await
        .unwrap();
        let all = s.ledger_lines_since(NaiveDate::MIN).await.unwrap();
        assert_eq!(
            all.lines,
            [
                entry(1, "opening", "5", None),
                charge,
                trade,
                entry(2, "opening", "9", None),
            ]
        );
        assert_eq!(all.tail, 4);
        // A day after every row: nothing matches, but the tail is still the ledger's.
        let none = s.ledger_lines_since(NaiveDate::MAX).await.unwrap();
        assert_eq!((none.lines, none.tail), (Vec::new(), 4));
    }

    #[tokio::test]
    async fn lines_since_drops_only_well_formed_ist_rows_dated_before_the_day() {
        let dropped = [
            "2026-11-24T23:59:59+05:30",
            "2026-11-24T23:59:59.999999999+05:30",
            "2020-01-01T09:15:00+05:30",
        ];
        let kept = [
            "2026-11-25T00:00:00+05:30",
            "2026-11-26T09:15:00.5+05:30",
            "2020-01-01T09:15:00Z",
            "2020-01-01T09:15:00+00:00",
            "2020-01-01T09:15:00+0530",
            "2020-02-30T09:15:00+05:30",
            "2020-13-01T09:15:00+05:30",
            "2020-01-01T29:15:00+05:30",
            "2020-01-01+05:30",
            "2020-01-01T09:15:00+05:30 ",
            "garbage",
            "",
        ];
        // The real opening line of epoch 1 is dated before the day, so it is dropped too.
        let s = opened().await;
        for ts in dropped.iter().chain(&kept) {
            raw_ts(&s, ts).await;
        }
        let got = s.ledger_lines_since(day()).await.unwrap();
        let ts: Vec<_> = got.lines.iter().map(|l| &l.ts_ist_rfc3339).collect();
        assert_eq!(ts, kept);
        assert_eq!(got.tail, (dropped.len() + kept.len()) as u64 + 1);
    }

    #[tokio::test]
    async fn lines_since_over_the_cap_is_too_large_never_truncated() {
        let s = opened().await;
        // Rows before the day do not count towards the cap; the read spans many pages.
        bulk(&s, 1_500, "2020-01-01T09:15:00+05:30").await;
        bulk(&s, MAX_SINCE, "2026-11-25T09:15:00+05:30").await;
        let got = s.ledger_lines_since(day()).await.unwrap();
        assert_eq!((got.lines.len(), got.tail), (MAX_SINCE, 11_501));
        raw_ts(&s, "2026-11-25T09:16:00+05:30").await;
        assert_eq!(s.ledger_lines_since(day()).await, Err(RepoError::TooLarge));
    }

    #[tokio::test]
    async fn lines_since_read_errors_are_errors_never_an_empty_list() {
        // A corrupt row fails the read even when its date would have dropped it.
        let s = opened().await;
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) \
             VALUES (1, 'charge', '-99999999999999999999999999999999999999', \
             '2020-01-01T09:15:00+05:30')",
        )
        .execute(&s.pool)
        .await
        .unwrap();
        assert_eq!(s.ledger_lines_since(day()).await, Err(RepoError::Corrupt));
        let gone = opened().await;
        sqlx::query("DROP TABLE paper_ledger")
            .execute(&gone.pool)
            .await
            .unwrap();
        assert_eq!(gone.ledger_lines_since(day()).await, Err(RepoError::Other));
        // TS-178-1: the tail read still works here, so only the row-page fetch can fail.
        let renamed = opened().await;
        sqlx::query("ALTER TABLE paper_ledger RENAME COLUMN ts_ist TO gone")
            .execute(&renamed.pool)
            .await
            .unwrap();
        assert_eq!(
            renamed.ledger_lines_since(day()).await,
            Err(RepoError::Other)
        );
        let closed = opened().await;
        closed.pool.close().await;
        assert_eq!(
            closed.ledger_lines_since(day()).await,
            Err(RepoError::Unavailable)
        );
    }

    /// The tail and the rows are one snapshot: appends racing the read never split them.
    #[tokio::test]
    async fn lines_since_tail_matches_its_rows_while_appends_race() {
        let s = opened().await;
        let fill = pair(entry(1, "charge", "-1", None));
        for _ in 0..25 {
            let (read, wrote) = tokio::join!(
                s.ledger_lines_since(NaiveDate::MIN),
                s.ledger_append_many(&fill)
            );
            wrote.unwrap();
            let read = read.unwrap();
            assert_eq!(read.tail, read.lines.len() as u64);
        }
    }

    /// AC-53: the bound check and the rows are one snapshot: an append racing the read gives
    /// the lines at the bound or `OverBound`, never more lines than the bound.
    #[tokio::test]
    async fn all_sessions_bound_and_rows_one_snapshot_while_appends_race() {
        let s = opened().await;
        let fill = pair(entry(1, "charge", "-1", None));
        for bound in (1..50).step_by(2) {
            let (read, wrote) =
                tokio::join!(s.ledger_all_sessions(bound), s.ledger_append_many(&fill));
            wrote.unwrap();
            match read.unwrap() {
                AllSessions::Lines { lines, .. } => assert_eq!(lines.len(), bound),
                AllSessions::OverBound { session } => assert_eq!(session, 1),
            }
        }
    }

    /// Opens each session in turn by hand: an opening line of 5 and its `opened` event.
    async fn sessions(epochs: &[i64]) -> SqliteStore {
        let s = store().await;
        for &epoch in epochs {
            raw(&s, epoch, "5", None).await;
            attest(&s, epoch).await;
        }
        s
    }

    /// AC-53: active is the latest event's session (2 then 1 gives 1), every line of every
    /// session comes back in id order with each field, and an empty ledger is active 0.
    #[tokio::test]
    async fn ledger_all_sessions_returns_active_and_all_lines() {
        let empty = Ok(AllSessions::Lines {
            active: 0,
            lines: vec![],
        });
        assert_eq!(store().await.ledger_all_sessions(3).await, empty);
        let s = sessions(&[2, 1]).await;
        let (one, two) = (
            pair(entry(1, "charge", "-2", Some(7))),
            pair(entry(1, "charge", "-3", Some(8))),
        );
        s.ledger_append_many(&one).await.unwrap();
        raw(&s, 2, "6", Some("9")).await;
        s.ledger_append_many(&two).await.unwrap();
        let opening = |epoch, amt, r| LedgerEntry {
            ts_ist_rfc3339: "t".into(),
            ..entry(epoch, "opening", amt, r)
        };
        let (first, mid) = (
            vec![opening(2, "5", None), opening(1, "5", None)],
            vec![opening(2, "6", Some(9))],
        );
        let lines = [first, one.to_vec(), mid, two.to_vec()].concat();
        assert_eq!(
            s.ledger_all_sessions(9).await,
            Ok(AllSessions::Lines { active: 1, lines })
        );
    }

    /// AC-53, CR-T12: the bound is per session (any session, not the active one or the total):
    /// at the bound it reads, one over names that session, and two over name the lowest.
    #[tokio::test]
    async fn restore_read_bound_is_per_session() {
        let s = sessions(&[1, 2, 3]).await;
        for epoch in [1, 1, 2, 2] {
            raw(&s, epoch, "1", None).await;
        }
        let read = s.ledger_all_sessions(3).await.unwrap();
        assert!(matches!(read, AllSessions::Lines { active: 3, ref lines } if lines.len() == 7));
        raw(&s, 2, "1", None).await;
        assert_eq!(
            s.ledger_all_sessions(3).await,
            Ok(AllSessions::OverBound { session: 2 })
        );
        raw(&s, 1, "1", None).await;
        assert_eq!(
            s.ledger_all_sessions(3).await,
            Ok(AllSessions::OverBound { session: 1 })
        );
    }

    /// AC-53, L9: one undecodable row in a non-active session, or lines of a session with no
    /// `opened` event, fail the whole read as `Corrupt`; never a partial set.
    #[tokio::test]
    async fn ledger_all_sessions_corrupt_row_fails_whole_read() {
        let bad_row = sessions(&[1, 2]).await;
        raw(&bad_row, 1, "not-a-number", None).await;
        let no_event = sessions(&[1]).await;
        raw(&no_event, 2, "5", None).await;
        for s in [bad_row, no_event] {
            assert_eq!(s.ledger_all_sessions(9).await, Err(RepoError::Corrupt));
        }
    }
}
