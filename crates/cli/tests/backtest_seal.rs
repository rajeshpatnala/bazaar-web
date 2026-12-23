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
    clippy::range_plus_one,
    clippy::many_single_char_names,
    clippy::items_after_statements,
    clippy::semicolon_if_nothing_returned
)]

mod backtest_support;

use backtest_support::*;
use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::provenance::hash_hex;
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
use std::path::Path;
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
    world_with(|_| {}).await
}

/// The seal world: every leg is charged on its own rate set (the shipped sets start 2026-11-20,
/// so the 2021..2026 trades would all be `Approximate`, which never counts as evidence), and
/// `tweak` may edit the temp config further (a stricter `backtest.toml`).
async fn world_with(tweak: impl FnOnce(&Path)) -> World5 {
    let mut x = ad_hoc_world(tweak).await;
    // An ad-hoc list can never pass (AC-60), so a Pass needs a named universe.
    let spec = named_spec(x.w.config.path(), "nifty50", &["ABC"], "nifty50").unwrap();
    x.a.set_universe(spec);
    x
}

/// The seal world over the ad-hoc list `["ABC"]` (no named universe).
async fn ad_hoc_world(tweak: impl FnOnce(&Path)) -> World5 {
    let config = multi_year_config();
    edit(
        config.path(),
        "charges.toml",
        "effective_from = \"2026-11-20\"",
        "effective_from = \"2020-01-01\"",
    );
    tweak(config.path());
    let mut w = World::with_config(config);
    w.add_over("ABC", A, B);
    let a = w.ok(&request_over(&["ABC"], A, B)).await;
    let cfg = BacktestConfig::load(w.config.path()).unwrap();
    let folds = split(a.bars("ABC").unwrap(), &cfg).unwrap();
    assert_eq!(folds.len(), 4, "fixture: four folds");
    World5 { w, a, folds }
}

/// The drafts: `Pass` (four folds of eight R-trades on 32 distinct dates), `Thin` (one trade a
/// fold) and `Pairs` (the same 32 trades as `Pass`, entered two to a bar: 16 distinct dates).
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Pass,
    Thin,
    Pairs,
}

fn walk(x: &World5, passing: bool) -> Result<WalkForwardDraft, AssembleError> {
    walk_shape(x, if passing { Shape::Pass } else { Shape::Thin })
}

/// The walk-forward over the fixture. The stress pass (16b2a) runs the out-of-sample windows
/// again after every base window: its windows are stamped at the config multiplier, the base
/// ones at 1, as the engine stamps what it ran.
fn walk_shape(x: &World5, shape: Shape) -> Result<WalkForwardDraft, AssembleError> {
    let stress_m = BacktestConfig::load(x.w.config.path())
        .unwrap()
        .fills
        .stress_slippage_multiplier;
    let base_oos = x.folds.len();
    let mut oos_calls = 0_usize;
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
                Window::OutOfSample if shape != Shape::Thin => (0..8)
                    .map(|j| {
                        let k = if shape == Shape::Pairs { j / 2 } else { j };
                        if j < 6 {
                            trade_at(&cost, bars, 1 + 3 * k, "60", "0.6")
                        } else {
                            trade_at(&cost, bars, 1 + 3 * k, "-30", "-0.3")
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
            let stamp_at = match window {
                Window::InSample => Decimal::ONE,
                Window::OutOfSample => {
                    oos_calls += 1;
                    if oos_calls > base_oos {
                        stress_m
                    } else {
                        Decimal::ONE
                    }
                }
            };
            Ok(out.stamped_for_test_at(&env, stamp_at))
        },
        &x.w.clock,
    );
    got.map(bazaar_cli::backtest::WalkForwardAssembled::into_draft)
}

fn draft_shape(x: &World5, shape: Shape) -> WalkForwardDraft {
    walk_shape(x, shape).unwrap_or_else(|e| panic!("fixture refused: {e:?}"))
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
/// that always passes fails the failing draft. The stored verdict is the seal's own
/// `build_verdict`; once the fingerprint check says `Same`, a verdict copied from the Assessed
/// is equal by construction, so this test cannot tell the two apart (defence in depth).
#[tokio::test]
async fn seal_assesses_its_own_draft() {
    let x = world().await;
    let cfg = shipped();

    let p = draft(&x, true);
    assert_eq!(
        p.cost_basis(),
        CostBasis::Dated,
        "fixture drift: P must be charged on dated rate sets"
    );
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

/// RISK-425-2 (tech lead decision 2): a draft that passes over an ad-hoc list is refused by the
/// record's own universe rule (AC-60), never sealed as a Pass.
#[tokio::test]
async fn seal_refuses_a_passing_adhoc_draft_naming_universe() {
    let x = ad_hoc_world(|_| {}).await;
    let p = draft(&x, true);
    let a = assess_of(&shipped(), &p);
    assert!(
        matches!(a.verdict(), Verdict::Pass { .. }),
        "fixture: the draft passes"
    );
    match refused(sealed(p, &a)) {
        SealError::Record(e) => assert_eq!(e.field(), "universe_source", "wrong rule: {e}"),
        other => panic!("expected SealError::Record, got {other:?}"),
    }
}

/// L3: the verdict agrees with the figures stored beside it.
#[tokio::test]
async fn sealed_record_figures_match_the_verdict() {
    let x = world().await;
    let cfg = shipped();
    let f = draft(&x, false);
    let a = assess_of(&cfg, &f);
    let r_trades = f.pooled_result().pooled.r_trades;
    let rec = sealed(f, &a).unwrap();
    let want = format!(
        "trades {} < {}",
        r_trades, cfg.walk_forward.min_pooled_oos_trades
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

    // F_dates: P's 32 trades entered two to a bar, so 16 distinct entry dates. The date floor is
    // the one threshold `build_verdict` reads from the config alone (the vote, the profit factor
    // and the bar were fixed at run time), so loosening it is enough for a Pass.
    let fd = draft_shape(&x, Shape::Pairs);
    assert_eq!(fd.cost_basis(), CostBasis::Dated, "fixture");
    assert_eq!(
        fail_reasons(assess_of(&shipped(), &fd).verdict()),
        vec!["entry dates 16 < 30".to_owned()],
        "fixture: the shipped config fails F_dates for exactly one reason"
    );
    let mut lax = shipped();
    lax.walk_forward.min_distinct_entry_dates = 1;
    let from_lax = assess_of(&lax, &fd);
    assert_eq!(
        from_lax.verdict(),
        &Verdict::Pass {
            basis: CostBasis::Dated
        },
        "fixture: the loosened config passes the draft the shipped one fails"
    );
    assert!(matches!(
        refused(sealed(fd, &from_lax)),
        SealError::AssessedNotForThisDraft
    ));

    // The same on a stricter loaded config: P in a world whose backtest.toml needs 40 dates.
    let y = world_with(|dir| {
        edit(
            dir,
            "backtest.toml",
            "min_distinct_entry_dates = 30",
            "min_distinct_entry_dates = 40",
        );
    })
    .await;
    let own_cfg = BacktestConfig::load(y.w.config.path()).unwrap();
    let p = draft(&y, true);
    let shipped_pass = assess_of(&shipped(), &p);
    assert_eq!(
        shipped_pass.verdict(),
        &Verdict::Pass {
            basis: CostBasis::Dated
        },
        "fixture: P has 32 distinct dates and meets every other shipped bar"
    );
    assert!(matches!(
        refused(sealed(p, &shipped_pass)),
        SealError::AssessedNotForThisDraft
    ));
    let p = draft(&y, true);
    let own = assess_of(&own_cfg, &p);
    let rec = sealed(p, &own).expect("its own Assessed seals");
    assert_eq!(
        fail_reasons(rec.verdict()),
        vec!["entry dates 32 < 40".to_owned()]
    );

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

/// RG-D9 / RG-D2: the seal judges with the config the draft parsed from the text it hashed at
/// walk time, not a reload (a re-read of `config/` at seal time, or a compiled-in default).
/// The temp `backtest.toml` here is STRICTER than the shipped one (floor 40, which needs
/// `provisional_min_trades` at 40 too), so a seal using any other config disagrees.
#[tokio::test]
async fn seal_judges_with_the_config_the_draft_hashed() {
    let strict = |dir: &Path| {
        edit(
            dir,
            "backtest.toml",
            "min_pooled_oos_trades = 30",
            "min_pooled_oos_trades = 40",
        );
        edit(
            dir,
            "backtest.toml",
            "provisional_min_trades = 30",
            "provisional_min_trades = 40",
        );
    };
    let x = world_with(strict).await;
    let walk_time_text = std::fs::read(x.w.config.path().join("backtest.toml")).unwrap();
    let own_cfg = BacktestConfig::load(x.w.config.path()).unwrap();
    assert_eq!(own_cfg.walk_forward.min_pooled_oos_trades, 40, "fixture");

    // (1) an Assessed from the shipped config (floor 30) is refused, exactly.
    let p = draft(&x, true);
    assert_eq!(
        p.pooled_result().pooled.r_trades,
        32,
        "fixture: 32 OOS trades"
    );
    let from_shipped = assess_of(&shipped(), &p);
    assert!(matches!(
        refused(sealed(p, &from_shipped)),
        SealError::AssessedNotForThisDraft
    ));

    // (2) the draft's own config seals P as a Fail whose trade-floor reason names 32 and 40.
    let p = draft(&x, true);
    let own = assess_of(&own_cfg, &p);
    let rec = sealed(p, &own).expect("the draft's own config seals");
    assert!(
        fail_reasons(rec.verdict()).contains(&"trades 32 < 40".to_owned()),
        "{:?}",
        rec.verdict()
    );

    // (3) the file is put back to the shipped text AFTER the world was assembled (the draft owns
    // the config parsed from the text it hashed): an Assessed from the reload is refused, the
    // walk-time one seals, and the record carries the hash of the walk-time text.
    std::fs::copy(
        backtest_support::repo_config().join("backtest.toml"),
        x.w.config.path().join("backtest.toml"),
    )
    .unwrap();
    let reloaded = BacktestConfig::load(x.w.config.path()).unwrap();
    assert_eq!(reloaded.walk_forward.min_pooled_oos_trades, 30, "fixture");
    let p = draft(&x, true);
    let from_reload = assess_of(&reloaded, &p);
    assert!(matches!(
        refused(sealed(p, &from_reload)),
        SealError::AssessedNotForThisDraft
    ));
    let p = draft(&x, true);
    let walk_time = assess_of(&own_cfg, &p);
    let rec = sealed(p, &walk_time).expect("the walk-time Assessed seals");
    assert_eq!(rec.backtest_config_sha256(), hash_hex(&walk_time_text));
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
