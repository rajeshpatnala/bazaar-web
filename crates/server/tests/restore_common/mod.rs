//! Shared set-up for the F10 slice 10 / 3a and 3b acceptance tests: the production `runtime::start` over a
//! temp SQLite file, a temp config dir with the fixture calendar and charges, and a pipeline with a
//! passing fake gate around the runtime's own paper executor (so every order is really approved).
//! Nothing binds; there is no broker or feed.
#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unused_async_trait_impl
)]

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::clock::Clock;
use bazaar_core::config::{CalendarConfig, RiskConfig, load, parse_str};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{
    ApprovalDecision, AuditDraft, AuditRepo, InstrumentRepo, LedgerEntry, LedgerFill,
    PaperLedgerRepo, QuoteSnapshot, QuoteSource, SourceError,
};
use bazaar_core::testutil::FakeClock;
use bazaar_execution::audit::chain_hash;
use bazaar_execution::executor::{ApprovedOrder, ExecAck, ExecError, Executor};
use bazaar_execution::killswitch::{EngageCounter, KillSwitch, ReleaseError};
use bazaar_execution::pipeline::{
    GateOutcome, GatePort, Guarded, Pipeline, PipelineConfig, PipelineHandle,
};
use bazaar_execution::types::{IntentId, OrderIntent, OrderKind, Product};
use bazaar_paper::cost_pool::replay::{ReplayLine, replay_pools};
use bazaar_paper::executor::TickOutcome;
use bazaar_paper::fill::Tick;
use bazaar_paper::restore::RestoreError;
use bazaar_risk::types::Side;
use bazaar_server::runtime::{Driver, Paper, Runtime, StartError, start};
use bazaar_server::state::AlarmBoard;
use bazaar_store::SqliteStore;
use chrono::{DateTime, Duration, NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

const RISK: &str = include_str!("../../../../fixtures/config/risk.toml");

/// Days used by the tests (Friday, Monday, Tuesday; all trading days in the fixture calendar).
pub const FRI: (u32, u32) = (11, 27);
pub const MON: (u32, u32) = (11, 30);
pub const TUE: (u32, u32) = (12, 1);

pub fn d(s: &str) -> Decimal {
    s.parse().expect("decimal literal")
}

/// The fixture calendar closes at 14:00, so the paper square-off moves to 13:30.
fn risk() -> String {
    let out = RISK.replace("15:15", "13:30");
    assert!(out.contains("13:30"), "square-off replace was a no-op");
    out
}

pub fn stamp((month, day): (u32, u32)) -> String {
    format!("2026-{month:02}-{day:02}T10:30:00+05:30")
}

fn instrument(token: u64, symbol: &str) -> Instrument {
    Instrument {
        instrument_token: token,
        exchange_token: token,
        tradingsymbol: symbol.into(),
        name: symbol.into(),
        exchange: Exchange::Nse,
        instrument_type: InstrumentType::Equity,
        segment: "NSE".into(),
        expiry: None,
        strike: None,
        tick_size: d("0.05"),
        lot_size: 1,
    }
}

pub struct Env {
    _data: tempfile::TempDir,
    cfg: tempfile::TempDir,
    pub db: PathBuf,
    pub clock: Arc<FakeClock>,
}

impl Env {
    /// A database whose first start was on Friday 27 Nov: session 1 holds its opening line only.
    /// The clock is then at Tuesday 1 Dec 10:30, and the instrument master (ABC, XYZ) is fresh.
    pub async fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let cfg = tempfile::tempdir().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        std::fs::copy(
            root.join("fixtures/config/calendar.toml"),
            cfg.path().join("calendar.toml"),
        )
        .unwrap();
        std::fs::copy(
            root.join("crates/cli/tests/fixtures/charges.toml"),
            cfg.path().join("charges.toml"),
        )
        .unwrap();
        std::fs::write(
            cfg.path().join("watchlists.toml"),
            "schema_version = 1\nverified_on = \"2026-01-05\"\nsource = \"test\"\n\
             [[watchlist]]\nname = \"w\"\nsymbols = [\"ABC\",\"XYZ\"]\n",
        )
        .unwrap();
        let db = data.path().join("x.db");
        let mut env = Self {
            _data: data,
            cfg,
            db,
            clock: Arc::new(FakeClock::at(
                Kolkata
                    .with_ymd_and_hms(2026, FRI.0, FRI.1, 10, 30, 0)
                    .unwrap(),
            )),
        };
        drop(env.start_ok("first start").await);
        env.set_time(TUE, 10, 30);
        let store = env.store().await;
        store
            .upsert_instruments(
                &[instrument(1001, "ABC"), instrument(1002, "XYZ")],
                env.clock.now_ist().date_naive(),
            )
            .await
            .unwrap();
        env
    }

    /// Re-imports today's instrument master with these NSE equities. The watchlist stays ABC and
    /// XYZ, so any other symbol is in the master but on no watchlist.
    pub async fn import_master(&self, symbols: &[&str]) {
        let rows: Vec<Instrument> = (1001..)
            .zip(symbols)
            .map(|(token, symbol)| instrument(token, symbol))
            .collect();
        self.store()
            .await
            .upsert_instruments(&rows, self.clock.now_ist().date_naive())
            .await
            .unwrap();
    }

    /// Replaces the watchlists file with `body` (any text, so an unreadable one is possible).
    pub fn write_watchlists(&self, body: &str) {
        std::fs::write(self.cfg.path().join("watchlists.toml"), body).unwrap();
    }

    pub fn set_time(&mut self, (month, day): (u32, u32), h: u32, m: u32) {
        let at = Kolkata.with_ymd_and_hms(2026, month, day, h, m, 0).unwrap();
        self.clock = Arc::new(FakeClock::at(at));
    }

    pub async fn store(&self) -> SqliteStore {
        bazaar_cli::compose::open_store(&self.db).await.unwrap()
    }

    pub async fn raw(&self) -> SqlitePool {
        SqlitePool::connect_with(SqliteConnectOptions::new().filename(&self.db))
            .await
            .unwrap()
    }

    /// The production start.
    pub async fn boot(&self) -> Result<Runtime, StartError> {
        let calendar =
            MarketCalendar::from_config(&load::<CalendarConfig>(self.cfg.path()).unwrap());
        start(
            &self.db,
            &risk(),
            self.cfg.path(),
            self.clock.clone(),
            calendar,
        )
        .await
    }

    pub async fn start_ok(&self, case: &str) -> Runtime {
        match self.boot().await {
            Ok(rt) => rt,
            Err(e) => panic!("{case}: startup refused: {e}"),
        }
    }

    /// One fill through the store's own append: a charge line and its trade line in `session`.
    #[allow(clippy::too_many_arguments)]
    pub async fn fill(
        &self,
        session: u32,
        day: (u32, u32),
        buy: bool,
        symbol: &str,
        product: &str,
        qty: u32,
        price: &str,
        charge: &str,
    ) {
        let store = self.store().await;
        let ref_id = Some(u128::from(self.count().await.cast_unsigned()) + 500);
        let notional = d(price) * Decimal::from(qty);
        let line = |kind: &str, amount: Decimal, fill: Option<LedgerFill>| LedgerEntry {
            epoch: session,
            kind: kind.into(),
            amount,
            ref_id,
            ts_ist_rfc3339: stamp(day),
            fill,
        };
        let trade = line(
            if buy { "buy" } else { "sell" },
            if buy { -notional } else { notional },
            Some(LedgerFill {
                symbol: symbol.into(),
                qty,
                product: product.into(),
            }),
        );
        PaperLedgerRepo::append_many(&store, vec![line("charge", -d(charge), None), trade])
            .await
            .unwrap();
    }

    /// A line written past the repo's checks.
    pub async fn forge_line(&self, session: u32, kind: &str, amount: &str, day: (u32, u32)) {
        self.forge_unchecked(&format!(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) \
             VALUES ({session}, '{kind}', '{amount}', '900001', '{}')",
            stamp(day)
        ))
        .await;
    }

    /// An `opened` event with its audit row for `session`, which makes it the active one.
    pub async fn open_session_event(&self, session: u32) {
        let store = self.store().await;
        let draft = AuditDraft {
            ts_ist_rfc3339: stamp(TUE),
            actor: "tester".into(),
            kind: "paper_reset".into(),
            payload: format!("{{\"epoch\":{session}}}"),
        };
        let row = AuditRepo::append(&store, draft, chain_hash).await.unwrap();
        sqlx::query(
            "INSERT INTO paper_session_events (session, event, ts_ist, actor, audit_seq) \
             VALUES (?, 'opened', ?, 'a', ?)",
        )
        .bind(session)
        .bind(stamp(TUE))
        .bind(i64::try_from(row.seq).unwrap())
        .execute(&self.raw().await)
        .await
        .unwrap();
    }

    /// Adds `pairs` filler fills of one XYZ cnc share at Rs 1 (buy, sell, buy, ...) to `session`,
    /// two ledger lines each. An even number of pairs leaves no XYZ held.
    pub async fn filler(&self, session: u32, pairs: u32) {
        if pairs == 0 {
            return;
        }
        sqlx::query(
            "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i + 1 < ?1) \
             INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist, symbol, qty, product) \
             SELECT ?2, \
               CASE WHEN i % 2 = 0 THEN 'charge' WHEN (i / 2) % 2 = 0 THEN 'buy' ELSE 'sell' END, \
               CASE WHEN i % 2 = 0 THEN '-0.01' WHEN (i / 2) % 2 = 0 THEN '-1' ELSE '1' END, \
               CAST(1000000 + i / 2 AS TEXT), ?3, \
               CASE WHEN i % 2 = 1 THEN 'XYZ' END, \
               CASE WHEN i % 2 = 1 THEN 1 END, \
               CASE WHEN i % 2 = 1 THEN 'cnc' END \
             FROM n ORDER BY i",
        )
        .bind(i64::from(pairs) * 2)
        .bind(session)
        .bind(stamp(TUE))
        .execute(&self.raw().await)
        .await
        .unwrap();
    }

    /// Fills `session` up to exactly `lines` ledger lines.
    pub async fn fill_to(&self, session: u32, lines: i64) {
        let have = self.lines_in(session).await;
        let more = lines - have;
        assert!(more >= 0 && more % 2 == 0, "{have} -> {lines}: pairs only");
        self.filler(session, u32::try_from(more / 2).unwrap()).await;
        assert_eq!(self.lines_in(session).await, lines);
    }

    pub async fn lines_in(&self, session: u32) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM paper_ledger WHERE epoch = ?")
            .bind(session)
            .fetch_one(&self.raw().await)
            .await
            .unwrap()
    }

    pub async fn count(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM paper_ledger")
            .fetch_one(&self.raw().await)
            .await
            .unwrap()
    }

    /// Every ledger row as text, plus the audit, session event and order row counts.
    pub async fn rows(&self) -> (Vec<String>, i64, i64, i64) {
        let pool = self.raw().await;
        let ledger = sqlx::query_scalar(
            "SELECT id || '|' || epoch || '|' || kind || '|' || amount || '|' || \
             ifnull(ref_id, '-') || '|' || ts_ist || '|' || ifnull(symbol, '-') || '|' || \
             ifnull(qty, '-') || '|' || ifnull(product, '-') FROM paper_ledger ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let (audit, events, orders): (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM audit_log), \
             (SELECT COUNT(*) FROM paper_session_events), (SELECT COUNT(*) FROM orders)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        (ledger, audit, events, orders)
    }

    /// Restart must be refused with `StartError::Restore` carrying the error `rule` accepts,
    /// writing nothing, and the start after that must be refused the same way (never retried into
    /// an empty book).
    pub async fn assert_refused(&self, case: &str, rule: impl Fn(&RestoreError) -> bool) {
        let before = self.rows().await;
        for attempt in ["start", "second start"] {
            match self.boot().await {
                Err(StartError::Restore(e)) => {
                    assert!(
                        rule(&e),
                        "{case}, {attempt}: refused by another rule: {e:?}"
                    );
                }
                Err(e) => panic!("{case}, {attempt}: not a restore refusal: {e:?}"),
                Ok(_) => panic!("{case}, {attempt}: startup was not refused"),
            }
            assert_eq!(self.rows().await, before, "{case}: a refused start wrote");
        }
    }

    /// Runs `sql` with the ledger's insert checks off, then puts them back.
    pub async fn forge_unchecked(&self, sql: &str) {
        let pool = self.raw().await;
        let triggers: Vec<(String, String)> = sqlx::query_as(
            "SELECT name, sql FROM sqlite_master WHERE type = 'trigger' \
             AND tbl_name = 'paper_ledger' AND sql LIKE '%BEFORE INSERT%'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_ne!(triggers.len(), 0);
        for (name, _) in &triggers {
            sqlx::query(sqlx::AssertSqlSafe(format!("DROP TRIGGER {name}")))
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::query(sqlx::AssertSqlSafe(sql.to_string()))
            .execute(&pool)
            .await
            .unwrap();
        for (_, create) in triggers {
            sqlx::query(sqlx::AssertSqlSafe(create))
                .execute(&pool)
                .await
                .unwrap();
        }
    }

    /// (qty, share cost, unsold buy charges) the stored ledger replays to for one pool.
    pub async fn pool(&self, symbol: &str, product: &str) -> (u32, Decimal, Decimal) {
        let lines = PaperLedgerRepo::current_epoch(&self.store().await)
            .await
            .unwrap();
        let replay = lines.iter().map(|l| ReplayLine {
            session: l.epoch,
            kind: &l.kind,
            amount: l.amount,
            ref_id: l.ref_id,
            ts_ist_rfc3339: &l.ts_ist_rfc3339,
            symbol: l.fill.as_ref().map(|f| f.symbol.as_str()),
            qty: l.fill.as_ref().map(|f| f.qty),
            product: l.fill.as_ref().map(|f| f.product.as_str()),
        });
        let today: NaiveDate = self.clock.now_ist().date_naive();
        let replayed = replay_pools(replay, today).expect("stored ledger replays");
        let (_, pool) = replayed
            .pools
            .iter()
            .find(|(k, _)| k.symbol == symbol && k.product.as_str() == product)
            .expect("pool");
        (pool.qty(), pool.cost(), pool.unsold_charges())
    }

    pub async fn cash(&self) -> Decimal {
        PaperLedgerRepo::current_epoch(&self.store().await)
            .await
            .unwrap()
            .iter()
            .map(|l| l.amount)
            .sum()
    }

    /// One tick, one second after the clock's now, delivered to the executor.
    pub async fn tick(&self, paper: &Paper, symbol: &str, price: &str, volume: u32) -> TickOutcome {
        let t = self.next_tick(symbol, price, volume);
        paper.on_tick(&t).await
    }

    pub fn next_tick(&self, symbol: &str, price: &str, volume: u32) -> Tick {
        self.clock.advance(Duration::seconds(1));
        Tick {
            symbol: symbol.into(),
            price: d(price),
            volume: volume.into(),
            lower_circuit: None,
            upper_circuit: None,
            at: self.clock.now_ist(),
        }
    }

    pub fn driver(&self, rt: &Runtime) -> (Driver, AlarmBoard) {
        let alarms = AlarmBoard::new();
        let driver = Driver::new(
            rt.paper.clone(),
            rt.handle.clone(),
            alarms.clone(),
            self.clock.clone(),
        );
        (driver, alarms)
    }

    /// A pipeline around the runtime's paper executor with a gate that passes everything, so the
    /// executor's own checks are the only thing that can refuse.
    pub async fn desk(&self, rt: &Runtime) -> Desk {
        let risk: RiskConfig = parse_str(&risk()).unwrap();
        let sent = Arc::new(Mutex::new(None));
        let exec = Send {
            paper: rt.paper.clone(),
            sent: sent.clone(),
            store: rt.store.clone(),
            clock: self.clock.clone(),
        };
        let mut pipe = Pipeline::new(
            exec,
            Arc::new(PassGate),
            Quote(self.clock.clone()),
            Arc::new(rt.store.clone()),
            rt.store.clone(),
            PipelineConfig::from_section(&risk.execution),
            self.clock.clone(),
        );
        pipe.reload().await.unwrap();
        Desk {
            handle: pipe.spawn(),
            clock: self.clock.clone(),
            sent,
            next: 1,
        }
    }
}

struct PassGate;
impl GatePort for PassGate {
    fn gate(&self, _: &OrderIntent, _: Option<&QuoteSnapshot>) -> GateOutcome {
        GateOutcome::Pass {
            risk_inr: Decimal::ONE,
        }
    }
}

struct Quote(Arc<FakeClock>);
impl QuoteSource for Quote {
    async fn quote(&self, _: &str) -> Result<QuoteSnapshot, SourceError> {
        Ok(QuoteSnapshot {
            last: d("100"),
            lower_circuit: None,
            upper_circuit: None,
            bar_volume: None,
            at_ist_rfc3339: self.0.now_ist().to_rfc3339(),
        })
    }
}

type Sent = Arc<Mutex<Option<Result<(), ExecError>>>>;

/// Hands approved orders to the paper executor and keeps its answer.
struct Send {
    paper: Arc<Paper>,
    sent: Sent,
    store: SqliteStore,
    clock: Arc<FakeClock>,
}

impl Executor for Send {
    async fn place(&self, order: &ApprovedOrder) -> Result<ExecAck, ExecError> {
        let out = self.paper.place(order).await;
        *self.sent.lock().unwrap() = Some(out.as_ref().map(|_| ()).map_err(Clone::clone));
        out
    }
}

impl Guarded for Send {
    async fn peek(&self, _: &OrderIntent, _: DateTime<Tz>) -> Result<(), ExecError> {
        Ok(())
    }
    async fn engage(&self, _: &str, _: &str) -> Result<(), ExecError> {
        Ok(())
    }
    async fn release(&self, _: &str, _: &str) -> Result<(), ReleaseError> {
        Ok(())
    }
    async fn release_if(&self, _: &str, _: &str, _: &str) -> Result<(), ReleaseError> {
        Ok(())
    }
    fn engage_counter(&self) -> Arc<EngageCounter> {
        KillSwitch::new(
            self.store.clone(),
            self.clock.clone(),
            "RELEASE KILL SWITCH".into(),
            true,
        )
        .expect("test kill switch")
        .engage_counter()
    }
    fn latch_flag(&self) -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }
}

pub struct Desk {
    handle: PipelineHandle,
    clock: Arc<FakeClock>,
    sent: Sent,
    next: u128,
}

impl Desk {
    /// Submits and approves one day limit order; returns what the paper executor answered.
    pub async fn order(
        &mut self,
        side: Side,
        symbol: &str,
        product: Product,
        qty: u32,
        limit: &str,
    ) -> Result<(), ExecError> {
        let id = IntentId(7_000 + self.next);
        self.next += 1;
        let intent = OrderIntent {
            id,
            symbol: symbol.into(),
            side,
            qty,
            kind: OrderKind::Limit(d(limit)),
            product,
            reduce_only: side == Side::Sell,
            created_at: self.clock.now_ist(),
        };
        let queued = self.handle.submit(intent).await.unwrap();
        assert_eq!(format!("{queued:?}"), "Queued");
        self.clock.advance(Duration::seconds(1));
        let outcome = self
            .handle
            .decide(id, ApprovalDecision::Approve, "owner")
            .await;
        self.sent
            .lock()
            .unwrap()
            .take()
            .unwrap_or_else(|| panic!("the order never reached the executor: {outcome:?}"))
    }
}
