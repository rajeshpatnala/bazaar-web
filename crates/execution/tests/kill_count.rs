//! LIVE slice 43a, AC-431: every engage counts, and the opaque `engage_count` carries a boot id
//! so a value from before a restart never matches. Fake repo, no store, no clock reads.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async_trait_impl
)]

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use bazaar_core::{
    clock::Clock,
    ports::{AuditDraft, ChainFn, KillSwitchRepo, RepoError},
};
use bazaar_execution::killswitch::KillSwitch;
use chrono::{DateTime, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};

const PHRASE: &str = "RELEASE KILL SWITCH";

struct At;
impl Clock for At {
    fn now_ist(&self) -> DateTime<Tz> {
        Kolkata.with_ymd_and_hms(2026, 11, 19, 10, 0, 0).unwrap()
    }
}

#[derive(Default)]
struct Mem {
    engaged: AtomicBool,
    sets: Mutex<u32>,
}
struct Repo(Arc<Mem>);
impl KillSwitchRepo for Repo {
    async fn is_engaged(&self) -> Result<bool, RepoError> {
        Ok(self.0.engaged.load(Ordering::SeqCst))
    }
    async fn set(&self, e: bool, _r: &str, _a: AuditDraft, _c: ChainFn) -> Result<(), RepoError> {
        *self.0.sets.lock().unwrap() += 1;
        self.0.engaged.store(e, Ordering::SeqCst);
        Ok(())
    }
}

fn ks(m: &Arc<Mem>) -> KillSwitch<Repo> {
    KillSwitch::new(Repo(m.clone()), Arc::new(At), PHRASE.into(), true).unwrap()
}

/// AC-431: button, repeat (no row), breaker, and a re-engage after a release all count.
#[tokio::test]
async fn repeat_and_breaker_engage_increment_count() {
    let m = Arc::new(Mem::default());
    let k = ks(&m);
    let n_of = |k: &KillSwitch<Repo>| -> u64 {
        k.engage_count()
            .rsplit('.')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    assert_eq!(n_of(&k), 0);

    k.engage("user", "manual").await.unwrap();
    assert_eq!(n_of(&k), 1, "first engage must count once");
    assert_eq!(*m.sets.lock().unwrap(), 1);

    // Repeat engage of an engaged switch writes no row but still counts.
    k.engage("user", "manual again").await.unwrap();
    assert_eq!(n_of(&k), 2, "repeat engage must count once");
    assert_eq!(*m.sets.lock().unwrap(), 1, "repeat engage wrote a row");

    // Breaker / tripped-day re-engage uses the same entry point with the breaker actor.
    k.engage("breaker", "daily loss limit").await.unwrap();
    assert_eq!(n_of(&k), 3, "breaker engage must count once");

    // Reading never changes it.
    assert_eq!(k.engage_count(), k.engage_count());

    k.release(PHRASE, "user").await.unwrap();
    assert_eq!(n_of(&k), 3, "release must not change the count");
    k.engage("user", "after release").await.unwrap();
    assert_eq!(n_of(&k), 4, "engage after release must count once");
}

/// AC-431: same number of engages after a "restart" (new `KillSwitch`) still gives a value that
/// differs, because the boot id differs.
#[tokio::test]
async fn pre_restart_count_never_matches() {
    let m = Arc::new(Mem::default());
    let before = ks(&m);
    before.engage("user", "x").await.unwrap();
    let old = before.engage_count();

    let after = ks(&m); // restart: same persisted state, new process state
    after.engage("user", "x").await.unwrap();
    assert_ne!(
        old,
        after.engage_count(),
        "boot id missing from engage_count"
    );
    // Even before any engage after the restart.
    assert_ne!(old, ks(&m).engage_count());
}

/// AC-431: with zero engages on both, two switches already differ (random boot id).
#[tokio::test]
async fn boot_ids_differ_with_zero_engages() {
    let m = Arc::new(Mem::default());
    assert_ne!(ks(&m).engage_count(), ks(&m).engage_count());
}

struct FailingRepo;
impl KillSwitchRepo for FailingRepo {
    async fn is_engaged(&self) -> Result<bool, RepoError> {
        Ok(false)
    }
    async fn set(&self, _e: bool, _r: &str, _a: AuditDraft, _c: ChainFn) -> Result<(), RepoError> {
        Err(RepoError::Unavailable)
    }
}

/// AC-431 (C1): a failed engage write still counts and still latches, so a value read before it
/// can never release.
#[tokio::test]
async fn failed_engage_write_still_counts() {
    let k = KillSwitch::new(FailingRepo, Arc::new(At), PHRASE.into(), true).unwrap();
    let before = k.engage_count();
    assert!(k.engage("user", "x").await.is_err());
    assert_ne!(
        before,
        k.engage_count(),
        "failed engage write did not bump count"
    );
    assert!(k.latch_flag().load(Ordering::SeqCst));
}
