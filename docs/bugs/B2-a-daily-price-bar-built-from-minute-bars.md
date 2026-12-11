# B2 - A daily price bar built from minute bars closes before the closing auction ends

Status: fixed
Feature: LIVE
Severity: medium
Reported: 2026-12-11 by dev-data (PR 322 developer, outside its diff); triaged by tech lead: fix now, own fix PR before slice 10a
PR: #324
Regression test: bar_builder_refuses_daily_bar_on_a_closing_auction_day, bar_builder_daily_close_equals_calendar_close_time

## What happens
`BarBuilder` in `crates/data/src/bars.rs` (and `aggregate`) closes a daily bar at the end of the normal session (`normal_window(..).end`). For an F&O stock with a closing auction, the daily bar says it closed before the auction ended, and it is keyed differently from the daily bar downloaded from Kite (same look-ahead as QUAN-322-1). No production code calls it yet; only `crates/data/tests/bars.rs`.

## Expected
Tech lead decision (do exactly this): (1) a daily bar built from minutes closes at `calendar.close_time(date, segment, kind)` with the Tz conversion, the same key as the Kite daily bar (AC-121); intraday bars keep stopping at the normal session. (2) On a day whose kind has a closing auction, building `Interval::Day` from minutes is refused with a named `BarError` variant, because minute bars give a last-trade close and the official close is the auction price; never a daily bar with a made-up close. Tests: `bar_builder_daily_close_equals_calendar_close_time` (no-auction day and kind) and `bar_builder_refuses_daily_bar_on_a_closing_auction_day` (asserts the exact variant), for `BarBuilder` and `aggregate`.

## How to reproduce
1. Fixture calendar (`fixtures/config/calendar.toml`) with a closing auction for `CashFno` (2026-08-03, auction 14:00-14:30).
2. `BarBuilder::new(&cal, SEG, CashFno, Interval::Day)`, feed that day's minute bars.
3. The daily bar's close time is 14:00; `calendar.close_time` says 14:30.

## Root cause
`BarBuilder::push` in `crates/data/src/bars.rs` used the end of the normal-session window both to decide that the day's minutes were complete and as the daily bar's close time. It never looked for a closing auction.

## Fix
A daily bar is stamped with `calendar.close_time`; on a closing-auction day `push` (now returning `Result`) and `aggregate` return `BarError::ClosingAuctionDay(date)`. Files: `crates/data/src/bars.rs`, `crates/data/tests/bars.rs`.
