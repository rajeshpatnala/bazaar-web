//! F10 slice 10 / 2d acceptance (AC-21): a fill or opening that replay would refuse is never
//! written. `PaperAccount` runs over a real file `SqliteStore`, wrapped only to log which port
//! calls reach it.
//!
//! Every bound comes from `cost_pool::replay`. Each refusal has its control: the same fill at
//! the limit is accepted. Cash always covers the refused fill, so the bound is the only reason.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bazaar_core::ports::{
    AuditDraft, ChainFn, LedgerEntry, LedgerSince, PaperLedgerRepo, RepoError, SourceError,
};
use bazaar_core::testutil::FakeClock;
use bazaar_paper::account::{
    AccountError, Balances, ChargeSource, FillBooking, PaperAccount, RefuseAll, ResetGuard,
    ResetReason, ResetRequest, ResetRule,
};
use bazaar_paper::cost_pool::PoolError;
use bazaar_paper::cost_pool::replay::{
    LineFault, MAX_LINE_AMOUNT, MAX_POOL_AMOUNT, MAX_POOL_QTY, MAX_SCALE, ReplayLine, Replayed,
    replay_pools,
};
use bazaar_store::SqliteStore;
use chrono::{NaiveDate, TimeZone};
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

/// The real store, logging the calls the bound check must come before.
#[derive(Clone)]
struct Spy {
    store: SqliteStore,
    calls: Arc<Mutex<Vec<&'static str>>>,
    /// While set, `current_epoch` fails.
    fail_read: Arc<AtomicBool>,
}

impl Spy {
    fn log(&self, call: &'static str) {
        self.calls.lock().unwrap().push(call);
    }
    fn count(&self, call: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| **c == call)
            .count()
    }
}

impl PaperLedgerRepo for Spy {
    async fn append(&self, entry: LedgerEntry) -> Result<(), RepoError> {
        self.log("append");
        PaperLedgerRepo::append(&self.store, entry).await
    }
    async fn append_many(&self, entries: Vec<LedgerEntry>) -> Result<(), RepoError> {
        self.log("append_many");
        PaperLedgerRepo::append_many(&self.store, entries).await
    }
    async fn current_epoch(&self) -> Result<Vec<LedgerEntry>, RepoError> {
        self.log("current_epoch");
        if self.fail_read.load(Ordering::SeqCst) {
            return Err(RepoError::Unavailable);
        }
        PaperLedgerRepo::current_epoch(&self.store).await
    }
    async fn lines_since(&self, day: NaiveDate) -> Result<LedgerSince, RepoError> {
        self.log("lines_since");
        PaperLedgerRepo::lines_since(&self.store, day).await
    }
    async fn new_epoch(
        &self,
        opening: LedgerEntry,
        expected_tail: u64,
        audit: AuditDraft,
        chain: ChainFn,
    ) -> Result<u32, RepoError> {
        self.log("new_epoch");
        PaperLedgerRepo::new_epoch(&self.store, opening, expected_tail, audit, chain).await
    }
}

/// A charge the test sets before each fill.
#[derive(Clone)]
struct Charge(Arc<Mutex<Decimal>>);
impl ChargeSource for Charge {
    fn charge(
        &self,
        _: &str,
        _: bool,
        _: u32,
        _: Decimal,
        _: &str,
    ) -> Result<Decimal, SourceError> {
        Ok(*self.0.lock().unwrap())
    }
}

/// Allows a reset, having judged the ledger tail it is given.
struct AllowAt(u64);
impl ResetGuard for AllowAt {
    fn check(&self) -> impl Future<Output = Result<u64, ResetRule>> + Send {
        std::future::ready(Ok(self.0))
    }
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// The smallest amount at the allowed scale, and one digit finer.
fn tick() -> Decimal {
    Decimal::new(1, MAX_SCALE)
}
fn too_fine() -> Decimal {
    Decimal::new(1, MAX_SCALE + 1)
}

const FLAT: i64 = 20;
const START: &str = "1000000";

fn buy(symbol: &str, qty: u32, price: Decimal) -> FillBooking {
    FillBooking {
        ref_id: 7,
        symbol: symbol.into(),
        is_buy: true,
        qty,
        price,
        product: "cnc".into(),
        held_qty: 0,
    }
}

fn sell(symbol: &str, qty: u32, price: Decimal) -> FillBooking {
    FillBooking {
        is_buy: false,
        held_qty: qty,
        ..buy(symbol, qty, price)
    }
}

fn request(reason: ResetReason) -> ResetRequest {
    ResetRequest {
        reason,
        actor: "tester".into(),
    }
}

/// The refusal AC-21 adds, naming the replay rule the line would break.
fn bound(fault: LineFault) -> AccountError {
    AccountError::ReplayBound(fault)
}

/// (ledger lines, audit rows, session events)
type Counts = (i64, i64, i64);

struct Book {
    spy: Spy,
    raw: SqlitePool,
    charge: Charge,
    account: PaperAccount<Spy, Charge>,
}

fn account(spy: Spy, charge: Charge, start: Decimal) -> PaperAccount<Spy, Charge> {
    let now = chrono_tz::Asia::Kolkata.with_ymd_and_hms(2026, 12, 1, 10, 0, 0);
    PaperAccount::new(spy, charge, Arc::new(FakeClock::at(now.unwrap())), start)
}

impl Book {
    /// A file database with no session yet, and an account whose opening would be `start`.
    async fn empty(db: &Path, start: Decimal) -> Self {
        let store = SqliteStore::open(db).await.unwrap();
        let raw = SqlitePool::connect_with(SqliteConnectOptions::new().filename(db))
            .await
            .unwrap();
        let spy = Spy {
            store,
            calls: Arc::default(),
            fail_read: Arc::default(),
        };
        let charge = Charge(Arc::new(Mutex::new(Decimal::from(FLAT))));
        let account = account(spy.clone(), charge.clone(), start);
        Self {
            spy,
            raw,
            charge,
            account,
        }
    }

    async fn opened(db: &Path) -> Self {
        let book = Self::empty(db, d(START)).await;
        let req = request(ResetReason::Initial);
        assert_eq!(book.account.reset(&req, &RefuseAll).await, Ok(1));
        book
    }

    fn set_charge(&self, charge: Decimal) {
        *self.charge.0.lock().unwrap() = charge;
    }

    async fn counts(&self) -> Counts {
        sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM paper_ledger), (SELECT COUNT(*) FROM audit_log), \
             (SELECT COUNT(*) FROM paper_session_events)",
        )
        .fetch_one(&self.raw)
        .await
        .unwrap()
    }

    async fn lines(&self) -> Vec<LedgerEntry> {
        PaperLedgerRepo::current_epoch(&self.spy.store)
            .await
            .unwrap()
    }

    /// The stored active session replays, so the breaker and startup can still read it.
    async fn replayed(&self) -> Replayed {
        let lines = self.lines().await;
        let replayable = lines.iter().map(|e| ReplayLine {
            session: e.epoch,
            kind: &e.kind,
            amount: e.amount,
            ref_id: e.ref_id,
            ts_ist_rfc3339: &e.ts_ist_rfc3339,
            symbol: e.fill.as_ref().map(|f| f.symbol.as_str()),
            qty: e.fill.as_ref().map(|f| f.qty),
            product: e.fill.as_ref().map(|f| f.product.as_str()),
        });
        let today = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        replay_pools(replayable, today).expect("the stored ledger must replay")
    }

    /// (qty, cost, unsold charges) of the one pool of `symbol` and `product`.
    async fn pool(&self, symbol: &str, product: &str) -> (u32, Decimal, Decimal) {
        let replayed = self.replayed().await;
        let found: Vec<_> = replayed
            .pools
            .iter()
            .filter(|(k, _)| k.symbol == symbol && k.product.as_str() == product)
            .collect();
        assert_eq!(found.len(), 1, "{symbol} {product}");
        let pool = found[0].1;
        (pool.qty(), pool.cost(), pool.unsold_charges())
    }

    /// Booked: the funds check passes, then exactly the two lines are written, and cash and
    /// charges move by exactly these figures.
    async fn accepts(&self, case: &str, b: &FillBooking, charge: Decimal) {
        self.set_charge(charge);
        let before = self.account.balances().await.unwrap();
        let counts = self.counts().await;
        assert_eq!(self.account.check_funds(b).await, Ok(()), "{case}");
        let got = self.account.apply_fill(b).await;
        let notional = b.price * Decimal::from(b.qty);
        let signed = if b.is_buy { -notional } else { notional };
        let want = Balances {
            epoch: before.epoch,
            cash: before.cash + signed - charge,
            charges_paid: before.charges_paid + charge,
            entries: before.entries + 2,
        };
        assert_eq!(got, Ok(want), "{case}");
        assert_eq!(
            self.counts().await,
            (counts.0 + 2, counts.1, counts.2),
            "{case}"
        );
        let lines = self.lines().await;
        let pair = &lines[lines.len() - 2..];
        assert_eq!(
            (pair[0].amount, pair[1].amount),
            (-charge, signed),
            "{case}"
        );
        self.replayed().await;
    }

    /// `check_funds` and `apply_fill` both refuse with this replay fault, before
    /// `append_many` is called, with nothing written.
    async fn refuses(&self, case: &str, b: &FillBooking, charge: Decimal, fault: LineFault) {
        self.set_charge(charge);
        let before = (self.lines().await, self.counts().await);
        let balances = self.account.balances().await.unwrap();
        let needed = if b.is_buy {
            b.price * Decimal::from(b.qty) + charge
        } else {
            charge - b.price * Decimal::from(b.qty)
        };
        assert!(balances.cash >= needed, "{case}: setup, cash must cover it");
        let appends = (self.spy.count("append_many"), self.spy.count("append"));
        let checked = self.account.check_funds(b).await;
        assert_eq!(checked, Err(bound(fault)), "{case}: check_funds");
        let got = self.account.apply_fill(b).await;
        assert_eq!(got, Err(bound(fault)), "{case}");
        let after = (self.spy.count("append_many"), self.spy.count("append"));
        assert_eq!(after, appends, "{case}: refused before any append");
        assert_eq!((self.lines().await, self.counts().await), before, "{case}");
        assert_eq!(self.account.balances().await.unwrap(), balances, "{case}");
    }

    /// Raise cash past what one opening may hold: each round trip adds almost one line limit.
    async fn fund(&self, rounds: u32) {
        for _ in 0..rounds {
            let flat = Decimal::from(FLAT);
            self.accepts("fund buy", &buy("FUND", 1, Decimal::ONE), flat)
                .await;
            self.accepts("fund sell", &sell("FUND", 1, MAX_LINE_AMOUNT), flat)
                .await;
        }
    }
}

/// How many line-limit amounts fill one pool exactly.
fn lines_per_pool() -> u32 {
    assert!((MAX_POOL_AMOUNT % MAX_LINE_AMOUNT).is_zero());
    u32::try_from(MAX_POOL_AMOUNT / MAX_LINE_AMOUNT).unwrap()
}

#[tokio::test]
async fn fill_over_replay_bound_refused_before_append_leg_scale_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    let flat = Decimal::from(FLAT);
    let hundred = Decimal::ONE_HUNDRED;

    // The trade leg.
    book.accepts("shares to sell", &buy("INFY", 2, hundred), flat)
        .await;
    book.accepts(
        "sell price at scale",
        &sell("INFY", 1, hundred + tick()),
        flat,
    )
    .await;
    book.accepts("price at scale", &buy("INFY", 1, hundred + tick()), flat)
        .await;
    book.refuses(
        "price too fine",
        &buy("INFY", 1, hundred + too_fine()),
        flat,
        LineFault::TooPrecise,
    )
    .await;
    book.refuses(
        "sell price too fine",
        &sell("INFY", 1, hundred + too_fine()),
        flat,
        LineFault::TooPrecise,
    )
    .await;
    // As replay: trailing zeros carry no value.
    let mut padded = hundred + tick();
    padded.rescale(MAX_SCALE + 4);
    book.accepts("trailing zeros", &buy("INFY", 1, padded), flat)
        .await;
    // The bound is on the leg (price x qty), not on the price.
    book.accepts(
        "fine price, leg at scale",
        &buy("INFY", 10, hundred + too_fine()),
        flat,
    )
    .await;

    // The charge leg, on a fill whose trade leg is fine.
    book.accepts("charge at scale", &buy("INFY", 1, hundred), flat + tick())
        .await;
    book.refuses(
        "charge too fine",
        &buy("INFY", 1, hundred),
        flat + too_fine(),
        LineFault::TooPrecise,
    )
    .await;
    book.refuses(
        "sell charge too fine",
        &sell("INFY", 1, hundred),
        flat + too_fine(),
        LineFault::TooPrecise,
    )
    .await;
}

#[tokio::test]
async fn fill_over_replay_bound_refused_before_append_leg_amount_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    let flat = Decimal::from(FLAT);
    let over = [MAX_LINE_AMOUNT + tick(), MAX_LINE_AMOUNT + Decimal::ONE];
    book.accepts("shares to sell", &buy("INFY", 3, Decimal::ONE), flat)
        .await;

    // Sell: the trade leg.
    for price in over {
        book.refuses(
            "sell leg over",
            &sell("INFY", 1, price),
            flat,
            LineFault::AmountTooLarge,
        )
        .await;
    }
    book.accepts("sell leg at limit", &sell("INFY", 1, MAX_LINE_AMOUNT), flat)
        .await;
    // Sell: the charge leg. The proceeds cover it, so cash is not the reason.
    for charge in over {
        book.refuses(
            "sell charge over",
            &sell("INFY", 1, MAX_LINE_AMOUNT),
            charge,
            LineFault::AmountTooLarge,
        )
        .await;
    }
    book.accepts(
        "sell charge at limit",
        &sell("INFY", 1, MAX_LINE_AMOUNT),
        MAX_LINE_AMOUNT,
    )
    .await;

    // Buy: the trade leg and the charge leg, with cash for either.
    book.fund(2).await;
    // Price and quantity are each small enough; their product is over the line bound.
    let half_over = MAX_LINE_AMOUNT / Decimal::TWO + Decimal::ONE;
    book.refuses(
        "qty x price over",
        &buy("TCS", 2, half_over),
        flat,
        LineFault::AmountTooLarge,
    )
    .await;
    for amount in over {
        book.refuses(
            "buy leg over",
            &buy("TCS", 1, amount),
            flat,
            LineFault::AmountTooLarge,
        )
        .await;
        book.refuses(
            "buy charge over",
            &buy("TCS", 1, Decimal::ONE),
            amount,
            LineFault::AmountTooLarge,
        )
        .await;
    }
    book.accepts("buy leg at limit", &buy("TCS", 1, MAX_LINE_AMOUNT), flat)
        .await;
    book.accepts(
        "buy charge at limit",
        &buy("WIPRO", 1, Decimal::ONE),
        MAX_LINE_AMOUNT,
    )
    .await;
}

#[tokio::test]
async fn fill_over_replay_bound_refused_before_append_pool_qty_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("x.db");
    let book = Book::opened(&db).await;
    let flat = Decimal::from(FLAT);

    // One fill alone.
    book.refuses(
        "one fill over",
        &buy("INFY", MAX_POOL_QTY + 1, tick()),
        flat,
        LineFault::PoolTooLarge,
    )
    .await;
    // Reached over several fills: no single leg is near the limit on the last ones.
    book.accepts("first", &buy("INFY", MAX_POOL_QTY - 2, tick()), flat)
        .await;
    book.refuses(
        "pool + 3",
        &buy("INFY", 3, tick()),
        flat,
        LineFault::PoolTooLarge,
    )
    .await;
    book.accepts("limit - 1", &buy("INFY", 1, tick()), flat)
        .await;
    book.accepts("at limit", &buy("INFY", 1, tick()), flat)
        .await;
    book.refuses(
        "limit + 1",
        &buy("INFY", 1, tick()),
        flat,
        LineFault::PoolTooLarge,
    )
    .await;
    assert_eq!(book.pool("INFY", "cnc").await.0, MAX_POOL_QTY);

    // A pool is one symbol and one product.
    book.accepts("other symbol", &buy("TCS", 1, tick()), flat)
        .await;
    let mis = FillBooking {
        product: "mis".into(),
        ..buy("INFY", 1, tick())
    };
    book.accepts("other product", &mis, flat).await;

    // The pool comes from the ledger, not from this account's memory.
    let again = Book::empty(&db, d(START)).await;
    again
        .refuses(
            "after restart",
            &buy("INFY", 1, tick()),
            flat,
            LineFault::PoolTooLarge,
        )
        .await;

    // An exit from a full pool is never refused, and what it frees can be bought back: the
    // bound is on the replayed pool, not on the total ever bought.
    book.accepts("exit from full pool", &sell("INFY", 5, tick()), flat)
        .await;
    book.refuses(
        "freed + 1",
        &buy("INFY", 6, tick()),
        flat,
        LineFault::PoolTooLarge,
    )
    .await;
    book.accepts("freed", &buy("INFY", 5, tick()), flat).await;
    assert_eq!(book.pool("INFY", "cnc").await.0, MAX_POOL_QTY);
}

#[tokio::test]
async fn fill_over_replay_bound_refused_before_append_pool_cost_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    let flat = Decimal::from(FLAT);
    let n = lines_per_pool();
    book.fund(n + 1).await;

    for i in 1..n {
        book.accepts(&format!("cost {i}"), &buy("INFY", 1, MAX_LINE_AMOUNT), flat)
            .await;
    }
    // One tick short of the last full line, then the tick that lands exactly on the limit.
    book.accepts(
        "limit - tick",
        &buy("INFY", 1, MAX_LINE_AMOUNT - tick()),
        flat,
    )
    .await;
    book.refuses(
        "two ticks",
        &buy("INFY", 1, tick() + tick()),
        flat,
        LineFault::PoolTooLarge,
    )
    .await;
    book.accepts("at limit", &buy("INFY", 1, tick()), flat)
        .await;
    assert_eq!(book.pool("INFY", "cnc").await.1, MAX_POOL_AMOUNT);
    book.refuses(
        "limit + tick",
        &buy("INFY", 1, tick()),
        flat,
        LineFault::PoolTooLarge,
    )
    .await;
    book.refuses(
        "limit + 1",
        &buy("INFY", 1, Decimal::ONE),
        flat,
        LineFault::PoolTooLarge,
    )
    .await;
    book.accepts("other symbol", &buy("TCS", 1, Decimal::ONE), flat)
        .await;
    book.accepts("exit from full pool", &sell("INFY", 1, Decimal::ONE), flat)
        .await;
}

#[tokio::test]
async fn fill_over_replay_bound_refused_before_append_pool_charges_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    let n = lines_per_pool();
    book.fund(n + 1).await;

    // Cheap shares, huge charges: the share cost stays tiny, the unsold charges fill up.
    let one = buy("INFY", 1, Decimal::ONE);
    for i in 1..n {
        book.accepts(&format!("charges {i}"), &one, MAX_LINE_AMOUNT)
            .await;
    }
    book.accepts("limit - tick", &one, MAX_LINE_AMOUNT - tick())
        .await;
    book.refuses("two ticks", &one, tick() + tick(), LineFault::PoolTooLarge)
        .await;
    book.accepts("at limit", &one, tick()).await;
    assert_eq!(book.pool("INFY", "cnc").await.2, MAX_POOL_AMOUNT);
    book.refuses("limit + tick", &one, tick(), LineFault::PoolTooLarge)
        .await;
}

#[tokio::test]
async fn fill_over_replay_bound_reads_only_the_active_session_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    let flat = Decimal::from(FLAT);
    book.accepts("fill session 1", &buy("INFY", MAX_POOL_QTY, tick()), flat)
        .await;
    book.refuses(
        "session 1 full",
        &buy("INFY", 1, tick()),
        flat,
        LineFault::PoolTooLarge,
    )
    .await;

    let tail = u64::try_from(book.counts().await.0).unwrap();
    let req = request(ResetReason::OwnerRequested);
    assert_eq!(book.account.reset(&req, &AllowAt(tail)).await, Ok(2));

    book.accepts(
        "session 2 is empty",
        &buy("INFY", MAX_POOL_QTY, tick()),
        flat,
    )
    .await;
    book.refuses(
        "session 2 full",
        &buy("INFY", 1, tick()),
        flat,
        LineFault::PoolTooLarge,
    )
    .await;
}

/// One read of the active session serves both the funds check and the bound check.
#[tokio::test]
async fn fill_over_replay_bound_check_uses_one_read_before_append_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    book.spy.calls.lock().unwrap().clear();
    let b = buy("INFY", 1, Decimal::ONE_HUNDRED);
    book.account.apply_fill(&b).await.unwrap();
    let calls = book.spy.calls.lock().unwrap().clone();
    let append = calls.iter().position(|c| *c == "append_many").unwrap();
    assert_eq!(calls[..append], ["current_epoch"]);
}

/// Neither call writes anything: both are refused with the ledger error `want`.
async fn blocked(book: &Book, want: RepoError) {
    let before = book.counts().await;
    let b = buy("INFY", 1, Decimal::ONE_HUNDRED);
    let appends = book.spy.count("append_many");
    let got = book.account.apply_fill(&b).await;
    assert_eq!(got, Err(AccountError::Ledger(want)), "apply_fill");
    let checked = book.account.check_funds(&b).await;
    assert_eq!(checked, Err(AccountError::Ledger(want)), "check_funds");
    assert_eq!(book.spy.count("append_many"), appends);
    assert_eq!(book.counts().await, before);
}

/// An unreadable active session is never taken for an empty pool.
#[tokio::test]
async fn fill_over_replay_bound_failed_read_books_nothing_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    book.spy.fail_read.store(true, Ordering::SeqCst);
    blocked(&book, RepoError::Unavailable).await;
}

/// A trade line from before 0011 (no fill fields) cannot be replayed, so the pool is unknown:
/// a buy fails closed as a corrupt ledger, not as a bound refusal.
#[tokio::test]
async fn fill_over_replay_bound_unreplayable_session_blocks_a_buy_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    sqlx::query("DROP TRIGGER paper_ledger_trade_fill")
        .execute(&book.raw)
        .await
        .unwrap();
    for (kind, amount) in [("charge", "-20"), ("buy", "-100")] {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) \
             VALUES (1, ?, ?, '1', '2026-12-01T09:30:00+05:30')",
        )
        .bind(kind)
        .bind(amount)
        .execute(&book.raw)
        .await
        .unwrap();
    }
    assert_eq!(book.lines().await.len(), 3, "setup: the lines read back");
    blocked(&book, RepoError::Corrupt).await;
}

/// AC-22 one step wider: a stored amount that is not exact stops fills and resets.
#[tokio::test]
async fn ledger_amount_text_parsed_exactly_or_refused_blocks_the_account_ac22() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    sqlx::query(
        "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) \
         VALUES (1, 'charge', '-1.00000000000000000000000000001', '1', \
         '2026-12-01T09:30:00+05:30')",
    )
    .execute(&book.raw)
    .await
    .unwrap();
    blocked(&book, RepoError::Corrupt).await;
    let before = book.counts().await;
    let tail = u64::try_from(before.0).unwrap();
    let req = request(ResetReason::OwnerRequested);
    let got = book.account.reset(&req, &AllowAt(tail)).await;
    assert_eq!(got, Err(AccountError::Ledger(RepoError::Corrupt)));
    assert_eq!(book.spy.count("new_epoch"), 1, "only the first open");
    assert_eq!(book.counts().await, before);
}

/// Two fills that each fit alone but not together: exactly one is booked.
#[tokio::test]
async fn fill_over_replay_bound_two_at_once_books_one_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    let flat = Decimal::from(FLAT);
    book.accepts("room for one", &buy("INFY", MAX_POOL_QTY - 1, tick()), flat)
        .await;
    let b = buy("INFY", 1, tick());
    let (x, y) = tokio::join!(book.account.apply_fill(&b), book.account.apply_fill(&b));
    let (ok, refused) = if x.is_ok() { (x, y) } else { (y, x) };
    assert!(ok.is_ok(), "{ok:?}");
    assert_eq!(refused, Err(bound(LineFault::PoolTooLarge)));
    assert_eq!(book.counts().await.0, 5, "opening and two pairs");
    assert_eq!(book.pool("INFY", "cnc").await.0, MAX_POOL_QTY);
}

/// Openings replay refuses: over the line amount, or finer than the scale.
fn bad_openings() -> [(Decimal, LineFault); 3] {
    [
        (MAX_LINE_AMOUNT + tick(), LineFault::AmountTooLarge),
        (MAX_LINE_AMOUNT + Decimal::ONE, LineFault::AmountTooLarge),
        (d(START) + too_fine(), LineFault::TooPrecise),
    ]
}

#[tokio::test]
async fn opening_over_replay_bound_refused_ac21() {
    // A first open on an empty ledger.
    for (start, fault) in bad_openings() {
        let dir = tempfile::tempdir().unwrap();
        let book = Book::empty(&dir.path().join("x.db"), start).await;
        let req = request(ResetReason::Initial);
        let got = book.account.reset(&req, &RefuseAll).await;
        assert_eq!(got, Err(bound(fault)), "{start}");
        assert_eq!(book.spy.count("new_epoch"), 0, "{start}");
        assert_eq!(book.counts().await, (0, 0, 0), "{start}");
    }

    // A later reset: the open session stays, and stays active.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("x.db");
    let book = Book::opened(&db).await;
    let before = (book.lines().await, book.counts().await);
    for (start, fault) in bad_openings() {
        let other = Book::empty(&db, start).await;
        let tail = u64::try_from(before.1.0).unwrap();
        let req = request(ResetReason::OwnerRequested);
        let got = other.account.reset(&req, &AllowAt(tail)).await;
        assert_eq!(got, Err(bound(fault)), "{start}");
        assert_eq!(other.spy.count("new_epoch"), 0, "{start}");
        assert_eq!((book.lines().await, book.counts().await), before, "{start}");
    }
}

#[tokio::test]
async fn opening_over_replay_bound_limit_itself_is_accepted_ac21() {
    let mut padded = d(START) + tick();
    padded.rescale(MAX_SCALE + 4);
    for start in [MAX_LINE_AMOUNT, d(START) + tick(), padded] {
        let dir = tempfile::tempdir().unwrap();
        let book = Book::empty(&dir.path().join("x.db"), start).await;
        let req = request(ResetReason::Initial);
        assert_eq!(book.account.reset(&req, &RefuseAll).await, Ok(1), "{start}");
        assert_eq!(book.counts().await, (1, 1, 1), "{start}");
        let want = Balances {
            epoch: Some(1),
            cash: start,
            charges_paid: Decimal::ZERO,
            entries: 1,
        };
        assert_eq!(book.account.balances().await, Ok(want), "{start}");
        book.replayed().await;
    }
}

/// The write-side check uses replay's constants: no second copy of a bound in the account.
#[test]
fn account_holds_no_copy_of_a_replay_bound_ac21() {
    let source = include_str!("../../paper/src/account.rs");
    let code = source.split("#[cfg(test)]\nmod tests").next().unwrap();
    let flat = code.replace('_', "").to_lowercase();
    // 1e8 also matches 1e11 and 1e12 written out; then their `Decimal::from_parts` words.
    for copy in ["100000000", "1215752192", "3567587328", "1e11", "1e12"] {
        assert!(!flat.contains(copy), "a replay bound copied as `{copy}`");
    }
    for name in ["const MAX_SCALE", "const MAX_LINE", "const MAX_POOL"] {
        assert!(!code.contains(name), "redefined: {name}");
    }
}

/// No over-refusal: the real charge model's figures fit the bounds, so ordinary paper trades
/// still book.
#[tokio::test]
async fn fill_over_replay_bound_real_charges_are_within_the_bounds_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::empty(&dir.path().join("t.db"), d("10000000")).await;
    let req = request(ResetReason::Initial);
    assert_eq!(book.account.reset(&req, &RefuseAll).await, Ok(1));

    let rates = include_str!("../../cli/tests/fixtures/charges.toml");
    let rates = bazaar_core::config::parse_str(rates).unwrap();
    let now = chrono_tz::Asia::Kolkata.with_ymd_and_hms(2026, 12, 1, 10, 0, 0);
    let clock = Arc::new(FakeClock::at(now.unwrap()));
    let charges = bazaar_cli::costs::F9Charges::new(Arc::new(rates), clock.clone()).unwrap();
    let account = PaperAccount::new(book.spy.clone(), charges, clock, d("10000000"));

    for product in ["cnc", "mis"] {
        for (symbol, qty, price) in [
            ("INFY", 37, "1234.55"),
            ("IDEA", 100, "7.35"),
            ("MRF", 500, "2999.95"),
        ] {
            for is_buy in [true, false] {
                let fill = FillBooking {
                    is_buy,
                    held_qty: if is_buy { 0 } else { qty },
                    product: product.into(),
                    ..buy(symbol, qty, d(price))
                };
                let case = format!("{product} {symbol} buy={is_buy}");
                assert_eq!(account.check_funds(&fill).await, Ok(()), "{case}");
                let booked = account.apply_fill(&fill).await;
                assert!(booked.is_ok(), "{case}: {booked:?}");
            }
        }
    }
    let lines = book.lines().await;
    assert_eq!(lines.len(), 25);
    for e in lines.iter().filter(|e| e.kind == "charge") {
        assert!(e.amount.normalize().scale() <= MAX_SCALE, "{}", e.amount);
    }
    book.replayed().await;
}

/// TL ruling D2: on a session that does not replay, every fill is refused, an exit too.
#[tokio::test]
async fn fill_refused_when_active_session_does_not_replay_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    sqlx::query("DROP TRIGGER paper_ledger_trade_fill")
        .execute(&book.raw)
        .await
        .unwrap();
    for (kind, amount) in [("charge", "-20"), ("buy", "-100")] {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) \
             VALUES (1, ?, ?, '1', '2026-12-01T09:30:00+05:30')",
        )
        .bind(kind)
        .bind(amount)
        .execute(&book.raw)
        .await
        .unwrap();
    }
    let before = (book.lines().await, book.counts().await);
    assert_eq!(before.0.len(), 3, "setup: the lines read back");
    let want = Err(AccountError::Ledger(RepoError::Corrupt));
    for fill in [
        buy("INFY", 1, Decimal::ONE_HUNDRED),
        sell("INFY", 1, Decimal::ONE_HUNDRED),
    ] {
        let case = format!("buy={}, held {}", fill.is_buy, fill.held_qty);
        assert_eq!(book.account.check_funds(&fill).await, want, "{case}");
        let got = book.account.apply_fill(&fill).await.map(|_| ());
        assert_eq!(got, want, "{case}");
        assert_eq!(book.spy.count("append_many"), 0, "{case}");
        assert_eq!(book.spy.count("append"), 0, "{case}");
        assert_eq!((book.lines().await, book.counts().await), before, "{case}");
    }
}

/// TL ruling 3: the ledger pool holds 9. A sell of 10 is refused even though the caller says
/// 10 are held, because replay would refuse the line.
#[tokio::test]
async fn sell_above_ledger_pool_refused_ac21() {
    let dir = tempfile::tempdir().unwrap();
    let book = Book::opened(&dir.path().join("x.db")).await;
    let flat = Decimal::from(FLAT);
    let hundred = Decimal::ONE_HUNDRED;
    book.accepts("buy 9", &buy("INFY", 9, hundred), flat).await;
    book.refuses(
        "sell 10 of 9",
        &sell("INFY", 10, hundred),
        flat,
        LineFault::Pool(PoolError::SellAboveHeld),
    )
    .await;
    book.accepts("sell 9", &sell("INFY", 9, hundred), flat)
        .await;
}
