# LIVE - Getting the app ready to run on real market data

Status: building
Summary: slices of the LIVE plan; each lands in the code of an existing feature.
Owner area: per slice (Kite data work is also recorded in `F3-kite-data.md`)

## What was built
- Slice 0c, shared text checks: `core::text_guard` (`is_hidden`, `name_ok`, `text_ok`, `MAX_NAME_LEN`) refuses blank,
  over-long, control and hidden characters, and non-ASCII names; `core::field` holds `Field<T>` and `UnknownReason`.
  Moved from PR 310 (95bbb66, with fixes SEC-310-1 and SEC-310-3). They are used by `core::recommendation` (slice 0b).
- Slice 6, Kite login (BZ-406a2): `data::kite::KiteLogin` in `crates/data/src/kite/login.rs` builds the login link
  and exchanges the reply for the daily access token through the `TokenStore` port. No route calls it yet (slice 7).
  Config keys: `[kite] login_url`, `allowed_hosts`, `token_expiry_hour_ist`, `token_expiry_minute_ist`.
  Details and design: `F3-kite-data.md`.
- Slice 4b, token store (BZ-406a1 part two): `data::secrets::FileTokenStore` keeps the daily token in a protected file.
  Nothing calls it yet. Details and design: `F3-kite-data.md`.
- Slice 0b, stored trade idea: `core::recommendation::RecommendationSnapshot` holds one scan idea. A figure that
  cannot be known is `Field::Unknown` with a reason, never zero, and a known price, risk or qty at or below zero is
  refused. Its `IdeaId` is a SHA-256 of the figures (layout tag `bazaar-idea-v1`), so it changes when price, qty or
  stop change. It cannot be built from text yet (slice 0). `low_evidence` is set when the stock's own trades are below
  `min_trades_evidence` (a 0 threshold always counts as low). Nothing calls it yet.

## Decisions
- The login page must be under `zerodha.com`, pinned in code, so config cannot widen it (SEC-307-2).

## Deferred
- RISK-307-1: `complete` runs in a spawned task so a client disconnect cannot cancel it: defer: slice 7
  (callback_disconnect_mid_exchange_still_saves_and_logs_in). Accepted by the owner (Q237).
- SEC-307-3: never log the login link or callback query, keep the callback strict: defer: slice 7 (slice 7 review).
  Accepted by the owner (Q237).

## History
- 2026-12-10: slice 0b: stored trade idea and its fingerprint id (AC-03 to AC-05).
- 2026-12-10: PR 307: Kite login (slice 6) and its review fixes (QUAN-307-1, SEC-307-1, SEC-307-2).
- 2026-12-10: PR 302: file token store (slice 4b) and its review fixes (CR-302-1, CR-302-2, QUAN-302-1, SEC-302-1 to SEC-302-4).
