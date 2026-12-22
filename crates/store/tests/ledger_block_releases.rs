//! F10 slice 10 / 5a3c acceptance (AC-82, AC-80 b): the owner's release of the ledger-refused
//! block on the new append-only `ledger_block_releases` table (migration 0018).
//!
//! Names assumed: `LedgerBlockRepo::release(&self, actor, reason, through_id, at_ns, audit: &AuditDraft,
//! chain: ChainFn)` on `SqliteStore` (tech lead 2026-12-22: the engine builds the draft; a draft of
//! another kind or other `through_id` is `InvalidArgument("audit")` before any query); core pub consts
//! `LEDGER_BLOCK_RELEASE_ACTOR` (= "owner") and `LEDGER_BLOCK_RELEASE_REASON_MAX` (= 200 chars,
//! name assumed); a refused reason is `InvalidArgument("reason")`, a refused actor
//! `InvalidArgument("actor")` (tech lead 2026-12-22); a stale `through_id`, a release with no
//! raise and a repeat release are `RepoError::Conflict`; a release row whose audit row does not
//! match makes `get` answer `Err(RepoError::Corrupt)`; the audit payload is JSON with a number
//! `through_id` and a string `reason`, audit actor = the owner constant; table columns `id`, `through_id`,
//! `actor`, `reason`, `at_ns`, `audit_seq` (the actor stored as given); trigger messages say
//! "`ledger_block_releases` is append-only".
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::path::Path;

use bazaar_core::ports::{
    AuditDraft, LEDGER_BLOCK_RELEASE_ACTOR, LEDGER_BLOCK_RELEASE_REASON_MAX, LedgerBlockRepo,
    RepoError,
};
use bazaar_store::SqliteStore;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{AssertSqlSafe, SqlitePool};
use std::sync::{Arc, Mutex};

const OWNER: &str = LEDGER_BLOCK_RELEASE_ACTOR;

/// Not the production hash: these stores are opened without chain verification.
fn chain(prev: &[u8; 32], seq: u64, _: &AuditDraft) -> [u8; 32] {
    let mut h = *prev;
    h[0] = u8::try_from(seq % 251).unwrap();
    h
}

/// The audit draft the engine builds: kind `ledger_block_released`, payload `through_id` + `reason`.
fn draft(reason: &str, through_id: i64) -> AuditDraft {
    AuditDraft {
        ts_ist_rfc3339: "2026-03-02T09:00:00+05:30".into(),
        actor: OWNER.into(),
        kind: "ledger_block_released".into(),
        payload: serde_json::json!({"through_id": through_id, "reason": reason}).to_string(),
    }
}

async fn raw_pool(path: &Path) -> SqlitePool {
    let opts = SqliteConnectOptions::new().filename(path);
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .unwrap()
}

async fn run(pool: &SqlitePool, sql: &str) -> Result<u64, String> {
    sqlx::query(AssertSqlSafe(sql.to_owned()))
        .execute(pool)
        .await
        .map(|r| r.rows_affected())
        .map_err(|e| e.to_string())
}

async fn count(pool: &SqlitePool, table: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Every column of every row of `table` as one text line each, whatever the column names are.
async fn dump(pool: &SqlitePool, table: &str) -> Vec<String> {
    let cols: Vec<String> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT name FROM pragma_table_info('{table}')"
    )))
    .fetch_all(pool)
    .await
    .unwrap();
    let expr = cols
        .iter()
        .map(|c| format!("quote({c})"))
        .collect::<Vec<_>>()
        .join(" || ' ' || ");
    sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT {expr} FROM {table} ORDER BY rowid"
    )))
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Everything a refused release must leave alone: block events, releases, audit rows.
async fn world(pool: &SqlitePool) -> (Vec<String>, Vec<String>, Vec<String>) {
    (
        dump(pool, "ledger_block_events").await,
        dump(pool, "ledger_block_releases").await,
        dump(pool, "audit_log").await,
    )
}

async fn fresh() -> (tempfile::TempDir, std::path::PathBuf, SqliteStore) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let s = SqliteStore::open(&path).await.unwrap();
    (dir, path, s)
}

/// AC-82: the release is a row with its audit row, `get` answers down, the block events are
/// untouched, and all of it survives closing and reopening the same file.
#[tokio::test]
async fn owner_release_lowers_block_and_survives_restart() {
    let (_dir, path, s) = fresh().await;
    s.raise(7, "stale_epoch", 1_000).await.unwrap();
    s.raise(8, "charges", 2_000).await.unwrap();
    assert_eq!(s.get().await, Ok(true));
    let raw = raw_pool(&path).await;
    let events = dump(&raw, "ledger_block_events").await;
    let audit_before = count(&raw, "audit_log").await;

    assert_eq!(
        s.release(
            OWNER,
            "checked the books",
            2,
            5_000,
            &draft("checked the books", 2),
            chain
        )
        .await,
        Ok(())
    );
    assert_eq!(s.get().await, Ok(false), "down once released");
    drop(s);
    let s = SqliteStore::open(&path).await.unwrap();
    assert_eq!(s.get().await, Ok(false), "stays down after a restart");

    // The release row: every field as given; its audit_seq links one audit row of the new kind.
    let rows: Vec<(i64, String, String, i64, i64)> = sqlx::query_as(
        "SELECT through_id, actor, reason, at_ns, audit_seq FROM ledger_block_releases",
    )
    .fetch_all(&raw)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let (through_id, actor, reason, at_ns, audit_seq) = rows[0].clone();
    assert_eq!(
        (through_id, actor.as_str(), reason.as_str(), at_ns),
        (2, OWNER, "checked the books", 5_000)
    );
    assert_eq!(
        count(&raw, "audit_log").await,
        audit_before + 1,
        "one audit row"
    );
    let (kind, audit_actor, payload): (String, String, String) =
        sqlx::query_as("SELECT kind, actor, payload FROM audit_log WHERE seq = ?")
            .bind(audit_seq)
            .fetch_one(&raw)
            .await
            .unwrap();
    assert_eq!(kind, "ledger_block_released");
    assert_eq!(audit_actor, OWNER);
    let p: serde_json::Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(p["through_id"], serde_json::json!(through_id), "{payload}");
    assert_eq!(p["reason"], serde_json::json!(reason), "{payload}");
    // No raise row was touched, none added.
    assert_eq!(dump(&raw, "ledger_block_events").await, events);
}

/// AC-82: a raise after the release puts the block up again, and that survives a restart; a
/// later release must name the new highest id.
#[tokio::test]
async fn raise_after_release_blocks_again() {
    let (_dir, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    s.release(OWNER, "first look", 1, 20, &draft("first look", 1), chain)
        .await
        .unwrap();
    assert_eq!(s.get().await, Ok(false));
    s.raise(2, "charges", 30).await.unwrap();
    assert_eq!(
        s.get().await,
        Ok(true),
        "a raise above through_id blocks again"
    );
    drop(s);
    let s = SqliteStore::open(&path).await.unwrap();
    assert_eq!(s.get().await, Ok(true), "still up after a restart");
    // The old view (through_id 1) no longer matches the highest raise id (2).
    assert_eq!(
        s.release(OWNER, "old view", 1, 40, &draft("old view", 1), chain)
            .await,
        Err(RepoError::Conflict)
    );
    assert_eq!(s.get().await, Ok(true));
    s.release(OWNER, "second look", 2, 50, &draft("second look", 2), chain)
        .await
        .unwrap();
    assert_eq!(s.get().await, Ok(false));
    // Not "any release lowers it for good": a third raise is up again, with two releases kept.
    s.raise(3, "corrupt", 60).await.unwrap();
    assert_eq!(s.get().await, Ok(true));
    let raw = raw_pool(&path).await;
    assert_eq!(count(&raw, "ledger_block_releases").await, 2);
    // The clock stepped back: a raise stamped BEFORE the release's at_ns still blocks;
    // `get` decides by ids, never by time.
    s.release(OWNER, "third look", 3, 70, &draft("third look", 3), chain)
        .await
        .unwrap();
    assert_eq!(s.get().await, Ok(false));
    s.raise(4, "charges", 5).await.unwrap();
    assert_eq!(s.get().await, Ok(true), "older at_ns, higher id: up");
    drop(s);
    let s = SqliteStore::open(&path).await.unwrap();
    assert_eq!(s.get().await, Ok(true), "up after a re-open too");
}

/// AC-82: only the exact current highest raise id releases; every other view, a release with no
/// raise and a repeat release are `Conflict` and write nothing (no release row, no audit row).
#[tokio::test]
async fn release_with_stale_through_id_is_refused() {
    let (_dir, path, s) = fresh().await;
    let raw = raw_pool(&path).await;

    // No raise at all.
    let before = world(&raw).await;
    for id in [0, 1, -1] {
        assert_eq!(
            s.release(OWNER, "nothing", id, 5, &draft("nothing", id), chain)
                .await,
            Err(RepoError::Conflict),
            "{id}"
        );
    }
    assert_eq!(world(&raw).await, before, "no raise: nothing written");

    // Two raises: below, above, zero and negative are all stale; only 2 is current.
    s.raise(1, "no_position", 10).await.unwrap();
    s.raise(2, "charges", 20).await.unwrap();
    let before = world(&raw).await;
    for id in [1, 3, 0, -1, i64::MAX] {
        assert_eq!(
            s.release(OWNER, "stale", id, 30, &draft("stale", id), chain)
                .await,
            Err(RepoError::Conflict),
            "{id}"
        );
        assert_eq!(world(&raw).await, before, "{id}: nothing written");
        assert_eq!(s.get().await, Ok(true), "{id}: block stays up");
    }

    // A repeat of an applied release (block already down, no raise above) is refused as well.
    s.release(OWNER, "ok", 2, 40, &draft("ok", 2), chain)
        .await
        .unwrap();
    let before = world(&raw).await;
    assert_eq!(
        s.release(OWNER, "again", 2, 50, &draft("again", 2), chain)
            .await,
        Err(RepoError::Conflict)
    );
    assert_eq!(
        world(&raw).await,
        before,
        "duplicate release writes nothing"
    );
    assert_eq!(count(&raw, "ledger_block_releases").await, 1);
}

/// AC-82 / L4 / L13: the reason is 1..=200 characters of text; empty, 201, control characters
/// and newlines are refused and nothing is written; 1 and 200 characters (counted as chars, not
/// bytes) pass.
#[tokio::test]
async fn release_reason_refuses_control_chars() {
    let (_dir, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    let raw = raw_pool(&path).await;
    let before = world(&raw).await;
    assert_eq!(LEDGER_BLOCK_RELEASE_REASON_MAX, 200);
    let too_long = "x".repeat(LEDGER_BLOCK_RELEASE_REASON_MAX + 1);
    let too_long_wide = "\u{20b9}".repeat(LEDGER_BLOCK_RELEASE_REASON_MAX + 1);
    let bad: Vec<&str> = vec![
        "",
        &too_long,
        &too_long_wide,
        "a\nb",
        "a\rb",
        "a\tb",
        "a\u{0}b",
        "a\u{7f}b",
        "a\u{1b}[31mb",
        "\n",
        "a\u{85}b",
        "a\u{2028}b",
    ];
    for reason in bad {
        assert_eq!(
            s.release(OWNER, reason, 1, 20, &draft(reason, 1), chain)
                .await,
            Err(RepoError::InvalidArgument("reason")),
            "{reason:?}"
        );
        assert_eq!(world(&raw).await, before, "{reason:?}: nothing written");
        assert_eq!(s.get().await, Ok(true));
    }
    // Boundaries pass, each on its own store (a pass lowers the block).
    for ok in [
        "x".to_owned(),
        "x".repeat(LEDGER_BLOCK_RELEASE_REASON_MAX),
        "\u{20b9}".repeat(LEDGER_BLOCK_RELEASE_REASON_MAX),
        "é".repeat(LEDGER_BLOCK_RELEASE_REASON_MAX),
        "reason with spaces".to_owned(),
    ] {
        let (_d, _p, s) = fresh().await;
        s.raise(1, "no_position", 10).await.unwrap();
        assert_eq!(
            s.release(OWNER, &ok, 1, 20, &draft(&ok, 1), chain).await,
            Ok(()),
            "{} chars",
            ok.chars().count()
        );
        assert_eq!(s.get().await, Ok(false));
    }
}

/// AC-82 (C6): UPDATE, DELETE and REPLACE on the release table are refused by name and leave
/// every row as it was; the block stays down.
#[tokio::test]
async fn ledger_block_releases_append_only() {
    let (_dir, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    s.release(OWNER, "one", 1, 20, &draft("one", 1), chain)
        .await
        .unwrap();
    s.raise(2, "charges", 30).await.unwrap();
    s.release(OWNER, "two", 2, 40, &draft("two", 2), chain)
        .await
        .unwrap();
    let raw = raw_pool(&path).await;
    let before = world(&raw).await;
    assert_eq!(before.1.len(), 2);

    for sql in [
        "UPDATE ledger_block_releases SET reason = 'edited'",
        "UPDATE ledger_block_releases SET reason = reason",
        "UPDATE ledger_block_releases SET through_id = 99 WHERE rowid = 1",
        "DELETE FROM ledger_block_releases",
        "DELETE FROM ledger_block_releases WHERE rowid = 2",
    ] {
        let err = run(&raw, sql).await.expect_err(sql);
        assert!(
            err.contains("ledger_block_releases is append-only"),
            "{sql}: {err}"
        );
        assert_eq!(world(&raw).await, before, "{sql}");
    }
    // A REPLACE on a used key would delete the old row without the DELETE trigger.
    let replace = "INSERT OR REPLACE INTO ledger_block_releases \
         (id, through_id, actor, reason, at_ns, audit_seq) VALUES (1, 9, 'owner', 'x', 1, 1)";
    let _ = run(&raw, replace).await;
    let _ = run(&raw, &replace.replace("INSERT OR REPLACE", "REPLACE")).await;
    assert_eq!(
        world(&raw).await,
        before,
        "a REPLACE must not rewrite a release"
    );
    let plain = "INSERT INTO ledger_block_releases \
         (id, through_id, actor, reason, at_ns, audit_seq) VALUES (1, 9, 'owner', 'x', 1, 1)";
    let err = run(&raw, plain).await.expect_err("key reuse");
    assert!(err.contains("append-only"), "{err}");
    assert_eq!(s.get().await, Ok(false));
}

/// AC-82 (C6): the table has the named columns, all NOT NULL, and the 0017 table keeps its
/// columns and its three append-only triggers (0017 is never edited).
#[tokio::test]
async fn release_table_shape_and_block_events_untouched() {
    let (_dir, path, _s) = fresh().await;
    let raw = raw_pool(&path).await;
    let cols: Vec<(String, i64)> = sqlx::query_as(
        "SELECT name, \"notnull\" FROM pragma_table_info('ledger_block_releases') ORDER BY name",
    )
    .fetch_all(&raw)
    .await
    .unwrap();
    for must in ["actor", "at_ns", "audit_seq", "reason", "through_id"] {
        let c = cols.iter().find(|(n, _)| n == must);
        assert!(c.is_some(), "{must}: {cols:?}");
        assert_eq!(c.map(|c| c.1), Some(1), "{must} is NOT NULL");
    }
    let events_cols: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM pragma_table_info('ledger_block_events') ORDER BY cid",
    )
    .fetch_all(&raw)
    .await
    .unwrap();
    assert_eq!(events_cols, ["id", "order_id", "rule", "actor", "at_ns"]);
    let triggers: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'trigger' \
         AND tbl_name = 'ledger_block_events' ORDER BY name",
    )
    .fetch_all(&raw)
    .await
    .unwrap();
    assert_eq!(
        triggers,
        [
            "ledger_block_events_no_delete",
            "ledger_block_events_no_replace",
            "ledger_block_events_no_update"
        ]
    );
}

/// AC-82 (C1): the release row and its audit row are one transaction. An audit write that fails
/// leaves no release row and the block up; a release-row write that fails leaves no audit row.
#[tokio::test]
async fn release_row_and_audit_row_are_all_or_nothing() {
    let (_dir, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    let raw = raw_pool(&path).await;
    // Audit insert fails.
    run(
        &raw,
        "CREATE TRIGGER t_audit_fail BEFORE INSERT ON audit_log \
         WHEN NEW.kind = 'ledger_block_released' BEGIN SELECT RAISE(ABORT, 'audit down'); END",
    )
    .await
    .unwrap();
    let before = world(&raw).await;
    assert!(
        s.release(
            OWNER,
            "will not stick",
            1,
            20,
            &draft("will not stick", 1),
            chain
        )
        .await
        .is_err()
    );
    assert_eq!(
        world(&raw).await,
        before,
        "no release row without its audit row"
    );
    assert_eq!(s.get().await, Ok(true), "block still up");
    run(&raw, "DROP TRIGGER t_audit_fail").await.unwrap();

    // Release-row insert fails.
    run(
        &raw,
        "CREATE TRIGGER t_rel_fail BEFORE INSERT ON ledger_block_releases \
         BEGIN SELECT RAISE(ABORT, 'releases down'); END",
    )
    .await
    .unwrap();
    assert!(
        s.release(
            OWNER,
            "will not stick",
            1,
            20,
            &draft("will not stick", 1),
            chain
        )
        .await
        .is_err()
    );
    assert_eq!(
        world(&raw).await,
        before,
        "no audit row without its release row"
    );
    assert_eq!(s.get().await, Ok(true));
    run(&raw, "DROP TRIGGER t_rel_fail").await.unwrap();

    // With both healthy, the same call lands: one release row, one audit row.
    s.release(
        OWNER,
        "now it sticks",
        1,
        20,
        &draft("now it sticks", 1),
        chain,
    )
    .await
    .unwrap();
    assert_eq!(count(&raw, "ledger_block_releases").await, 1);
    assert_eq!(
        count(&raw, "audit_log").await,
        i64::try_from(before.2.len()).unwrap() + 1
    );
}

/// AC-82 (Q1 ruling, C5): only the fixed owner constant may release. Another actor, an empty one
/// and a differently cased one each give `InvalidArgument("actor")` with nothing written, even
/// when the `through_id` is current; the 0018 CHECK refuses a raw row with actor `engine`.
#[tokio::test]
async fn release_actor_is_owner_only() {
    let (_dir, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    let raw = raw_pool(&path).await;
    let before = world(&raw).await;
    for actor in ["engine", "", "Owner", "owner ", "OWNER", "user", "owner\n"] {
        assert_eq!(
            s.release(
                actor,
                "valid reason",
                1,
                20,
                &draft("valid reason", 1),
                chain
            )
            .await,
            Err(RepoError::InvalidArgument("actor")),
            "{actor:?}"
        );
        assert_eq!(world(&raw).await, before, "{actor:?}: nothing written");
    }
    assert_eq!(s.get().await, Ok(true));
    // A bad reason and a bad actor together: the actor is named first (both are refused).
    assert!(matches!(
        s.release("engine", "", 1, 20, &draft("", 1), chain).await,
        Err(RepoError::InvalidArgument(_))
    ));
    // The table's own CHECK, below the adapter.
    let err = run(
        &raw,
        "INSERT INTO ledger_block_releases (through_id, actor, reason, at_ns, audit_seq) \
         VALUES (1, 'engine', 'x', 1, 1)",
    )
    .await
    .expect_err("actor engine");
    assert!(err.contains("CHECK constraint failed"), "{err}");
    assert_eq!(world(&raw).await, before);
    // The constant itself passes.
    assert_eq!(
        s.release(
            LEDGER_BLOCK_RELEASE_ACTOR,
            "ok",
            1,
            30,
            &draft("ok", 1),
            chain
        )
        .await,
        Ok(())
    );
}

/// Raw audit row (the chain is not under test here): `(seq, kind, payload)`.
async fn plant_audit(pool: &SqlitePool, seq: i64, kind: &str, payload: &str) {
    sqlx::query(
        "INSERT INTO audit_log (seq, ts_ist, actor, kind, payload, prev_hash, hash) \
         VALUES (?, 't', 'owner', ?, ?, zeroblob(32), zeroblob(32))",
    )
    .bind(seq)
    .bind(kind)
    .bind(payload)
    .execute(pool)
    .await
    .unwrap();
}

/// AC-82 (Q3): `get` never says down for a release row without a matching audit row. Raises 1
/// and 2; a raw release through 2 whose `audit_seq` names (a) no row, (b) a row of another kind,
/// (c) a `ledger_block_released` row whose payload `through_id` is 1, each answer exactly
/// `Err(Corrupt)`. The control (matching kind and `through_id`) answers down, so the setup is not
/// vacuous.
#[tokio::test]
async fn forged_release_without_its_audit_row_keeps_block_up() {
    let released = |through: i64| format!("{{\"through_id\":{through},\"reason\":\"forged\"}}");
    for (name, plant, want) in [
        ("no audit row", None, Err(RepoError::Corrupt)),
        (
            "other kind",
            Some(("kill_switch_released", released(2))),
            Err(RepoError::Corrupt),
        ),
        (
            "other through_id",
            Some(("ledger_block_released", released(1))),
            Err(RepoError::Corrupt),
        ),
        (
            "control: matching row",
            Some(("ledger_block_released", released(2))),
            Ok(false),
        ),
    ] {
        let (_dir, path, s) = fresh().await;
        s.raise(1, "no_position", 10).await.unwrap();
        s.raise(2, "charges", 20).await.unwrap();
        let raw = raw_pool(&path).await;
        let seq = 1;
        if let Some((kind, payload)) = plant {
            plant_audit(&raw, seq, kind, &payload).await;
        }
        run(
            &raw,
            &format!(
                "INSERT INTO ledger_block_releases (through_id, actor, reason, at_ns, audit_seq) \
                 VALUES (2, 'owner', 'forged', 30, {seq})"
            ),
        )
        .await
        .unwrap();
        assert_eq!(s.get().await, want, "{name}");
        drop(s);
        let s = SqliteStore::open(&path).await.unwrap();
        assert_eq!(s.get().await, want, "{name}: after a re-open");
    }
}

/// AC-82 (0017 never edited, C6): the applied checksum of version 17 equals the checksum of the
/// 0017 file; its three triggers still refuse UPDATE, DELETE and a plain `REPLACE INTO` on a used
/// key by name after 0018 is applied, and the rows stay as they were.
/// SHA-384 of `0017_ledger_block_events.sql` at main (risk-guardian T6): pinned, not read back.
const PINNED_0017: &str = "7ba80f0197023914aa91a2f9c8937e3041d64a2bc748a341acaa6bb18862846fe1468a1dbab46b7b12462aa82acce177";

#[tokio::test]
async fn migration_0017_is_unedited_and_its_triggers_still_refuse() {
    use sha2::{Digest, Sha384};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("0017_")
        })
        .expect("0017 file");
    let on_disk = Sha384::digest(std::fs::read(&file).unwrap()).to_vec();
    let sum: Vec<u8> = (0..PINNED_0017.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&PINNED_0017[i..i + 2], 16).unwrap())
        .collect();
    assert_eq!(on_disk, sum, "0017 file edited (differs from main)");
    let (_d, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    s.raise(2, "charges", 20).await.unwrap();
    let raw = raw_pool(&path).await;
    let applied: Vec<u8> =
        sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version = 17")
            .fetch_one(&raw)
            .await
            .unwrap();
    assert_eq!(applied, sum, "0017 was edited");
    let eighteen: i64 =
        sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations WHERE version = 18")
            .fetch_one(&raw)
            .await
            .unwrap();
    assert_eq!(eighteen, 1, "0018 applied");
    let before = dump(&raw, "ledger_block_events").await;
    for sql in [
        "UPDATE ledger_block_events SET rule = 'edited'",
        "DELETE FROM ledger_block_events",
        "REPLACE INTO ledger_block_events (id, order_id, rule, actor, at_ns) \
         VALUES (1, '9', 'charges', 'engine', 5)",
    ] {
        let err = run(&raw, sql).await.expect_err(sql);
        assert!(
            err.contains("ledger_block_events is append-only"),
            "{sql}: {err}"
        );
        assert_eq!(dump(&raw, "ledger_block_events").await, before, "{sql}");
    }
}

/// AC-82 (Q4, C1): a raise that lands after the owner's view but before the release's check is
/// never released unseen. A raw connection holds the write lock with a new raise (id 3) while a
/// release naming id 2 is in flight; once the raw side commits, the release answers `Conflict`,
/// writes nothing and the block stays up. A read-then-write over two connections would pass
/// this check only by luck of timing: it would release id 3 unseen.
#[tokio::test]
async fn raise_between_check_and_insert_gives_conflict() {
    let (_dir, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    s.raise(2, "charges", 20).await.unwrap();
    let s = std::sync::Arc::new(s);
    let raw = raw_pool(&path).await;
    let mut conn = raw.acquire().await.unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ledger_block_events (order_id, rule, actor, at_ns) \
         VALUES ('9', 'charges', 'engine', 30)",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    let task = {
        let s = std::sync::Arc::clone(&s);
        tokio::spawn(async move {
            s.release(OWNER, "saw id 2", 2, 40, &draft("saw id 2", 2), chain)
                .await
        })
    };
    // Let the release run into the held write lock, then let the raise land.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    sqlx::query("COMMIT").execute(&mut *conn).await.unwrap();
    drop(conn);
    assert_eq!(task.await.unwrap(), Err(RepoError::Conflict));
    assert_eq!(count(&raw, "ledger_block_releases").await, 0);
    assert_eq!(s.get().await, Ok(true), "raise 3 was never released");
}

/// AC-82 (T10): only `store/src/ledger_block.rs` writes or reads `ledger_block_releases` in SQL;
/// no other production source of any crate names the table (the migration registration names the
/// `.sql` file only), and the store adapter has no literal reason bound (the core constant is the
/// one source, L10).
#[test]
fn only_the_block_adapter_names_the_release_table() {
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for c in std::fs::read_dir(&crates).unwrap() {
        let src = c.unwrap().path().join("src");
        if src.is_dir() {
            walk(&src, &mut files);
        }
    }
    let adapter = crates
        .join("store/src/ledger_block.rs")
        .canonicalize()
        .unwrap();
    assert!(files.iter().any(|f| f.canonicalize().unwrap() == adapter));
    let code = |src: &str| -> String {
        src.split("#[cfg(test)]")
            .next()
            .unwrap()
            .lines()
            .map(|l| l.split("//").next().unwrap().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut hits = Vec::new();
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap();
        let named = code(&src)
            .lines()
            .any(|l| l.contains("ledger_block_releases") && !l.contains(".sql"));
        if named && f.canonicalize().unwrap() != adapter {
            hits.push(f.display().to_string());
        }
    }
    assert_eq!(
        hits,
        Vec::<String>::new(),
        "only the adapter names the table"
    );
    let adapter_src = code(&std::fs::read_to_string(&adapter).unwrap());
    assert!(
        adapter_src.contains("ledger_block_releases"),
        "the scan reads the adapter"
    );
    assert!(
        !adapter_src.contains("200"),
        "no literal reason bound in the adapter"
    );
}

/// Tech lead 2026-12-22: a draft of another kind or another `through_id` is refused as
/// `InvalidArgument("audit")` before any query: nothing written, the block stays up.
#[tokio::test]
async fn release_refuses_a_mismatched_audit_draft() {
    let (_d, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    let raw = raw_pool(&path).await;
    let before = world(&raw).await;
    let mut other_kind = draft("ok", 1);
    other_kind.kind = "paper_reset".into();
    let wrong_id = draft("ok", 2);
    let mut no_id = draft("ok", 1);
    no_id.payload = r#"{"reason":"ok"}"#.into();
    let mut junk = draft("ok", 1);
    junk.payload = "not json".into();
    for (name, d) in [
        ("other kind", other_kind),
        ("other through_id", wrong_id),
        ("no through_id", no_id),
        ("not json", junk),
    ] {
        assert_eq!(
            s.release(OWNER, "ok", 1, 20, &d, chain).await,
            Err(RepoError::InvalidArgument("audit")),
            "{name}"
        );
        assert_eq!(s.get().await, Ok(true), "{name}");
        assert_eq!(world(&raw).await, before, "{name}: nothing written");
    }
    // A matching draft passes.
    assert_eq!(
        s.release(OWNER, "ok", 1, 20, &draft("ok", 1), chain).await,
        Ok(())
    );
}

#[derive(Clone, Default)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for LogBuf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuf {
    type Writer = LogBuf;
    fn make_writer(&'a self) -> LogBuf {
        self.clone()
    }
}

/// RG T9 / security: the store logs at most the reason's length, never its text, for an accepted
/// release and for every refusal (captured at TRACE). Needs `tracing-subscriber` in
/// `[dev-dependencies]` of `crates/store` (workspace dep, no new package).
#[tokio::test]
async fn release_reason_text_is_never_logged_by_the_store() {
    const MARK: &str = "LEAK-MARKER-5a3c-store";
    let buf = LogBuf::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _g = tracing::subscriber::set_default(sub);
    let (_d, _path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    let bad_ctl = format!("{MARK}\n");
    let long = format!("{MARK}{}", "x".repeat(LEDGER_BLOCK_RELEASE_REASON_MAX));
    let _ = s
        .release(OWNER, &bad_ctl, 1, 20, &draft(&bad_ctl, 1), chain)
        .await;
    let _ = s
        .release(OWNER, &long, 1, 20, &draft(&long, 1), chain)
        .await;
    let _ = s
        .release("engine", MARK, 1, 20, &draft(MARK, 1), chain)
        .await;
    let _ = s.release(OWNER, MARK, 9, 20, &draft(MARK, 9), chain).await;
    let mut other = draft(MARK, 1);
    other.kind = "x".into();
    let _ = s.release(OWNER, MARK, 1, 20, &other, chain).await;
    assert_eq!(
        s.release(OWNER, MARK, 1, 20, &draft(MARK, 1), chain).await,
        Ok(())
    );
    let _ = s.release(OWNER, MARK, 1, 30, &draft(MARK, 1), chain).await;
    let out = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(
        !out.contains("LEAK-MARKER"),
        "reason text in the log: {out}"
    );
}
