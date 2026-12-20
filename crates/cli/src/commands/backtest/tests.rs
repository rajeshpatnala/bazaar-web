use crate::backtest::MAX_SYMBOL_LEN;

use super::*;

#[test]
fn strategy_id_allow_list() {
    assert_eq!(
        check_strategy("donchian_breakout").unwrap(),
        "donchian_breakout"
    );
    for bad in [
        "",
        "Zqjx",
        "zqj-x",
        "zqj x",
        "zqj\u{7}",
        "zqj\n",
        "zqj\u{202e}",
        "zqjé",
    ] {
        let e = check_strategy(bad).unwrap_err();
        assert!(matches!(e, BacktestCmdError::Strategy(_)), "{bad:?}");
        let shown = format!("{e} | {e:?}");
        assert!(shown.starts_with("--strategy: "), "{shown}");
        assert!(!shown.to_lowercase().contains("zqj"), "echoed: {shown}");
    }
    let long = "a".repeat(MAX_LABEL_LEN + 1);
    assert!(matches!(
        check_strategy(&long),
        Err(BacktestCmdError::Strategy("too long"))
    ));
    assert!(check_strategy(&"a".repeat(MAX_LABEL_LEN)).is_ok());
}

#[test]
fn symbols_are_trimmed_uppercased_and_checked() {
    assert_eq!(
        canonical_symbols(" tcs , m&m,Bajaj-Auto").unwrap(),
        ["TCS", "M&M", "BAJAJ-AUTO"]
    );
    let twice = canonical_symbols("TCS, tcs").unwrap_err();
    assert_eq!(twice.to_string(), "--symbols: a symbol is listed twice");
    // Only spaces are trimmed: other whitespace and controls are refused, not stripped.
    for bad in [
        "",
        "TCS,",
        ",TCS",
        "\u{a0}QZX",
        "QZX\n",
        "\tQZX",
        "QZ.X",
        "QZX\u{2028}Y",
        "QZX\u{202e}Y",
    ] {
        let e = canonical_symbols(bad).unwrap_err();
        let shown = format!("{e} | {e:?}");
        assert!(
            shown.starts_with("--symbols: each symbol"),
            "{bad:?}: {shown}"
        );
        assert!(!shown.contains("QZ"), "echoed: {shown}");
    }
    let cap = "Q".repeat(MAX_SYMBOL_LEN);
    assert!(canonical_symbols(&format!("{cap}Q")).is_err());
    assert_eq!(canonical_symbols(&cap.to_lowercase()).unwrap(), [cap]);
}

#[test]
fn symbol_count_is_capped() {
    let list = |n: usize| {
        (0..n)
            .map(|i| format!("S{i}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    assert_eq!(
        canonical_symbols(&list(MAX_SYMBOLS)).unwrap().len(),
        MAX_SYMBOLS
    );
    let e = canonical_symbols(&list(MAX_SYMBOLS + 1)).unwrap_err();
    assert!(
        matches!(e, BacktestCmdError::Symbols("too many symbols")),
        "{e:?}"
    );
    assert_eq!(e.to_string(), "--symbols: too many symbols");
}

#[test]
fn data_errors_point_at_the_price_fetch_and_others_do_not() {
    let date = NaiveDate::from_ymd_opt(2026, 11, 23).unwrap();
    for e in [
        AssembleError::UnadjustedCandle {
            symbol: "INFY".into(),
            date,
        },
        AssembleError::MissingTradingDay {
            symbol: "INFY".into(),
            date,
        },
    ] {
        let e: BacktestCmdError = e.into();
        assert!(matches!(e, BacktestCmdError::Data(_)));
        let t = e.to_string();
        assert!(
            t.starts_with("INFY:") && t.ends_with("run the price fetch first"),
            "{t}"
        );
    }
    for e in [
        AssembleError::InvalidRequest { field: "universe" },
        AssembleError::NonTradingDayBar {
            symbol: "INFY".into(),
            date,
        },
    ] {
        let e: BacktestCmdError = e.into();
        assert!(matches!(e, BacktestCmdError::Run(_)));
        assert!(!e.to_string().contains("price fetch"), "{e}");
    }
    assert_eq!(parse_day("2026-11-23"), Some(date));
    assert_eq!(parse_day("23-11-2026"), None);
    assert!(PARTIAL_BANNER.contains("not evidence"));
}

#[test]
fn a_config_load_failure_is_the_config_refusal_not_a_data_gap() {
    let e = config_error(&bazaar_core::config::ConfigError::Invalid {
        file: "strategies.toml",
        key: "bad".to_owned(),
        reason: "out of range".to_owned(),
    });
    assert!(
        matches!(&e, BacktestCmdError::Run(AssembleError::Config(t))
            if t == "strategies.toml: a value is out of range or inconsistent"),
        "{e:?}"
    );
    assert!(!e.to_string().contains("price fetch"), "{e}");
}

#[test]
fn config_load_failure_text_has_no_path() {
    use bazaar_core::config::ConfigError;
    let leak = "/Users/someone/secret/config/risk.toml: token = \"abc\"";
    let errors = [
        ConfigError::Io {
            file: "risk.toml",
            source: std::io::Error::new(std::io::ErrorKind::NotFound, leak),
        },
        ConfigError::Parse {
            file: "risk.toml",
            line: Some(3),
            message: leak.to_owned(),
        },
        ConfigError::Invalid {
            file: "risk.toml",
            key: leak.to_owned(),
            reason: leak.to_owned(),
        },
    ];
    let expected = [
        "config: risk.toml: cannot read the file",
        "config: risk.toml: not valid for its schema (line 3)",
        "config: risk.toml: a value is out of range or inconsistent",
    ];
    for (e, want) in errors.iter().zip(expected) {
        let text = config_error(e).to_string();
        assert_eq!(text, want);
        for part in ["/Users", "secret", "token", "abc"] {
            assert!(!text.contains(part), "{part} leaked: {text}");
        }
    }
}

#[test]
fn report_refuses_totals_that_would_overflow() {
    let run = RunOutput {
        trades: Vec::new(),
        equity: Vec::new(),
        skipped: u32::MAX,
        order_cap_skips: 0,
        lot_skips: Vec::new(),
        snapshot_dates: Vec::new(),
        close_method_changes: Vec::new(),
        capital: rust_decimal::Decimal::ZERO,
    };
    let day = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
    let runs = [("ABC", run.clone()), ("XYZ", run.clone())];
    let err = report("x", (day, day), Decimal::ONE, "r", &runs).unwrap_err();
    assert!(
        matches!(
            err,
            BacktestCmdError::Run(AssembleError::Backtest(BacktestError::Overflow(
                "partial-run totals"
            )))
        ),
        "{err:?}"
    );
    // an approved entry that never filled (lot changed) is still an entry let through
    let mut unfilled = run;
    unfilled.skipped = 1;
    unfilled.lot_skips = vec![bazaar_backtest::engine::LotSkip {
        signal_date: day,
        fill_date: day,
    }];
    let err = report("x", (day, day), Decimal::ONE, "r", &[("ABC", unfilled)]).unwrap_err();
    assert!(
        matches!(&err, BacktestCmdError::Run(AssembleError::Backtest(BacktestError::Invalid(r)))
            if r == ENTRY_LET_THROUGH),
        "{err:?}"
    );
}

#[test]
fn a_symbol_with_no_snapshot_at_all_is_unknown_but_one_too_early_is_a_run_error() {
    let day = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
    let snap = |first| {
        AssembleError::Backtest(BacktestError::NoInstrumentSnapshot {
            symbol: "ABC".to_owned(),
            on: day,
            first,
        })
    };
    let none: BacktestCmdError = snap(None).into();
    assert!(matches!(none, BacktestCmdError::UnknownSymbol), "{none:?}");
    let later: BacktestCmdError = snap(Some(day.succ_opt().unwrap())).into();
    assert!(
        matches!(
            later,
            BacktestCmdError::Run(AssembleError::Backtest(
                BacktestError::NoInstrumentSnapshot { first: Some(_), .. }
            ))
        ),
        "{later:?}"
    );
}

#[test]
fn totals_that_would_overflow_are_none_never_wrapped() {
    let one = Totals {
        trades: 1,
        gross: Decimal::ONE,
        charges: Decimal::ONE,
        net: Decimal::ONE,
        skipped: 1,
    };
    let sum = one.add(one).unwrap();
    assert_eq!(
        (sum.trades, sum.gross, sum.charges, sum.net, sum.skipped),
        (2, Decimal::TWO, Decimal::TWO, Decimal::TWO, 2)
    );
    let max = |f: fn(&mut Totals)| {
        let mut t = one;
        f(&mut t);
        t
    };
    assert!(one.add(max(|t| t.trades = usize::MAX)).is_none());
    assert!(one.add(max(|t| t.gross = Decimal::MAX)).is_none());
    assert!(one.add(max(|t| t.charges = Decimal::MAX)).is_none());
    assert!(one.add(max(|t| t.net = Decimal::MAX)).is_none());
    assert!(one.add(max(|t| t.skipped = u32::MAX)).is_none());
    assert!(matches!(
        totals_overflow(),
        BacktestCmdError::Run(AssembleError::Backtest(BacktestError::Overflow(_)))
    ));
}

mod run;
