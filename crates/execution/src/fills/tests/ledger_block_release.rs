//! AC-82 / AC-80 (b), engine part: `Outcomes::release` lowers `ALARM_LEDGER_REFUSED` only after
//! the store confirms the write, under `io`, and nothing else; it is refused while
//! `ALARM_LEDGER_BLOCK_UNSAVED` or `ALARM_LEDGER_BLOCK_UNREADABLE` is up.
//!
//! The developer adds `mod ledger_block_release;` beside `mod ledger_block_unsaved;` in the
//! `fills.rs` test module.
//!
//! Names assumed: `Outcomes::release(&mut self, reason: &str, through_id: i64,
//! now: DateTime<Tz>) -> Result<(), OutcomeError>` (time from the caller's `Clock`, as `apply`;
//! the engine always passes `bazaar_core::ports::LEDGER_BLOCK_RELEASE_ACTOR`);
//! `LedgerBlockRepo::release(&self, actor, reason, through_id, at_ns, audit: &AuditDraft,
//! chain: ChainFn)` (the engine builds the draft and passes `crate::audit::chain_hash`); `crate::fills::ReleaseRefusal` with `BlockUnsaved`, `BlockUnreadable`,
//! `StaleView`, `BadInput(&'static str)`, `StoreFailed` (tech lead 2026-12-22). Real time, as in
//! `ledger_block_unsaved`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

use chrono::{DateTime, Duration as Span};
use chrono_tz::Tz;

use bazaar_core::ports::{ChainFn, LEDGER_BLOCK_RELEASE_ACTOR};

use super::*;
use crate::fills::ReleaseRefusal;
use crate::fills::outcomes::Outcomes;
use crate::pipeline::fakes::{intent, start as t0};

const IO: Duration = Duration::from_millis(100);
const PRICE: Decimal = Decimal::from_parts(5025, 0, 0, false, 2);
/// (actor, reason, through_id, at_ns)
type Rel = (String, String, i64, i64);

/// Refuses ids below 9 as `NoPosition` (so a fill of 1..=8 raises the block), books the rest.
#[derive(Default)]
struct Led {
    lines: Mutex<Vec<FillLine>>,
}

impl FillLedger for Led {
    fn booked_qty(&self, id: u128) -> LedgerFut<'_, u32> {
        Box::pin(async move {
            if id < 9 {
                return Err(LedgerFault::Refused(LedgerRefusal::NoPosition));
            }
            Ok(self.lines.lock().unwrap().iter().map(|l| l.qty).sum())
        })
    }
    fn book(&self, line: FillLine) -> LedgerFut<'_, ()> {
        self.lines.lock().unwrap().push(line);
        Box::pin(async { Ok(()) })
    }
}

/// Block store: `get` fails while `unreadable`; `raise` hangs while `hang_raise`; `release`
/// hangs, fails or answers `Conflict` on switch, and logs every call.
#[derive(Default)]
struct Store {
    unreadable: AtomicBool,
    hang_raise: AtomicBool,
    hang_release: AtomicBool,
    fail_release: AtomicBool,
    conflict_release: AtomicBool,
    invalid_release: AtomicBool,
    invalid_audit: AtomicBool,
    drafts: Mutex<Vec<(AuditDraft, bool)>>,
    raised: Mutex<Vec<(u128, String, i64)>>,
    release_calls: Mutex<Vec<Rel>>,
    released: Mutex<Vec<Rel>>,
}

#[expect(clippy::unused_async_trait_impl, reason = "nothing to await")]
impl LedgerBlockRepo for Store {
    async fn get(&self) -> Result<bool, RepoError> {
        if self.unreadable.load(SeqCst) {
            return Err(RepoError::Unavailable);
        }
        let up = !self.raised.lock().unwrap().is_empty() && self.released.lock().unwrap().is_empty();
        Ok(up)
    }
    async fn raise(&self, id: u128, rule: &str, at_ns: i64) -> Result<(), RepoError> {
        if self.hang_raise.load(SeqCst) {
            std::future::pending::<()>().await;
        }
        self.raised.lock().unwrap().push((id, rule.to_owned(), at_ns));
        Ok(())
    }
    async fn release(
        &self,
        actor: &str,
        reason: &str,
        through_id: i64,
        at_ns: i64,
        audit: &AuditDraft,
        chain: ChainFn,
    ) -> Result<(), RepoError> {
        let production = chain as usize == crate::audit::chain_hash as ChainFn as usize;
        self.drafts.lock().unwrap().push((audit.clone(), production));
        let call: Rel = (actor.to_owned(), reason.to_owned(), through_id, at_ns);
        self.release_calls.lock().unwrap().push(call.clone());
        if self.hang_release.load(SeqCst) {
            std::future::pending::<()>().await;
        }
        if self.fail_release.load(SeqCst) {
            return Err(RepoError::Unavailable);
        }
        if self.conflict_release.load(SeqCst) {
            return Err(RepoError::Conflict);
        }
        if self.invalid_audit.load(SeqCst) {
            return Err(RepoError::InvalidArgument("audit"));
        }
        if self.invalid_release.load(SeqCst) {
            return Err(RepoError::InvalidArgument("reason"));
        }
        self.released.lock().unwrap().push(call);
        Ok(())
    }
}

async fn sent(orders: &MemOrders, id: u128) {
    let rec = OrderRecord {
        intent_id: id,
        version: 0,
        state: "sent".into(),
        payload: intent(id, false).to_payload(),
    };
    let (ts_ist_rfc3339, actor, kind, payload) = Default::default();
    let d = AuditDraft { ts_ist_rfc3339, actor, kind, payload };
    orders.insert(rec, d, crate::audit::chain_hash).await.unwrap();
}

fn fill(id: u128, cumulative_qty: u32) -> OrderOutcome {
    OrderOutcome {
        intent_id: IntentId(id),
        kind: OutcomeKind::Fill { cumulative_qty },
        symbol: "ABC".into(),
        is_buy: true,
        product: Product::Mis,
        price: PRICE,
        synthetic_square_off: false,
        send_epoch: 2,
    }
}

fn at(secs: i64) -> DateTime<Tz> {
    t0() + Span::seconds(secs)
}

fn ns(secs: i64) -> i64 {
    at(secs).timestamp_nanos_opt().unwrap()
}

fn refused(why: ReleaseRefusal) -> Result<(), OutcomeError> {
    Err(OutcomeError::ReleaseRefused { reason: why })
}

/// Opens over an empty block store, then order 1 is refused (its fill) so the block is up and
/// saved in the store (raise id 1).
async fn blocked() -> (MemOrders, Arc<Store>, Outcomes) {
    let (orders, store) = (MemOrders::default(), Arc::<Store>::default());
    let mut o = Outcomes::open(Arc::<Led>::default(), 4, IO, store.clone()).await;
    sent(&orders, 1).await;
    let refused = Err(OutcomeError::LedgerRefused { rule: LedgerRefusal::NoPosition });
    assert_eq!(o.apply(&orders, fill(1, 2), at(1)).await, refused);
    assert_eq!(o.alarm_codes(), vec![ALARM_LEDGER_REFUSED]);
    assert!(o.buys_blocked());
    (orders, store, o)
}

/// The alarm is lowered only after the store confirms: success lowers it and buys unblock; a
/// store `Conflict`, a bad-input answer, an `Err` and a write past `io` each leave it up, buys
/// blocked, nothing saved, and answer their own exact variant.
#[tokio::test]
async fn release_lowers_alarm_only_after_the_store_confirms() {
    let (_orders, store, mut o) = blocked().await;
    for (name, set, want) in [
        ("hang", &store.hang_release, ReleaseRefusal::StoreFailed),
        ("fail", &store.fail_release, ReleaseRefusal::StoreFailed),
        ("conflict", &store.conflict_release, ReleaseRefusal::StaleView),
        (
            "invalid",
            &store.invalid_release,
            ReleaseRefusal::BadInput("reason"),
        ),
        (
            "audit",
            &store.invalid_audit,
            ReleaseRefusal::BadInput("audit"),
        ),
    ] {
        set.store(true, SeqCst);
        let got = o.release("stale view", 1, at(50)).await;
        assert_eq!(got, refused(want), "{name}");
        assert_eq!(o.alarm_codes(), vec![ALARM_LEDGER_REFUSED], "{name}");
        assert!(o.buys_blocked(), "{name}");
        assert!(store.released.lock().unwrap().is_empty(), "{name}");
        set.store(false, SeqCst);
    }
    // Healthy store: the call carries the owner constant, the owner's values and the Clock's ns,
    // then it lowers.
    assert_eq!(o.release("all checked", 1, at(60)).await, Ok(()));
    let want: Rel = (
        LEDGER_BLOCK_RELEASE_ACTOR.into(),
        "all checked".into(),
        1,
        ns(60),
    );
    assert_eq!(*store.released.lock().unwrap(), vec![want]);
    assert_eq!(LEDGER_BLOCK_RELEASE_ACTOR, "owner");
    assert_eq!(o.alarm_codes(), Vec::<&str>::new());
    assert!(!o.buys_blocked());
}

/// A release lowers `ALARM_LEDGER_REFUSED` and nothing else: another sticky alarm stays up.
#[tokio::test]
async fn release_lowers_no_other_alarm() {
    let (orders, _store, mut o) = blocked().await;
    // An unflagged outcome for an id with no row raises its own sticky alarm.
    let _ = o.apply(&orders, fill(77, 1), at(2)).await;
    let before = o.alarm_codes();
    assert!(before.contains(&ALARM_OUTCOME_NO_ORDER_ROW), "{before:?}");
    assert_eq!(o.release("seen", 1, at(3)).await, Ok(()));
    let want: Vec<&str> = before
        .into_iter()
        .filter(|c| *c != ALARM_LEDGER_REFUSED)
        .collect();
    assert_eq!(o.alarm_codes(), want);
    assert!(want.contains(&ALARM_OUTCOME_NO_ORDER_ROW));
}

/// P24: while a refusal's block write is unsaved, or the block could not be read, the release is
/// refused before any store call with its exact variant; both alarms stay up, buys stay blocked;
/// with both up, `BlockUnsaved` wins.
#[tokio::test]
async fn release_refused_while_block_unsaved_or_unreadable() {
    // Unsaved: the raise of order 1 hangs past io.
    let (orders, store) = (MemOrders::default(), Arc::<Store>::default());
    store.hang_raise.store(true, SeqCst);
    let mut o = Outcomes::open(Arc::<Led>::default(), 4, IO, store.clone()).await;
    sent(&orders, 1).await;
    let _ = o.apply(&orders, fill(1, 2), at(1)).await;
    let both = vec![ALARM_LEDGER_BLOCK_UNSAVED, ALARM_LEDGER_REFUSED];
    assert_eq!(o.alarm_codes(), both);
    let got = o.release("too early", 1, at(2)).await;
    assert_eq!(got, refused(ReleaseRefusal::BlockUnsaved));
    assert!(store.release_calls.lock().unwrap().is_empty(), "no store call");
    assert_eq!(o.alarm_codes(), both);
    assert!(o.buys_blocked());
    // Once the raise is saved UNSAVED drops and the release is allowed.
    store.hang_raise.store(false, SeqCst);
    assert_eq!(o.retry(&orders, t0() + Span::hours(1)).await, []);
    assert_eq!(o.alarm_codes(), vec![ALARM_LEDGER_REFUSED]);
    assert_eq!(o.release("now saved", 1, at(3)).await, Ok(()));

    // Unreadable: the block could not be read at open.
    let (orders, store) = (MemOrders::default(), Arc::<Store>::default());
    store.unreadable.store(true, SeqCst);
    let mut o = Outcomes::open(Arc::<Led>::default(), 4, IO, store.clone()).await;
    let both = vec![ALARM_LEDGER_BLOCK_UNREADABLE, ALARM_LEDGER_REFUSED];
    assert_eq!(o.alarm_codes(), both);
    let got = o.release("cannot read", 1, at(2)).await;
    assert_eq!(got, refused(ReleaseRefusal::BlockUnreadable));
    assert!(store.release_calls.lock().unwrap().is_empty(), "no store call");
    assert_eq!(o.alarm_codes(), both);
    assert!(o.buys_blocked());

    // Both up: unreadable at open, then a refusal whose raise hangs.
    store.hang_raise.store(true, SeqCst);
    sent(&orders, 1).await;
    let _ = o.apply(&orders, fill(1, 2), at(3)).await;
    let all = o.alarm_codes();
    assert!(all.contains(&ALARM_LEDGER_BLOCK_UNSAVED), "{all:?}");
    assert!(all.contains(&ALARM_LEDGER_BLOCK_UNREADABLE), "{all:?}");
    assert_eq!(
        o.release("both", 1, at(4)).await,
        refused(ReleaseRefusal::BlockUnsaved)
    );
    assert!(store.release_calls.lock().unwrap().is_empty(), "no store call");
    assert_eq!(o.alarm_codes(), all);
}

/// A refusal after the release raises the block again (the engine has one path down, not a
/// switch that stays off), and the new raise is written to the store.
#[tokio::test]
async fn refusal_after_release_blocks_buys_again() {
    let (orders, store, mut o) = blocked().await;
    assert_eq!(o.release("ok", 1, at(5)).await, Ok(()));
    assert!(!o.buys_blocked());
    sent(&orders, 2).await;
    let refused_fill = Err(OutcomeError::LedgerRefused {
        rule: LedgerRefusal::NoPosition,
    });
    assert_eq!(o.apply(&orders, fill(2, 2), at(6)).await, refused_fill);
    assert_eq!(o.alarm_codes(), vec![ALARM_LEDGER_REFUSED]);
    assert!(o.buys_blocked());
    assert_eq!(store.raised.lock().unwrap().len(), 2, "both raises stored");
}

/// A release over a store that holds no block answers the store's `Conflict` as `StaleView`; no
/// row, no change in alarms.
#[tokio::test]
async fn release_with_no_block_up_changes_nothing() {
    let store = Arc::<Store>::default();
    store.conflict_release.store(true, SeqCst);
    let mut o = Outcomes::open(Arc::<Led>::default(), 4, IO, store.clone()).await;
    assert_eq!(o.alarm_codes(), Vec::<&str>::new());
    let got = o.release("nothing to release", 1, at(1)).await;
    assert_eq!(got, refused(ReleaseRefusal::StaleView));
    assert!(store.released.lock().unwrap().is_empty());
    assert_eq!(o.alarm_codes(), Vec::<&str>::new());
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

/// AC-82 (security): the owner's reason text reaches no tracing line, for a release the store
/// accepts and for every refusal; the output is captured at TRACE level.
#[tokio::test]
async fn release_reason_text_is_never_logged() {
    const MARK: &str = "LEAK-MARKER-5a3c-9d2e";
    let buf = LogBuf::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _g = tracing::subscriber::set_default(sub);
    let (_orders, store, mut o) = blocked().await;
    for set in [
        &store.hang_release,
        &store.fail_release,
        &store.conflict_release,
        &store.invalid_release,
        &store.invalid_audit,
    ] {
        set.store(true, SeqCst);
        let _ = o.release(MARK, 1, at(50)).await;
        set.store(false, SeqCst);
    }
    assert_eq!(o.release(MARK, 1, at(60)).await, Ok(()), "accepted");
    let _ = o.release(MARK, 1, at(61)).await;
    let out = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(!out.contains(MARK), "reason text in the log: {out}");
    assert!(!out.contains("LEAK-MARKER"), "reason text in the log: {out}");
}

/// AC-82 (tech lead 2026-12-22): the engine, not the caller, builds the audit draft: kind
/// `ledger_block_released`, the owner as actor, payload `through_id` + the validated reason, a
/// valid IST timestamp from the Clock; and it passes the production `chain_hash`.
#[tokio::test]
async fn release_builds_the_audit_draft_and_passes_the_production_chain() {
    let (_orders, store, mut o) = blocked().await;
    assert_eq!(o.release("all checked", 1, at(60)).await, Ok(()));
    let drafts = store.drafts.lock().unwrap().clone();
    assert_eq!(drafts.len(), 1);
    let (d, production) = &drafts[0];
    assert!(*production, "the engine passes crate::audit::chain_hash");
    assert_eq!(d.kind, "ledger_block_released");
    assert_eq!(d.actor, LEDGER_BLOCK_RELEASE_ACTOR);
    assert_eq!(d.ts_ist_rfc3339, at(60).to_rfc3339());
    let v: serde_json::Value = serde_json::from_str(&d.payload).unwrap();
    assert_eq!(v["through_id"], 1);
    assert_eq!(v["reason"], "all checked");
    assert_eq!(v.as_object().unwrap().len(), 2, "no other payload keys");
}
