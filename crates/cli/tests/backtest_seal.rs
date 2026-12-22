//! F9E slice 16b2 acceptance tests: the seal (AC-91, AC-117 a/b/c, QUAN-419-3).
//!
//! Settled by the tech lead 2026-12-23 (shared list): `seal(draft, &Assessed, clock)` takes no
//! config (the draft privately owns the one parsed from the hashed `backtest.toml`);
//! `Assessed::fingerprint_check` gives Same / Differs / Missing; Missing is
//! `SealError::NoFingerprint`, Differs is `SealError::AssessedNotForThisDraft`; the draft is
//! taken by value and is not `Clone`; `Assessed` has a hand-written `Debug`.
//!
//! Names assumed (not in a criterion):
//! - `bazaar_cli::backtest::{seal, SealError}`; `seal(draft: WalkForwardDraft, assessed:
//!   &Assessed, clock: &dyn Clock) -> Result<BacktestRunRecord, SealError>`.
//! - `WalkForwardAssembled::into_draft(self) -> WalkForwardDraft` (a draft is owned by its
//!   assembled bundle today; the seal needs it by value).
//! - Read accessors on the draft: `pooled_result() -> &PooledWalkForwardResult` and
//!   `stress_expectancy_r() -> Option<Decimal>` (risk-guardian RG-D4: read only, no setter).
//! - `FingerprintCheck` and `Assessed::fingerprint_check(&self, cfg, result, stress, basis)`.
//! - `Assessed::missing_fingerprint_for_test() -> Assessed` (the one no-argument test-util hook;
//!   it can only yield a `None` fingerprint, never a chosen one).
//! - The walk fixture below drives `walk_forward` with the 15a closure; how the stress pass
//!   reaches the closure is slice 16b2a (AC-118): adapt `walk` in this ONE place.
//!
//! Fixture numbers: the passing draft is four folds of eight out-of-sample R-trades (six wins of
//! +60 at 0.6 R, two losses of -30 at -0.3 R) on distinct dates; the failing one has one trade a
//! fold. If the developer's pass-fixture misses a bar, tune it here with the quant-reviewer.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::range_plus_one
)]

mod backtest_support;

use backtest_support::*;
use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::types::{ChargeBreakdown, Fill, FillKind, Leg, LegInstrument, LegSide};
use bazaar_backtest::verdict::{Assessed, build_verdict};
use bazaar_backtest::walkforward::{Fold, Window, split};
use bazaar_backtest::{BacktestConfig, CostModel, HistoryPolicy, Product, Trade};
use bazaar_cli::backtest::{AssembleError, Assembly, SealError, WalkForwardDraft, seal};
use bazaar_core::backtest_run::{BacktestRunRecord, CostBasis, RunKind, Verdict};
use bazaar_core::candle::Candle;
use bazaar_core::clock::Clock;
use bazaar_core::config::{self, ChargeExchange, ChargesConfig};
use bazaar_core::money::{Price, Qty};
use bazaar_core::segment::Segment;
use bazaar_core::testutil::FakeClock;
use bazaar_risk::rules::inputs::EventFlags;
use bazaar_risk::types::Tri;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use tempfile::TempDir;

const ID: &str = "fire";
const A: NaiveDate = NaiveDate::from_ymd_opt(2021, 1, 4).unwrap();
const B: NaiveDate = NaiveDate::from_ymd_opt(2026, 3, 30).unwrap();

fn multi_year_config() -> TempDir {
    let dir = temp_config();
    edit(
        dir.path(),
        "calendar.toml",
        "covered_years = [2026]",
        "covered_years = [2021, 2022, 2023, 2024, 2025, 2026, 2027]",
    );
    edit(
        dir.path(),
        "calendar.toml",
        "effective_from = \"2026-01-01\"",
        "effective_from = \"2021-01-01\"",
    );
    dir
}

/// A 2030 instant: a wall-clock read cannot equal it.
fn clock_2030() -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2030, 3, 4, 10, 15, 0).unwrap())
}

fn table() -> toml::Table {
    "[params]\nn = 1.5\n".parse().unwrap()
}

fn one_set() -> Vec<Vec<(String, String)>> {
    vec![vec![("n".to_owned(), "1.5".to_owned())]]
}

/// A one-share trade entering on `bars[k]`, leaving on `bars[k + 1]`, real charges.
fn trade_at(cost: &CostModel<'_>, bars: &[Candle], k: usize, net_pnl: &str, r: &str) -> Trade {
    let price = Price::snap_to_tick(d("100"), d("0.05")).unwrap();
    let fill = |side, kind, at: &Candle| {
        let leg = Leg {
            instrument_token: 7,
            symbol: "ABC".into(),
            segment: Segment::Equity,
            instrument: LegInstrument::Cash,
            product: Product::Delivery,
            side,
            qty: Qty(10),
            price,
            trade_date: bar_date(at),
        };
        Fill {
            charges: cost.charges_excl_dp(&leg).unwrap(),
            leg,
            kind,
            bar_time: at.close_time(),
            reference_price: price,
            slippage_per_unit: Decimal::ZERO,
        }
    };
    let entry = fill(LegSide::Buy, FillKind::Entry, &bars[k]);
    let exit = fill(LegSide::Sell, FillKind::TimeExit, &bars[k + 1]);
    let (x, y) = (&entry.charges, &exit.charges);
    let charges = ChargeBreakdown {
        brokerage: x.brokerage + y.brokerage,
        stt: x.stt + y.stt,
        exchange_txn: x.exchange_txn + y.exchange_txn,
        gst: x.gst + y.gst,
        sebi: x.sebi + y.sebi,
        stamp: x.stamp + y.stamp,
        dp: Decimal::ZERO,
    };
    let net_pnl = d(net_pnl);
    Trade {
        strategy_id: "fire".into(),
        gross_pnl: net_pnl + charges.total().unwrap(),
        net_pnl,
        charges,
        risk_inr: d("100"),
        r_multiple: Some(d(r)),
        regime: None,
        entry,
        exit,
    }
}

struct World5 {
    w: World,
    a: Assembly,
    folds: Vec<Fold>,
}

async fn world() -> World5 {
    let mut w = World::with_config(multi_year_config());
    w.add_over("ABC", A, B);
    let a = w.ok(&request_over(&["ABC"], A, B)).await;
    let cfg = BacktestConfig::load(w.config.path()).unwrap();
    let folds = split(a.bars("ABC").unwrap(), &cfg).unwrap();
    assert_eq!(folds.len(), 4, "fixture: four folds");
    World5 { w, a, folds }
}

/// Out-of-sample trades per fold: `passing` gives eight R-trades, otherwise one.
fn walk(x: &World5, passing: bool) -> Result<WalkForwardDraft, AssembleError> {
    let charges = config::load::<ChargesConfig>(x.w.config.path()).unwrap();
    let cost = CostModel::new(&charges, HistoryPolicy::LatestForAll, ChargeExchange::Nse);
    let all = x.a.bars("ABC").unwrap().to_vec();
    let events = |_: NaiveDate| EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    };
    let got = x.a.walk_forward(
        "ABC",
        ID,
        1,
        &table(),
        &one_set(),
        d("500000"),
        "it",
        &events,
        &mut |window, _c, _set, bars, env| {
            let first = bar_date(&bars[0]);
            let _k = x
                .folds
                .iter()
                .position(|f| {
                    let start = match window {
                        Window::InSample => f.is.start,
                        Window::OutOfSample => f.oos.start,
                    };
                    bar_date(&all[start]) == first
                })
                .expect("a window of one fold");
            let trades = match window {
                Window::InSample => vec![
                    trade_at(&cost, bars, 1, "100", "1"),
                    trade_at(&cost, bars, 1, "-5", "-0.05"),
                ],
                Window::OutOfSample if passing => (0..8)
                    .map(|j| {
                        if j < 6 {
                            trade_at(&cost, bars, 1 + 3 * j, "60", "0.6")
                        } else {
                            trade_at(&cost, bars, 1 + 3 * j, "-30", "-0.3")
                        }
                    })
                    .collect(),
                Window::OutOfSample => vec![trade_at(&cost, bars, 1, "50", "0.5")],
            };
            // A fake gate reads the calendar once per entry, as the real gate does.
            let _asked: Vec<_> = trades
                .iter()
                .map(|t| (env.events)(t.entry.leg.trade_date))
                .collect();
            let out = RunOutput::hand_built(trades, d("500000"));
            Ok(out.stamped_for_test(&env))
        },
        &x.w.clock,
    );
    got.map(bazaar_cli::backtest::WalkForwardAssembled::into_draft)
}

fn draft(x: &World5, passing: bool) -> WalkForwardDraft {
    walk(x, passing).unwrap_or_else(|e| panic!("fixture refused: {e:?}"))
}

fn shipped() -> BacktestConfig {
    BacktestConfig::load(&backtest_support::repo_config()).unwrap()
}

/// The assessment of exactly this draft under `cfg`.
fn assess_of(cfg: &BacktestConfig, d: &WalkForwardDraft) -> Assessed {
    build_verdict(
        cfg,
        d.pooled_result(),
        d.stress_expectancy_r(),
        d.cost_basis(),
    )
}

fn sealed(d: WalkForwardDraft, a: &Assessed) -> Result<BacktestRunRecord, SealError> {
    seal(d, a, &clock_2030())
}

fn refused(r: Result<BacktestRunRecord, SealError>) -> SealError {
    match r {
        Ok(rec) => panic!(
            "expected a refusal, got a record with verdict {:?}",
            rec.verdict()
        ),
        Err(e) => e,
    }
}

fn fail_reasons(v: &Verdict) -> Vec<String> {
    match v {
        Verdict::Fail { reasons } => reasons.clone(),
        other => panic!("expected Fail, got {other:?}"),
    }
}

/// AC-117 a: each draft is judged by the seal's own `build_verdict` over its own figures. A seal
/// that always passes, or always copies the Assessed's Pass, fails one of the two drafts.
#[tokio::test]
async fn seal_assesses_its_own_draft() {
    let x = world().await;
    let cfg = shipped();

    let p = draft(&x, true);
    let p_expect = assess_of(&cfg, &p);
    let p_basis = p.cost_basis();
    let p_rec = sealed(p, &p_expect).expect("the passing draft seals");
    assert_eq!(p_rec.verdict(), p_expect.verdict());
    assert_eq!(p_rec.verdict(), &Verdict::Pass { basis: p_basis });
    assert_eq!(
        p_rec.cost_basis(),
        p_basis,
        "Pass basis == the record's cost basis"
    );

    let f = draft(&x, false);
    let f_expect = assess_of(&cfg, &f);
    let reasons = fail_reasons(f_expect.verdict());
    let f_rec = sealed(f, &f_expect).expect("a failing draft seals too: failed trials count");
    assert_eq!(
        fail_reasons(f_rec.verdict()),
        reasons,
        "every reason, in order"
    );
    assert!(
        reasons.iter().any(|r| r.starts_with("trades ")),
        "the fixture fails the pooled trade floor: {reasons:?}"
    );
}

/// L3: the verdict agrees with the figures stored beside it.
#[tokio::test]
async fn sealed_record_figures_match_the_verdict() {
    let x = world().await;
    let cfg = shipped();
    let f = draft(&x, false);
    let a = assess_of(&cfg, &f);
    let rec = sealed(f, &a).unwrap();
    let want = format!(
        "trades {} < {}",
        rec.pooled().trades,
        cfg.walk_forward.min_pooled_oos_trades
    );
    assert!(
        fail_reasons(rec.verdict()).contains(&want),
        "{want} not in {:?}",
        rec.verdict()
    );
}

/// AC-91: the sealed record carries the draft's figures and the injected clock.
#[tokio::test]
async fn walk_forward_draft_seals_only_with_a_built_verdict() {
    let x = world().await;
    let cfg = shipped();
    let p = draft(&x, true);
    let a = assess_of(&cfg, &p);
    let (params, c_sha, b_sha) = (
        p.params_sha256().to_owned(),
        p.charges_config_sha256().to_owned(),
        p.backtest_config_sha256().to_owned(),
    );
    let (folds, pooled, basis, ibasis, trials) = (
        p.folds().to_vec(),
        p.pooled().clone(),
        p.cost_basis(),
        p.instrument_basis(),
        p.trials(),
    );
    let rec = sealed(p, &a).unwrap();
    assert_eq!(
        rec.created_at(),
        clock_2030().now_ist(),
        "from the injected Clock"
    );
    assert_eq!(rec.kind(), RunKind::WalkForward);
    assert_eq!(rec.params_sha256(), params);
    assert_eq!(rec.charges_config_sha256(), c_sha);
    assert_eq!(rec.backtest_config_sha256(), b_sha);
    assert_eq!(rec.folds(), folds.as_slice());
    assert_eq!(rec.pooled(), &pooled);
    assert_eq!(rec.cost_basis(), basis);
    assert_eq!(rec.instrument_basis(), ibasis);
    assert_eq!(rec.trials(), trials);
}

/// AC-117 b: an Assessed for other figures is refused with exactly `AssessedNotForThisDraft`,
/// and each single changed input is enough.
#[tokio::test]
async fn seal_refuses_assessed_from_another_run() {
    let x = world().await;
    let cfg = shipped();

    // Two drafts: P passes, F fails. P's Assessed on F and F's on P are both refused.
    let (p, f) = (draft(&x, true), draft(&x, false));
    let (a_p, a_f) = (assess_of(&cfg, &p), assess_of(&cfg, &f));
    assert!(matches!(
        refused(sealed(f, &a_p)),
        SealError::AssessedNotForThisDraft
    ));
    assert!(matches!(
        refused(sealed(p, &a_f)),
        SealError::AssessedNotForThisDraft
    ));

    // (i) a hand-built clone of the result with one field changed.
    let p = draft(&x, true);
    let mut r = p.pooled_result().clone();
    r.assessment.meets_pooled_bar = !r.assessment.meets_pooled_bar;
    let forged = build_verdict(&cfg, &r, p.stress_expectancy_r(), p.cost_basis());
    assert!(matches!(
        refused(sealed(p, &forged)),
        SealError::AssessedNotForThisDraft
    ));

    // (ii) only the stress figure differs.
    let p = draft(&x, true);
    let s = p
        .stress_expectancy_r()
        .map_or(d("0.0001"), |v| v + d("0.0001"));
    let forged = build_verdict(&cfg, p.pooled_result(), Some(s), p.cost_basis());
    assert!(matches!(
        refused(sealed(p, &forged)),
        SealError::AssessedNotForThisDraft
    ));

    // (iii) only the basis differs: no Approximate-to-Dated laundering.
    let p = draft(&x, true);
    assert_eq!(p.cost_basis(), CostBasis::Dated);
    let forged = build_verdict(
        &cfg,
        p.pooled_result(),
        p.stress_expectancy_r(),
        CostBasis::Approximate,
    );
    assert!(matches!(
        refused(sealed(p, &forged)),
        SealError::AssessedNotForThisDraft
    ));

    // Control: its own Assessed seals.
    let p = draft(&x, true);
    let own = assess_of(&cfg, &p);
    assert!(sealed(p, &own).is_ok());
}

/// RG-D2: the thresholds are those of the config the draft recorded (by hash), never a caller's.
#[tokio::test]
async fn seal_refuses_a_loosened_config() {
    let x = world().await;
    let mut lax = shipped();
    lax.walk_forward.min_pooled_oos_trades = 1;
    lax.walk_forward.min_distinct_entry_dates = 1;
    lax.evidence.min_expectancy_r = Decimal::ZERO;

    let f = draft(&x, false);
    let from_lax = assess_of(&lax, &f);
    assert!(
        matches!(from_lax.verdict(), Verdict::Pass { .. }),
        "fixture: the loosened config passes the draft the shipped one fails: {:?}",
        from_lax.verdict()
    );
    assert!(matches!(
        refused(sealed(f, &from_lax)),
        SealError::AssessedNotForThisDraft
    ));

    // Each single loosened threshold is enough for a refusal: trade floor, folds, expectancy,
    // profit-factor floor (a fingerprint over only some of them fails one case).
    type Loosen = fn(&mut BacktestConfig);
    let each: [(&str, Loosen); 4] = [
        ("min_pooled_oos_trades", |c| {
            c.walk_forward.min_pooled_oos_trades -= 1
        }),
        ("min_folds", |c| c.walk_forward.min_folds -= 1),
        ("min_expectancy_r", |c| {
            c.evidence.min_expectancy_r -= d("0.01")
        }),
        ("min_profit_factor", |c| {
            c.evidence.min_profit_factor -= d("0.01")
        }),
    ];
    for (name, loosen) in each {
        let mut c = shipped();
        loosen(&mut c);
        let f = draft(&x, false);
        let a = assess_of(&c, &f);
        assert!(
            matches!(refused(sealed(f, &a)), SealError::AssessedNotForThisDraft),
            "{name}"
        );
    }

    // Control: the shipped config seals the same draft as a Fail.
    let f = draft(&x, false);
    let own = assess_of(&shipped(), &f);
    let rec = sealed(f, &own).unwrap();
    assert!(matches!(rec.verdict(), Verdict::Fail { .. }));
}

/// AC-117 c: a `None` fingerprint is `NoFingerprint`, exactly, never `AssessedNotForThisDraft`
/// and never accepted; two such values with the same verdict are not "equal" for the seal.
#[tokio::test]
async fn seal_refuses_assessed_with_no_fingerprint() {
    let x = world().await;
    let cfg = shipped();
    let f = draft(&x, false);
    let blank = Assessed::missing_fingerprint_for_test();
    assert!(
        matches!(blank.verdict(), Verdict::Fail { .. }),
        "the hook is a fixed Fail"
    );
    assert!(matches!(
        refused(sealed(f, &blank)),
        SealError::NoFingerprint
    ));

    // Even an Assessed that equals the draft's own in every public way is refused once its
    // fingerprint is gone: the seal never uses `==`.
    let p = draft(&x, true);
    let own = assess_of(&cfg, &p);
    assert!(matches!(
        refused(sealed(p, &Assessed::missing_fingerprint_for_test())),
        SealError::NoFingerprint
    ));
    let p = draft(&x, true);
    assert!(sealed(p, &own).is_ok(), "control: the real one seals");
}

/// QUAN-419-3: no error text and no Debug output shows a fingerprint number.
#[tokio::test]
async fn assessed_never_shows_its_fingerprint_in_seal_errors() {
    let x = world().await;
    let cfg = shipped();
    let (p, f) = (draft(&x, true), draft(&x, false));
    let a_p = assess_of(&cfg, &p);
    let e1 = refused(sealed(f, &a_p));
    let e2 = refused(sealed(p, &Assessed::missing_fingerprint_for_test()));
    for e in [e1, e2] {
        for text in [format!("{e}"), format!("{e:?}")] {
            assert!(!text.to_lowercase().contains("fingerprint"), "{text}");
            let mut run = 0;
            for ch in text.chars() {
                run = if ch.is_ascii_digit() { run + 1 } else { 0 };
                assert!(run < 10, "10+ digits in {text}");
            }
        }
    }
}
