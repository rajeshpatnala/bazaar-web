//! AC-78 (a)-(e), (g), slice 5a2r: the ledger-refused block outlives the engine. Engine against a
//! recording `FillLedger`, an in-memory `OrderRepo` and a fake `LedgerBlockRepo` that keeps its
//! events across engines (the SQLite file is covered in `store/tests/ledger_block_events.rs`).
//!
//! The developer adds `mod ledger_block;` beside `mod no_ledger;` in the `fills.rs` test module.
//!
//! Names assumed (not written in the AC):
//! - `Outcomes::open(ledger: Arc<L>, max: usize, io: Duration, block: Arc<B>).await -> Outcomes`
//!   (infallible: a failed read is the alarm pair, not an `Err`); `B: LedgerBlockRepo`.
//! - `LedgerBlockRepo::get(&self) -> impl Future<Output = Result<bool, RepoError>> + Send` and
//!   `raise(&self, order_id: u128, rule: &str, at_ns: i64) -> impl Future<Output = Result<(),
//!   RepoError>> + Send`, in `bazaar_core::ports`.
//! - `LedgerRefusal::code(self) -> &'static str`: the fixed code stored for a rule.
//! - the block's time is `now` of `apply`/`retry` as nanoseconds (`timestamp_nanos_opt`).
//! - `Outcomes::alarm_codes`, `held_len`, `apply`, `retry` as in the signed `outcomes.rs`.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::fills::outcomes::Outcomes;
use bazaar_core::ports::{AuditDraft, ChainFn, LedgerBlockRepo, OrderRecord, RepoError};
use bazaar_risk::types::Side;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::Duration;

const IO: Duration = Duration::from_millis(50);
const EPOCH: u32 = 3;

type Log = Arc<Mutex<Vec<String>>>;

fn lk<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap()
}

// ---- ledger: books, or refuses with a scripted rule -------------------------------------------

#[derive(Default)]
struct LedState {
    lines: Vec<FillLine>,
    refuse_book: Option<LedgerRefusal>,
    refuse_qty: Option<LedgerRefusal>,
    down: bool,
    epoch: u32,
}

struct Led {
    st: Mutex<LedState>,
    log: Log,
}

impl FillLedger for Led {
    fn booked_qty(&self, ref_id: u128) -> LedgerFut<'_, u32> {
        Box::pin(async move {
            lk(&self.log).push("ledger.booked_qty".into());
            let s = lk(&self.st);
            if s.down {
                return Err(LedgerFault::Unavailable);
            }
            if let Some(r) = s.refuse_qty {
                return Err(LedgerFault::Refused(r));
            }
            Ok(s.lines
                .iter()
                .filter(|l| l.ref_id == ref_id)
                .map(|l| l.qty)
                .sum())
        })
    }
    fn book(&self, line: FillLine) -> LedgerFut<'_, ()> {
        Box::pin(async move {
            lk(&self.log).push("ledger.book".into());
            let mut s = lk(&self.st);
            if s.down {
                return Err(LedgerFault::Unavailable);
            }
            if let Some(r) = s.refuse_book {
                return Err(LedgerFault::Refused(r));
            }
            if line.epoch != s.epoch {
                return Err(LedgerFault::Refused(LedgerRefusal::StaleEpoch));
            }
            s.lines.push(line);
            Ok(())
        })
    }
}

// ---- the block store: events survive the engine; reads and writes can fail or hang ------------

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Ok,
    Err,
    Hang,
}

struct Block {
    /// (order id, rule code, at_ns), append-only, in write order.
    events: Mutex<Vec<(u128, String, i64)>>,
    get_mode: Mutex<Mode>,
    raise_mode: Mutex<Mode>,
    gets: AtomicU32,
    /// (actor, reason, through_id, at_ns) of every `release` call (RG T11: none from apply/retry/open).
    releases: Mutex<Vec<(String, String, i64, i64)>>,
    log: Log,
}

impl LedgerBlockRepo for Block {
    async fn get(&self) -> Result<bool, RepoError> {
        lk(&self.log).push("block.get".into());
        self.gets.fetch_add(1, SeqCst);
        let mode = *lk(&self.get_mode);
        match mode {
            Mode::Hang => std::future::pending::<()>().await,
            Mode::Err => return Err(RepoError::Unavailable),
            Mode::Ok => {}
        }
        Ok(!lk(&self.events).is_empty())
    }
    async fn raise(&self, order_id: u128, rule: &str, at_ns: i64) -> Result<(), RepoError> {
        lk(&self.log).push("block.raise".into());
        let mode = *lk(&self.raise_mode);
        match mode {
            Mode::Hang => std::future::pending::<()>().await,
            Mode::Err => return Err(RepoError::Unavailable),
            Mode::Ok => {}
        }
        lk(&self.events).push((order_id, rule.to_owned(), at_ns));
        Ok(())
    }
    async fn release(
        &self,
        actor: &str,
        reason: &str,
        through_id: i64,
        at_ns: i64,
        _: &AuditDraft,
        _: ChainFn,
    ) -> Result<(), RepoError> {
        lk(&self.log).push("block.release".into());
        lk(&self.releases).push((actor.into(), reason.into(), through_id, at_ns));
        Ok(())
    }
}

// ---- in-memory order store --------------------------------------------------------------------

struct Repo {
    rows: Mutex<HashMap<u128, (u32, String, String)>>,
    advances: AtomicU32,
}

impl OrderRepo for Repo {
    async fn insert(&self, _: OrderRecord, _: AuditDraft, _: ChainFn) -> Result<(), RepoError> {
        Err(RepoError::Other)
    }
    async fn get(&self, id: u128) -> Result<Option<OrderRecord>, RepoError> {
        Ok(lk(&self.rows).get(&id).map(|(v, s, p)| OrderRecord {
            intent_id: id,
            version: *v,
            state: s.clone(),
            payload: p.clone(),
        }))
    }
    async fn advance(
        &self,
        id: u128,
        ver: u32,
        st: String,
        _: String,
        _: AuditDraft,
        _: ChainFn,
    ) -> Result<u32, RepoError> {
        let mut m = lk(&self.rows);
        let e = m.get_mut(&id).ok_or(RepoError::Other)?;
        if e.0 != ver {
            return Err(RepoError::Conflict);
        }
        e.0 = ver + 1;
        e.1 = st;
        self.advances.fetch_add(1, SeqCst);
        Ok(ver + 1)
    }
    async fn list_in_state(&self, _: &str, _: u32) -> Result<Vec<OrderRecord>, RepoError> {
        Ok(Vec::new())
    }
}

struct World {
    ledger: Arc<Led>,
    repo: Arc<Repo>,
    block: Arc<Block>,
    log: Log,
}

fn world() -> World {
    let log: Log = Arc::default();
    World {
        ledger: Arc::new(Led {
            st: Mutex::new(LedState {
                epoch: EPOCH,
                ..LedState::default()
            }),
            log: log.clone(),
        }),
        repo: Arc::new(Repo {
            rows: Mutex::default(),
            advances: AtomicU32::new(0),
        }),
        block: Arc::new(Block {
            events: Mutex::default(),
            get_mode: Mutex::new(Mode::Ok),
            raise_mode: Mutex::new(Mode::Ok),
            gets: AtomicU32::new(0),
            releases: Mutex::default(),
            log: log.clone(),
        }),
        log,
    }
}

impl World {
    /// An order of quantity 10 in `Sent` at version 0 (a buy of AAA, CNC).
    fn seed(&self, id: u128) {
        let intent = crate::types::OrderIntent {
            id: IntentId(id),
            symbol: "AAA".into(),
            side: Side::Buy,
            qty: 10,
            kind: crate::types::OrderKind::Market,
            product: Product::Cnc,
            reduce_only: false,
            created_at: now() - chrono::Duration::days(2),
        };
        lk(&self.repo.rows).insert(
            id,
            (0, OrderState::Sent.as_str().to_owned(), intent.to_payload()),
        );
    }
    async fn open(&self, max: usize) -> Outcomes {
        Outcomes::open(self.ledger.clone(), max, IO, self.block.clone()).await
    }
    fn row(&self, id: u128) -> Option<(u32, String)> {
        lk(&self.repo.rows)
            .get(&id)
            .map(|(v, s, _)| (*v, s.clone()))
    }
    fn lines(&self) -> Vec<FillLine> {
        lk(&self.ledger.st).lines.clone()
    }
    fn events(&self) -> Vec<(u128, String, i64)> {
        lk(&self.block.events).clone()
    }
    fn refuse_book(&self, r: Option<LedgerRefusal>) {
        lk(&self.ledger.st).refuse_book = r;
    }
    fn release_calls(&self) -> Vec<(String, String, i64, i64)> {
        lk(&self.block.releases).clone()
    }
    fn calls(&self) -> Vec<String> {
        lk(&self.log).clone()
    }
}

fn now() -> DateTime<Tz> {
    crate::pipeline::fakes::start()
}

fn ns(t: DateTime<Tz>) -> i64 {
    t.timestamp_nanos_opt().unwrap()
}

fn fill(id: u128, cum: u32) -> OrderOutcome {
    OrderOutcome {
        intent_id: IntentId(id),
        kind: OutcomeKind::Fill {
            cumulative_qty: cum,
        },
        symbol: "AAA".into(),
        is_buy: true,
        product: Product::Cnc,
        price: Decimal::new(10000, 2),
        synthetic_square_off: false,
        send_epoch: EPOCH,
    }
}

fn count(codes: &[&'static str], code: &str) -> usize {
    codes.iter().filter(|c| **c == code).count()
}

const RULES: [LedgerRefusal; 9] = [
    LedgerRefusal::InsufficientFunds,
    LedgerRefusal::NoPosition,
    LedgerRefusal::InvalidFill,
    LedgerRefusal::Charges,
    LedgerRefusal::NotOpened,
    LedgerRefusal::Corrupt,
    LedgerRefusal::ReplayBound,
    LedgerRefusal::StaleEpoch,
    LedgerRefusal::MixedSides,
];

// ---- tests ------------------------------------------------------------------------------------

/// AC-78 (a): a refusal is written (rule as its fixed code, the order, the time) before `apply`
/// returns; an engine opened afterwards on the same block has the alarm up before any outcome. A
/// block that was never raised leaves a fresh engine with no alarm at all.
#[tokio::test]
async fn ac78_ledger_refused_block_survives_restart() {
    // Half-right guard: an empty block raises nothing.
    let w = world();
    let fresh = w.open(4).await;
    assert!(fresh.alarm_codes().is_empty(), "{:?}", fresh.alarm_codes());

    for rule in RULES {
        let w = world();
        w.seed(1);
        w.refuse_book(Some(rule));
        let mut o = w.open(4).await;
        let at = now();
        assert_eq!(
            o.apply(&*w.repo, fill(1, 4), at).await,
            Err(OutcomeError::LedgerRefused { rule }),
            "{rule:?}"
        );
        // Written before the answer, with the fixed code, never free text.
        let ev = w.events();
        assert_eq!(ev, vec![(1, rule.code().to_owned(), ns(at))], "{rule:?}");
        assert!(
            !rule.code().is_empty()
                && rule
                    .code()
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '_'),
            "{rule:?}: {}",
            rule.code()
        );
        assert_eq!(w.row(1), Some((0, "sent".into())), "row moved");
        assert!(w.lines().is_empty());

        // Restart: a new engine on the same block, before its first outcome.
        let again = w.open(4).await;
        assert!(
            again.alarm_codes().contains(&ALARM_LEDGER_REFUSED),
            "{rule:?}"
        );
        assert!(!again.alarm_codes().contains(&ALARM_LEDGER_BLOCK_UNREADABLE));
        assert!(!again.alarm_codes().contains(&ALARM_LEDGER_BLOCK_UNSAVED));
        assert_eq!(again.held_len(), 0);
    }
}

/// AC-78 (a): the block is written for every way the ledger refuses: `booked_qty`, and the
/// refusal of a held entry on `retry` (not only the first `book`).
#[tokio::test]
async fn ac78_block_is_written_on_every_refusal_path() {
    // booked_qty answers Refused.
    let w = world();
    w.seed(1);
    lk(&w.ledger.st).refuse_qty = Some(LedgerRefusal::Corrupt);
    let mut o = w.open(4).await;
    let r = o.apply(&*w.repo, fill(1, 4), now()).await;
    assert_eq!(
        r,
        Err(OutcomeError::LedgerRefused {
            rule: LedgerRefusal::Corrupt
        })
    );
    assert_eq!(w.events().len(), 1);
    assert_eq!(w.events()[0].1, LedgerRefusal::Corrupt.code());
    assert!(
        w.open(4)
            .await
            .alarm_codes()
            .contains(&ALARM_LEDGER_REFUSED)
    );

    // Held after Unavailable, the ledger then refuses on retry.
    let w = world();
    w.seed(2);
    lk(&w.ledger.st).down = true;
    let mut o = w.open(4).await;
    assert_eq!(
        o.apply(&*w.repo, fill(2, 4), now()).await,
        Ok(OutcomeResult::Pending)
    );
    assert!(w.events().is_empty(), "a hold is not a refusal");
    assert!(!o.alarm_codes().contains(&ALARM_LEDGER_REFUSED));
    {
        let mut s = lk(&w.ledger.st);
        s.down = false;
        s.refuse_book = Some(LedgerRefusal::InvalidFill);
    }
    let at = now();
    let done = o.retry(&*w.repo, at).await;
    assert_eq!(
        done,
        vec![(
            IntentId(2),
            Err(OutcomeError::LedgerRefused {
                rule: LedgerRefusal::InvalidFill
            })
        )]
    );
    assert_eq!(
        w.events(),
        vec![(2, LedgerRefusal::InvalidFill.code().to_owned(), ns(at))]
    );
    assert!(
        w.open(4)
            .await
            .alarm_codes()
            .contains(&ALARM_LEDGER_REFUSED)
    );
}

/// AC-78 (b): `open` reads the block before anything else (no ledger call, no row read first), and
/// an alarm from the block is up before the first outcome. No constructor skips the read: the old
/// `new` is gone from the engine's source.
#[tokio::test]
async fn ac78_outcomes_open_reads_block_first() {
    let w = world();
    w.seed(1);
    let o = w.open(4).await;
    assert_eq!(
        w.calls(),
        vec!["block.get".to_owned()],
        "open reads the block, only the block"
    );
    assert_eq!(w.block.gets.load(SeqCst), 1);
    assert!(o.alarm_codes().is_empty());

    // A raised block shows at once, with no outcome applied.
    lk(&w.block.events).push((9, LedgerRefusal::Charges.code().to_owned(), 5));
    let o = w.open(4).await;
    assert!(o.alarm_codes().contains(&ALARM_LEDGER_REFUSED));
    assert_eq!(w.block.gets.load(SeqCst), 2);

    // Source scan (L6): no constructor but `open` builds the engine.
    let src = include_str!("../outcomes.rs");
    assert!(
        src.contains("async fn open"),
        "Outcomes::open must be async"
    );
    assert!(
        !src.contains("fn new("),
        "the unchecked constructor must be gone"
    );
    assert!(
        !src.contains("impl Default for Outcomes"),
        "no Default skips the read"
    );
    assert!(
        !src.contains("derive(Default"),
        "no derived Default skips the read"
    );

    // Tighter (risk-guardian): no renamed constructor either. Code lines only, no comments.
    let code: String = src
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .map(|l| format!("{l}\n"))
        .collect();
    // (1) `open` is the only fn whose return type names Self or Outcomes.
    let mut builders = Vec::new();
    for (at, _) in code.match_indices("fn ") {
        let before = code[..at].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &code[at + 3..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let end = rest.find(['{', ';']).unwrap_or(rest.len());
        let sig = &rest[..end];
        let Some(arrow) = sig.rfind("->") else {
            continue;
        };
        let ret = &sig[arrow + 2..];
        let names = |w: &str| {
            ret.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|t| t == w)
        };
        if names("Self") || names("Outcomes") {
            builders.push(name);
        }
    }
    assert_eq!(
        builders,
        vec!["open".to_owned()],
        "exactly one fn returns Self or Outcomes, and it is open"
    );
    // (2) The struct is not plain pub; (3) no field is pub, so no literal can be built elsewhere.
    let at = code.find("struct Outcomes").expect("struct Outcomes");
    let line_start = code[..at].rfind('\n').map_or(0, |i| i + 1);
    let decl = code[line_start..at].trim_start();
    assert!(
        decl.is_empty() || decl.starts_with("pub(crate)") || decl.starts_with("pub(super)"),
        "Outcomes must be pub(crate) or private, not plain pub: `{decl}`"
    );
    let body_start = code[at..].find('{').expect("struct body") + at;
    let body_end = code[body_start..].find("\n}").expect("struct end") + body_start;
    assert!(
        !code[body_start..body_end].contains("pub"),
        "Outcomes has no pub fields"
    );
}

/// AC-78 (c): a read that errors or passes `io` fails closed: both alarms are up at open, and a
/// good read raises neither of them. Outcomes of sent orders still go through, and the alarms stay.
#[tokio::test]
async fn ac78_ledger_block_unreadable_fails_closed() {
    for mode in [Mode::Err, Mode::Hang] {
        let w = world();
        w.seed(1);
        *lk(&w.block.get_mode) = mode;
        let started = std::time::Instant::now();
        let mut o = w.open(4).await;
        assert!(started.elapsed() < IO * 20, "open is bounded by io");
        let codes = o.alarm_codes();
        assert!(codes.contains(&ALARM_LEDGER_REFUSED), "{codes:?}");
        assert!(codes.contains(&ALARM_LEDGER_BLOCK_UNREADABLE), "{codes:?}");
        assert!(!codes.contains(&ALARM_LEDGER_BLOCK_UNSAVED), "{codes:?}");
        // Orders already sent still finish; nothing clears the alarms.
        assert_eq!(
            o.apply(&*w.repo, fill(1, 10), now()).await,
            Ok(OutcomeResult::Applied)
        );
        assert_eq!(w.lines().len(), 1);
        let codes = o.alarm_codes();
        assert!(codes.contains(&ALARM_LEDGER_REFUSED), "{codes:?}");
        assert!(codes.contains(&ALARM_LEDGER_BLOCK_UNREADABLE), "{codes:?}");
        // The unreadable block is not turned into a written one.
        assert!(w.events().is_empty());
    }
    // A good read of an empty block: neither alarm.
    let w = world();
    let o = w.open(4).await;
    assert!(!o.alarm_codes().contains(&ALARM_LEDGER_BLOCK_UNREADABLE));
    assert!(!o.alarm_codes().contains(&ALARM_LEDGER_REFUSED));
}

/// AC-78 (d): a write that errors or passes `io` still answers `LedgerRefused { rule }`, with
/// both alarms up, nothing booked and the row unmoved. A write that works raises no UNSAVED.
#[tokio::test]
async fn ac78_ledger_block_write_failure_still_refuses() {
    for mode in [Mode::Err, Mode::Hang] {
        let w = world();
        w.seed(1);
        w.refuse_book(Some(LedgerRefusal::NoPosition));
        *lk(&w.block.raise_mode) = mode;
        let mut o = w.open(4).await;
        let started = std::time::Instant::now();
        let r = o.apply(&*w.repo, fill(1, 4), now()).await;
        assert!(started.elapsed() < IO * 20, "the write is bounded by io");
        assert_eq!(
            r,
            Err(OutcomeError::LedgerRefused {
                rule: LedgerRefusal::NoPosition
            })
        );
        let codes = o.alarm_codes();
        assert!(codes.contains(&ALARM_LEDGER_REFUSED), "{codes:?}");
        assert!(codes.contains(&ALARM_LEDGER_BLOCK_UNSAVED), "{codes:?}");
        assert!(!codes.contains(&ALARM_LEDGER_BLOCK_UNREADABLE), "{codes:?}");
        assert!(w.lines().is_empty(), "nothing booked");
        assert_eq!(w.row(1), Some((0, "sent".into())), "row moved");
        assert_eq!(w.repo.advances.load(SeqCst), 0);
        assert_eq!(o.held_len(), 0);
        assert!(w.events().is_empty(), "nothing was saved");
    }
    // Write works: no UNSAVED.
    let w = world();
    w.seed(1);
    w.refuse_book(Some(LedgerRefusal::NoPosition));
    let mut o = w.open(4).await;
    let _ = o.apply(&*w.repo, fill(1, 4), now()).await;
    assert!(!o.alarm_codes().contains(&ALARM_LEDGER_BLOCK_UNSAVED));
}

/// AC-78 (e): a second refusal adds a second event and still shows one alarm, also after reopen.
#[tokio::test]
async fn ac78_second_refusal_keeps_one_block() {
    let w = world();
    w.seed(1);
    w.seed(2);
    w.refuse_book(Some(LedgerRefusal::InsufficientFunds));
    let mut o = w.open(4).await;
    let t1 = now();
    let t2 = t1 + chrono::Duration::seconds(5);
    assert!(o.apply(&*w.repo, fill(1, 4), t1).await.is_err());
    assert!(o.apply(&*w.repo, fill(2, 4), t2).await.is_err());
    let code = LedgerRefusal::InsufficientFunds.code().to_owned();
    assert_eq!(
        w.events(),
        vec![(1, code.clone(), ns(t1)), (2, code, ns(t2))]
    );
    assert_eq!(count(&o.alarm_codes(), ALARM_LEDGER_REFUSED), 1);
    let again = w.open(4).await;
    assert_eq!(count(&again.alarm_codes(), ALARM_LEDGER_REFUSED), 1);
}

/// AC-78 (g): a clock stepped back, later successes, a retry and a restart never lower the alarm;
/// the port has no way to clear it except the owner's `release` (it has `get`, `raise` and
/// `release` and nothing else), and the adapter
/// never issues an UPDATE or DELETE.
#[tokio::test]
async fn ac78_ledger_block_not_lowered_by_clock_or_restart() {
    let w = world();
    w.seed(1);
    w.seed(2);
    w.refuse_book(Some(LedgerRefusal::Charges));
    let mut o = w.open(4).await;
    let t = now();
    assert!(o.apply(&*w.repo, fill(1, 4), t).await.is_err());
    // The clock steps back a day; a good outcome and a retry follow.
    w.refuse_book(None);
    let back = t - chrono::Duration::days(1);
    assert_eq!(
        o.apply(&*w.repo, fill(2, 10), back).await,
        Ok(OutcomeResult::Applied)
    );
    assert!(o.retry(&*w.repo, back).await.is_empty());
    assert!(o.alarm_codes().contains(&ALARM_LEDGER_REFUSED));
    // Restart on the same block, then a good outcome on the new engine, also at the earlier time.
    let mut again = w.open(4).await;
    assert!(again.alarm_codes().contains(&ALARM_LEDGER_REFUSED));
    w.seed(3);
    assert_eq!(
        again.apply(&*w.repo, fill(3, 10), back).await,
        Ok(OutcomeResult::Applied)
    );
    assert!(again.alarm_codes().contains(&ALARM_LEDGER_REFUSED));
    assert_eq!(w.events().len(), 1, "no event lowers or replaces the block");
    // RG T11: apply, retry and open never call the port's `release` themselves (only the owner's
    // release does); a stray automatic release would pass a restart and drop the stop.
    assert!(
        w.release_calls().is_empty(),
        "release called: {:?}",
        w.release_calls()
    );
    assert!(
        !w.calls().iter().any(|c| c == "block.release"),
        "block.release in the call log"
    );

    // Source scans: no clear path in the port, none in the adapter.
    let ports = include_str!("../../../../core/src/ports.rs");
    let at = ports
        .find("trait LedgerBlockRepo")
        .expect("LedgerBlockRepo in core::ports");
    let body = &ports[at..];
    let end = body.find("\n}\n").expect("end of trait");
    let body = &body[..end];
    assert_eq!(
        body.matches("fn ").count(),
        3,
        "only get, raise and release: {body}"
    );
    assert!(
        body.contains("fn get") && body.contains("fn raise") && body.contains("fn release"),
        "{body}"
    );
    for banned in [
        "fn clear",
        "fn delete",
        "fn lower",
        "fn reset",
        "fn remove",
        "fn update",
        "fn unraise",
    ] {
        assert!(!body.contains(banned), "{banned} in the trait: {body}");
    }
    let adapter = include_str!("../../../../store/src/ledger_block.rs").to_uppercase();
    assert!(
        !adapter.contains("DELETE") && !adapter.contains("UPDATE "),
        "adapter only inserts"
    );
}
