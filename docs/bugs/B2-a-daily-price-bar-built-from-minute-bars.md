# B2 - A daily price bar built from minute bars closes before the closing auction ends

Status: fixed
Feature: LIVE
Severity: medium
Reported: 2026-12-11 by dev-data (PR 322 developer, outside its diff); triaged by tech lead: fix now, own fix PR before slice 10a
PR: #324
Regression test: bar_builder_daily_bar_never_carries_official_close_key_on_a_non_last_trade_close_day, bar_builder_refuses_daily_bar_on_a_closing_auction_day, bar_builder_refuses_daily_bar_on_a_special_session_day

## What happens
`BarBuilder` in `crates/data/src/bars.rs` (and `aggregate`) closes a daily bar at the end of the normal session (`normal_window(..).end`). For an F&O stock with a closing auction, the daily bar says it closed before the auction ended, and it is keyed differently from the daily bar downloaded from Kite (same look-ahead as QUAN-322-1). No production code calls it yet; only `crates/data/tests/bars.rs`.

## Expected
Tech lead decision after quant review of PR 324 (QUAN-324-2, replaces the first decision): the bar builder never builds a daily bar from minute bars, and refuses with a typed error naming the rule: the official close is the exchange's closing price, not the last trade. That also covers closing-auction days and days with a special session (QUAN-324-1). Intraday bars are unchanged.

## How to reproduce
1. Fixture calendar (`fixtures/config/calendar.toml`) with a closing auction for `CashFno` (2026-08-03, auction 14:00-14:30).
2. `BarBuilder::new(&cal, SEG, CashFno, Interval::Day)`, feed that day's minute bars.
3. The daily bar's close time is 14:00; `calendar.close_time` says 14:30.

## Root cause
`BarBuilder` in `crates/data/src/bars.rs` treated a daily bar as one long intraday bucket: last-trade close, normal session only, stamped with the end of that session. None of those is how the official daily bar is made.

## Fix
`BarBuilder::new` (and so `aggregate`) returns `BarError::DailyFromMinutes` for `Interval::Day`. Files: `crates/data/src/bars.rs`, `crates/data/tests/bars.rs`.
