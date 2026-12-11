//! Strategy lab slice 0 acceptance tests: `LabRow`, its label and the ranking (AC-2, AC-13, AC-14,
//! AC-18). Every expected figure is worked out below from the fixture's own trades, never a dummy.
//!
//! Names assumed (not in the criteria), all in `bazaar_cli::lab`:
//! - `LabRow::new(parts: LabRowParts, cfg: &BacktestConfig) -> Result<LabRow, LabRowError>`;
//!   `LabRowParts` has the public fields used in `Scn::parts`: the per-trade OOS lists
//!   (`trade_nets` = net Rs after charges, `trade_rs` = R multiples) the figures must agree with,
//!   `capital`, the declared figures, `folds_total`, `folds_non_thin`, `oos_is_ratio` (inputs of
//!   the label check, not shown on the row), and the declared `label`.
//! - `LabLabel::{LowEvidence, Provisional, Trusted}` (typed enum).
//! - refusals: `LabRowError::Inconsistent { field }` and `LabRowError::ControlChar { field }`,
//!   `field: &'static str` named like the `LabRowParts` field (`warnings` for any warning).
//! - `LabRow` public fields named like the parts; `profit_factor`/`expectancy_r` are `Option`
//!   (no losing trade / no trade gives `None`, never a made-up 0).
//! - `rank_rows(Vec<LabRow>) -> LabRanking { ranked, low_evidence }` (D3: passing rows by OOS
//!   profit factor then expectancy R, both descending; every `LowEvidence` row in its own group).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::str::FromStr;

use bazaar_backtest::BacktestConfig;
use bazaar_cli::lab::{LabLabel, LabRow, LabRowError, LabRowParts, rank_rows};
use rust_decimal::Decimal;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn cfg() -> BacktestConfig {
    BacktestConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")).unwrap()
}

/// The figures a row must show, worked out from the trades (an independent calculation).
struct Figures {
    trades: u32,
    net: Decimal,
    pf: Option<Decimal>,
    exp: Option<Decimal>,
    dd_rs: Decimal,
    dd_pct: Decimal,
}

fn figures(nets: &[Decimal], rs: &[Decimal], capital: Decimal) -> Figures {
    let wins: Decimal = nets.iter().filter(|n| **n > Decimal::ZERO).sum();
    let losses: Decimal = -nets.iter().filter(|n| **n < Decimal::ZERO).sum::<Decimal>();
    let (mut eq, mut peak, mut dd) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    for n in nets {
        eq += *n;
        peak = peak.max(eq);
        dd = dd.max(peak - eq);
    }
    let n_r = Decimal::from(rs.len());
    Figures {
        trades: u32::try_from(nets.len()).unwrap(),
        net: nets.iter().sum(),
        pf: (losses > Decimal::ZERO).then(|| wins / losses),
        exp: (!rs.is_empty()).then(|| rs.iter().sum::<Decimal>() / n_r),
        dd_rs: dd,
        dd_pct: dd / capital * Decimal::ONE_HUNDRED,
    }
}

/// A scenario: wins first, then losses (so the drawdown is the whole loss run).
#[derive(Clone)]
struct Scn {
    wins: usize,
    win_rs: &'static str,
    win_r: &'static str,
    losses: usize,
    loss_rs: &'static str,
    loss_r: &'static str,
    folds_total: u32,
    folds_non_thin: u32,
    folds_profitable: u32,
    oos_is: &'static str,
    trials: u32,
    regimes: u32,
}

/// 15 wins of 26 and 15 losses of 20: 30 trades, PF 390/300 = 1.3 exactly, expectancy 0.15R,
/// 3 of 4 folds profitable (75%), OOS/IS 0.6, one trial: sits on the edge of every bar.
fn edge() -> Scn {
    Scn {
        wins: 15,
        win_rs: "26",
        win_r: "0.5",
        losses: 15,
        loss_rs: "20",
        loss_r: "0.2",
        folds_total: 4,
        folds_non_thin: 4,
        folds_profitable: 3,
        oos_is: "0.6",
        trials: 1,
        regimes: 1,
    }
}

const CAPITAL: &str = "100000";

impl Scn {
    fn lists(&self) -> (Vec<Decimal>, Vec<Decimal>) {
        let mut nets = vec![d(self.win_rs); self.wins];
        nets.extend(vec![-d(self.loss_rs); self.losses]);
        let mut rs = vec![d(self.win_r); self.wins];
        rs.extend(vec![-d(self.loss_r); self.losses]);
        (nets, rs)
    }

    fn parts(&self, label: LabLabel) -> LabRowParts {
        let (nets, rs) = self.lists();
        let f = figures(&nets, &rs, d(CAPITAL));
        LabRowParts {
            strategy_id: "donchian_breakout".into(),
            params_text: "entry_n=20;stop_atr_mult=2.5".into(),
            trade_nets: nets,
            trade_rs: rs,
            capital: d(CAPITAL),
            trades: f.trades,
            net_after_charges: f.net,
            profit_factor: f.pf,
            expectancy_r: f.exp,
            max_drawdown_rs: f.dd_rs,
            max_drawdown_pct: f.dd_pct,
            folds_profitable: self.folds_profitable,
            folds_non_thin: self.folds_non_thin,
            folds_total: self.folds_total,
            oos_is_ratio: d(self.oos_is),
            regimes_covered: self.regimes,
            label,
            trials: self.trials,
            warnings: vec!["Low evidence: few trades".into()],
        }
    }

    fn build(&self, label: LabLabel) -> Result<LabRow, LabRowError> {
        LabRow::new(self.parts(label), &cfg())
    }
}

fn inconsistent(field: &'static str) -> LabRowError {
    LabRowError::Inconsistent { field }
}

#[test]
fn lab_row_accepts_consistent_figures_and_keeps_them_exact() {
    let s = edge();
    let row = s.build(LabLabel::Provisional).unwrap();
    // 390 - 300 = 90 net; PF 1.3; expectancy (7.5 - 3.0) / 30 = 0.15; drawdown = the 300 loss run.
    assert_eq!(row.trades, 30);
    assert_eq!(row.net_after_charges, d("90"));
    assert_eq!(row.profit_factor, Some(d("1.3")));
    assert_eq!(row.expectancy_r, Some(d("0.15")));
    assert_eq!(row.max_drawdown_rs, d("300"));
    assert_eq!(row.max_drawdown_pct, d("0.3"));
    assert_eq!(row.trials, 1);
}

#[test]
fn lab_row_keeps_a_value_beyond_f64_precision() {
    // A net with a 1e-20 tail: through f64 the tail is lost and the sum no longer matches.
    let mut p = edge().parts(LabLabel::Provisional);
    p.trade_nets[0] = d("26.00000000000000000001");
    let f = figures(&p.trade_nets, &p.trade_rs, p.capital);
    p.net_after_charges = f.net;
    p.profit_factor = f.pf;
    p.max_drawdown_rs = f.dd_rs;
    p.max_drawdown_pct = f.dd_pct;
    let row = LabRow::new(p, &cfg()).unwrap();
    assert_eq!(row.net_after_charges, d("90.00000000000000000001"));
}

#[test]
fn lab_row_refuses_inconsistent_figures() {
    type Edit = fn(&mut LabRowParts);
    let cases: [(&str, Edit); 8] = [
        ("trades", |p| p.trades += 1),
        ("net_after_charges", |p| p.net_after_charges += d("1")),
        ("profit_factor", |p| p.profit_factor = Some(d("1.4"))),
        ("profit_factor", |p| p.profit_factor = None), // there are losing trades
        ("expectancy_r", |p| p.expectancy_r = Some(d("0.2"))),
        ("max_drawdown_rs", |p| p.max_drawdown_rs = d("299")),
        ("max_drawdown_pct", |p| p.max_drawdown_pct = d("0.31")),
        // profitable folds cannot exceed the non-thin folds they are counted among
        ("folds_profitable", |p| {
            p.folds_profitable = p.folds_non_thin + 1
        }),
    ];
    for (field, edit) in cases {
        let mut p = edge().parts(LabLabel::Provisional);
        edit(&mut p);
        assert_eq!(
            LabRow::new(p, &cfg()).unwrap_err(),
            inconsistent(field),
            "{field}"
        );
    }
}

#[test]
fn lab_row_refuses_zero_trades_with_figures() {
    let zero = Scn {
        wins: 0,
        losses: 0,
        folds_non_thin: 0,
        folds_profitable: 0,
        folds_total: 0,
        ..edge()
    };
    let row = zero.build(LabLabel::LowEvidence).unwrap();
    assert_eq!((row.trades, row.net_after_charges), (0, Decimal::ZERO));
    assert_eq!((row.profit_factor, row.expectancy_r), (None, None));
    let mut p = zero.parts(LabLabel::LowEvidence);
    p.net_after_charges = d("10");
    assert_eq!(
        LabRow::new(p, &cfg()).unwrap_err(),
        inconsistent("net_after_charges")
    );
    let mut p = zero.parts(LabLabel::LowEvidence);
    p.profit_factor = Some(Decimal::ZERO);
    assert_eq!(
        LabRow::new(p, &cfg()).unwrap_err(),
        inconsistent("profit_factor")
    );
    // A zero-trade row can never be called Provisional.
    assert_eq!(
        zero.build(LabLabel::Provisional).unwrap_err(),
        inconsistent("label")
    );
}

/// Each case sits ONE step from the penalised bar; the label must follow the bar in both
/// directions (a passing row called Low evidence is as wrong as a failing row called Provisional).
#[test]
fn lab_row_label_agrees_with_the_penalised_bar() {
    use LabLabel::{LowEvidence, Provisional, Trusted};
    let e = edge;
    let cases: Vec<(&str, Scn, LabLabel)> = vec![
        ("the edge row passes", e(), Provisional),
        (
            "29 trades (PF 1.4)",
            Scn {
                wins: 14,
                win_rs: "30",
                losses: 15,
                ..e()
            },
            LowEvidence,
        ),
        (
            "3 folds",
            Scn {
                folds_total: 3,
                folds_non_thin: 3,
                folds_profitable: 2,
                ..e()
            },
            LowEvidence,
        ),
        (
            "3 of 5 non-thin = 60% passes",
            Scn {
                folds_non_thin: 5,
                folds_profitable: 3,
                folds_total: 5,
                ..e()
            },
            Provisional,
        ),
        (
            "4 of 7 non-thin = 57% fails",
            Scn {
                folds_non_thin: 7,
                folds_profitable: 4,
                folds_total: 7,
                ..e()
            },
            LowEvidence,
        ),
        (
            "PF 1.29",
            Scn {
                win_rs: "25.8",
                ..e()
            },
            LowEvidence,
        ),
        (
            "OOS/IS 0.5 passes",
            Scn {
                oos_is: "0.5",
                ..e()
            },
            Provisional,
        ),
        (
            "OOS/IS 0.49 fails",
            Scn {
                oos_is: "0.49",
                ..e()
            },
            LowEvidence,
        ),
        (
            "expectancy 0.10 passes",
            Scn {
                loss_r: "0.3",
                ..e()
            },
            Provisional,
        ),
        (
            "expectancy 0.095 fails",
            Scn {
                loss_r: "0.31",
                ..e()
            },
            LowEvidence,
        ),
        // 5 trials: bar PF 1.3 + 0.1 = 1.4 (policy section 4)
        (
            "5 trials, PF 1.3 fails",
            Scn { trials: 5, ..e() },
            LowEvidence,
        ),
        (
            "5 trials, PF 1.4 passes",
            Scn {
                trials: 5,
                win_rs: "28",
                ..e()
            },
            Provisional,
        ),
        // 100 trades and 2 regimes is Trusted; 100 trades with one regime stays Provisional.
        (
            "100 trades, 2 regimes",
            Scn {
                wins: 50,
                win_rs: "40",
                losses: 50,
                loss_rs: "20",
                regimes: 2,
                ..e()
            },
            Trusted,
        ),
        (
            "100 trades, 1 regime",
            Scn {
                wins: 50,
                win_rs: "40",
                losses: 50,
                loss_rs: "20",
                regimes: 1,
                ..e()
            },
            Provisional,
        ),
        // More than 10 trials caps the label at Provisional even with 100 trades and 2 regimes
        // (tier 2 adds 0.2 to the bar: PF 2.0 clears 1.5).
        (
            "11 trials caps at Provisional",
            Scn {
                wins: 50,
                win_rs: "40",
                losses: 50,
                loss_rs: "20",
                regimes: 2,
                trials: 11,
                ..e()
            },
            Provisional,
        ),
    ];
    for (name, scn, want) in cases {
        assert!(scn.build(want).is_ok(), "{name}: {want:?} refused");
        for other in [LowEvidence, Provisional, Trusted] {
            if other != want {
                assert_eq!(
                    scn.build(other).unwrap_err(),
                    inconsistent("label"),
                    "{name}: {other:?} accepted"
                );
            }
        }
    }
}

#[test]
fn lab_row_refuses_control_chars() {
    let hostile = ["\n", "\r", "\u{7}", "\u{1b}[31m", "\0", "\u{7f}", "\t"];
    for bad in hostile {
        let mut p = edge().parts(LabLabel::Provisional);
        p.strategy_id = format!("donchian{bad}breakout");
        assert_eq!(
            LabRow::new(p, &cfg()).unwrap_err(),
            LabRowError::ControlChar {
                field: "strategy_id"
            },
            "{bad:?}"
        );
        let mut p = edge().parts(LabLabel::Provisional);
        p.params_text = format!("entry_n=20{bad}stop_atr_mult=2.5");
        assert_eq!(
            LabRow::new(p, &cfg()).unwrap_err(),
            LabRowError::ControlChar {
                field: "params_text"
            },
            "{bad:?}"
        );
        // Only the SECOND warning is hostile: one clean warning is not enough.
        let mut p = edge().parts(LabLabel::Provisional);
        p.warnings = vec!["few trades".into(), format!("approximate{bad}charges")];
        assert_eq!(
            LabRow::new(p, &cfg()).unwrap_err(),
            LabRowError::ControlChar { field: "warnings" },
            "{bad:?}"
        );
    }
    // Plain text with spaces, punctuation, a rupee sign and no warnings is accepted.
    let mut p = edge().parts(LabLabel::Provisional);
    p.warnings = vec!["net Rs 90 (₹), 30 trades; approximate charges".into()];
    assert!(LabRow::new(p, &cfg()).is_ok());
}

#[test]
fn lab_row_label_is_a_typed_enum() {
    // Compile-time proof: a label is one of three variants, `match` is exhaustive without `_`.
    let row = edge().build(LabLabel::Provisional).unwrap();
    let text = match row.label {
        LabLabel::LowEvidence => "Low evidence",
        LabLabel::Provisional => "Provisional",
        LabLabel::Trusted => "Trusted",
    };
    assert_eq!(text, "Provisional");
}

fn row(scn: &Scn, label: LabLabel, id: &str) -> LabRow {
    let mut p = scn.parts(label);
    p.strategy_id = id.into();
    LabRow::new(p, &cfg()).unwrap()
}

#[test]
fn lab_low_evidence_rows_never_rank_above_passing_rows() {
    use LabLabel::{LowEvidence, Provisional};
    // Passing: A PF 2.0, B PF 1.5 with expectancy 0.9R, C PF 1.5 with expectancy 0.3R.
    let a = Scn {
        wins: 15,
        win_rs: "40",
        ..edge()
    }; // 600 / 300 = 2.0
    let b = Scn {
        win_rs: "30",
        win_r: "1.4",
        ..edge()
    }; // 450 / 300 = 1.5, (21 - 3) / 30 = 0.6
    let c = Scn {
        win_rs: "30",
        win_r: "0.7",
        ..edge()
    }; // 1.5, (10.5 - 3) / 30 = 0.25
    // Failing: huge net and PF but 29 trades; and a zero-trade row.
    let big = Scn {
        wins: 14,
        win_rs: "900",
        losses: 15,
        ..edge()
    };
    let zero = Scn {
        wins: 0,
        losses: 0,
        folds_total: 0,
        folds_non_thin: 0,
        folds_profitable: 0,
        ..edge()
    };
    let rows = |order: [usize; 5]| {
        let all = [
            row(&a, Provisional, "a"),
            row(&b, Provisional, "b"),
            row(&c, Provisional, "c"),
            row(&big, LowEvidence, "big"),
            row(&zero, LowEvidence, "zero"),
        ];
        order.map(|i| all[i].clone()).to_vec()
    };
    // Input order must not matter: forward, reversed and shuffled give the same ranking.
    for order in [[0, 1, 2, 3, 4], [4, 3, 2, 1, 0], [3, 2, 4, 0, 1]] {
        let got = rank_rows(rows(order));
        let ids = |v: &[LabRow]| v.iter().map(|r| r.strategy_id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&got.ranked), ["a", "b", "c"], "{order:?}");
        let mut low = ids(&got.low_evidence);
        low.sort();
        assert_eq!(low, ["big", "zero"], "{order:?}");
        assert!(got.ranked.iter().all(|r| r.label != LowEvidence));
        assert!(got.low_evidence.iter().all(|r| r.label == LowEvidence));
    }
}
