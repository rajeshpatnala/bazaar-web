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
    let e = config_error("strategies.toml: bad key");
    assert!(
        matches!(&e, BacktestCmdError::Run(AssembleError::Config(t)) if t == "strategies.toml: bad key"),
        "{e:?}"
    );
    assert!(!e.to_string().contains("price fetch"), "{e}");
}

mod run;
