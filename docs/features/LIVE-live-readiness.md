# LIVE - Getting the app ready to run on real market data

Status: building
Summary: slices of the LIVE plan; each lands in the code of an existing feature.
Owner area: per slice (Kite data work is also recorded in `F3-kite-data.md`)

## What was built
- Slice 0c, shared text checks: `core::text_guard` (`is_hidden`, `name_ok`, `text_ok`, `MAX_NAME_LEN`) refuses blank,
  over-long, control and hidden characters, and non-ASCII names; `core::field` holds `Field<T>` and `UnknownReason`.
  Moved from PR 310 (95bbb66, with fixes SEC-310-1 and SEC-310-3). Nothing calls them yet (slice 0b).
- Slice 6, Kite login (BZ-406a2): `data::kite::KiteLogin` in `crates/data/src/kite/login.rs` builds the login link
  and exchanges the reply for the daily access token through the `TokenStore` port. No route calls it yet (slice 7).
  Config keys: `[kite] login_url`, `allowed_hosts`, `token_expiry_hour_ist`, `token_expiry_minute_ist`.
  Details and design: `F3-kite-data.md`.
- Slice 4b, token store (BZ-406a1 part two): `data::secrets::FileTokenStore` keeps the daily token in a protected file.
  Nothing calls it yet. Details and design: `F3-kite-data.md`.
- Slice 9a, instrument rows (BZ-408 part a, first half): a bad instrument file is refused as a whole, naming the row
  and rule (`INDICES` rows are only counted), and the constructor and the store refuse an unchecked row. Replacing the
  stored list with a newer file is the second half (not merged yet). Details: `F3-kite-data.md`.
- Slice 27b2, saved decision replies: the approval decision route (`server/src/routes/approvals.rs`) stores each
  finished reply in SQLite (per actor, order and `Idempotency-Key`) before sending it, so a retry after a restart
  gets the same answer. Kept for `[hard_limits] max_approval_ttl_secs`; purged at start (after reload, before the
  bind) and on each write. A failed lookup, or no store wired, is 503 `storage_unavailable` and nothing is decided.
  Details: `F10-execution-pipeline.md`.

## Decisions
- The login page must be under `zerodha.com`, pinned in code, so config cannot widen it (SEC-307-2).

## Deferred
- RISK-307-1: `complete` runs in a spawned task so a client disconnect cannot cancel it: defer: slice 7
  (callback_disconnect_mid_exchange_still_saves_and_logs_in). Accepted by the owner (Q237).
- SEC-307-3: never log the login link or callback query, keep the callback strict: defer: slice 7 (slice 7 review).
  Accepted by the owner (Q237).

## History
- 2026-12-11: slice 9a first half: checked instrument rows and whole-file refusal.
- 2026-12-10: PR 307: Kite login (slice 6) and its review fixes (QUAN-307-1, SEC-307-1, SEC-307-2).
- 2026-12-10: PR 302: file token store (slice 4b) and its review fixes (CR-302-1, CR-302-2, QUAN-302-1, SEC-302-1 to SEC-302-4).
