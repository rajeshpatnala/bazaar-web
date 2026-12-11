# F3 - Real market data (Kite read-only, NSE archives)

Status: building
Summary: owner-run Kite login, instruments, candles, bhavcopy and F&O ban list, REST quotes and margins on real data; no orders.
Owner area: `crates/data`, `config/data.toml`, `core/src/{config/data,secret,ports}.rs`, `server/routes/kite.rs`, store ban-list table.

<!-- Plan: .agents/plans/F3-kite-data.md (tickets BZ-404..413; each ticket appends its section). -->

## Acceptance criteria
1. Fake Kite server: every call has a timeout, respects the rate limit, retries only idempotent GETs with backoff; no token in logs, errors, Debug or DTOs.
2. Callback with a wrong, missing or reused `state` stores nothing; a valid one stores the token (0600); the UI shows "connected until ~06:00 IST".
3. Expired or absent token: every adapter returns `Unavailable`; `/status` says "login required".
4. Resumed fetch: no candle duplicated or skipped, gaps reported, bars stored through `CandleSink`.
5. Missing, undated or stale NSE ban list is reported unchanged (scanner fails closed).
6. Hosts, URLs, rate limits, timeouts, staleness and chunk sizes come from `data.toml`; unlisted hosts are refused, cross-host redirects not followed.
7. `data` depends only on `core`; `cargo test` needs no network.

## What was built
- BZ-404 (contracts): `core::config::DataConfig` (typed `[kite]`, `[nse]`, `[staleness]`, `[history]`; loader rejects missing `verified_on`, non-https URLs, hosts off the allowlist, userinfo/port in a host, zero timeouts/limits/spans, oversize caps). `core::secret::{Secret, AccessToken}` (redacting Debug, no Display/Serialize/Clone). `core::ports::{TokenStore, TokenError}`.
- Config keys: `data.toml` `kite.*`, `kite.span_days.*`, `nse.*`, `staleness.*`, `history.*`, `unverified`. `config/data.toml` is no longer a placeholder.
- BZ-405a (client base): `data::kite::{KiteClient, KiteCredentials, KiteError, ApiErrorType}`. GET only (no order surface), HTTPS and allowlisted host only (which must also be under `.kite.trade`, a code constant), no redirects, no proxy, no automatic retry, timeouts and body cap from `[kite]`. 403 `TokenException` = `LoginRequired`; errors carry no URL, header, body or upstream text. Token expiry is the caller's check.
- BZ-406a1 part a (credential read): `data::secrets::read_credentials(dir)` reads `kite_api_key` and `kite_api_secret` from the secrets directory passed by the caller and returns `Secret`s, one trailing newline trimmed. Refused with a typed `CredentialError` (category and file name, never contents): missing, blank, over 4096 bytes, symlink (file or directory), not a regular file, other owner, any file bit beyond 0600, directory open to group or others, not UTF-8, unreadable. Unix only; other targets refuse every call. Known limits: a CRLF file keeps the `\r`; the directory is checked and then the file opened (swapping it needs write access on the parent); parent directories are not checked; macOS extended ACLs are not checked (a 0600 file can still be ACL-readable by another account); memory is not zeroized.
- BZ-406a1 part two (token store): `data::secrets::FileTokenStore::new(dir, clock)` is the `TokenStore` port over `<dir>/kite_token`, JSON `{version: 1, access_token, expires_at}` (IST). `save` creates a missing directory 0700 (its parent must exist; a wider or linked one is refused, never changed), writes `kite_token.tmp` born 0600, fsyncs, renames and fsyncs the directory and its parent; a failure before the rename keeps the old token and removes the temp file, and a failed directory fsync is an error although the new token is in place. `save` and `clear` share one process-wide lock held by the blocking work. `load` returns `None` for no file or an expired token (by the injected `Clock`), `Corrupt` for wrong content (including over 4 KiB), `Unavailable` for a file that cannot be trusted or read; it never changes anything. `clear` checks no modes (it is the way out of a wide file) but refuses a linked directory, and also removes a `kite_token.tmp` left by a crash. `save` refuses a blank token, or one that would make a file `load` calls too large, and keeps the old one. Each refusal logs `file=kite_token rule=<rule>` only, even when the caller stopped waiting. A failed directory sync after the rename is an error although the new token may be in place. Known limits: the lock does not cover a second process; a save whose caller gave up still completes. Nothing calls the store yet.
- BZ-406a2 (login, LIVE slice 6): `data::kite::{KiteLogin, LoginError, LoginStatus, MAX_REQUEST_TOKEN_LEN}`. `start` builds the link with a one-use `state` nonce from the system random source (no fallback: `LoginError::Random`); `complete` sends the one `POST /session/token` (fixed path, never retried, no `Authorization` header); the token expires at the next `[kite] token_expiry_*` IST time, read before sending. A failed exchange keeps a held token; a failed save drops it and clears the store; `restore` refuses a token that outlives the next cutoff; exchange, restore and logout never overlap (`Busy`). Uses the core `TokenStore` port; the callback route is LIVE slice 7 and imports the token length bound.
- BZ-406b (login routes, LIVE slice 7): `server::kite::KiteAuth` is the port over `KiteLogin` (`AppState::with_kite`). `GET /api/v1/kite/callback` is the only exempt Kite path (HEAD is 405): it runs the exchange in a spawned task and answers from `status()` ("login required" past the cutoff); every refused reply is 400 `kite_callback_rejected`, every exchange or save failure the same 502 `kite_login_failed`. With a session, `GET /kite/login-url` (409 `kite_login_busy`) and `GET /kite/status` (`logged_in`, `expires_at`, `reason`; never a token). Unwired: 503 `kite_not_configured`, status reason `not_configured`. Nothing in the running server calls `with_kite` or `restore` yet.
- BZ-407 part one, step 1 of 3 (LIVE slice 10a): groundwork for the historical candle fetch. New key `kite.historical_adjusted` (the `adjusted` flag every downloaded bar will carry), in `unverified` until the owner check (O13); nothing reads it yet. The normal-session window lookup is now `bars::normal_window` (crate-private, same behaviour) so the fetch can use it. Slice 10a ships as three stacked PRs (tech lead split, 2026-12-11) and stays open until the third merges. Step 1 (this one) meets only the config part of AC-101 (`kite.historical_adjusted`, no default in code: `candle_adjusted_key_is_unverified_and_has_no_default`). Step 2: expected-bar list and reply parsing, with their unit tests. Step 3: the fetch loop, which owns the rest of AC-101 and all of AC-102, AC-103 and AC-104, with the agreed tests (`candle_fetch_limits_from_config`, `candle_adjusted_flag_from_config`, `candle_resume_no_duplicates_drops_unclosed`, `candle_gap_reported_never_filled`, `candle_partial_chunk_not_committed`).

## Decisions
- `data.toml` `verified_on` means "checked against the provider docs": while `unverified` is non-empty it is only the authoring date, the file is reported UNVERIFIED (never fresh) by `stale_warnings` and `check-connections` until the owner check (BZ-490/BZ-491) clears the list.
- Token storage: file under `secrets/`, 0600, atomic write, never read by agents: `docs/adr/0002-kite-token-storage.md`.
- Read-only client, REST polling for M1, host allowlist from config.

## Known limits
- `config/data.toml` `kite.*` is owner confirmed (2026-11-22). The other values were written from memory without network access; only the keys still in `unverified` (`nse.*` keys, `staleness`, `history`) need the owner's check against the NSE docs before the first real fetch. `kite.historical_adjusted` (added 2026-12-11) is also unverified until the owner check against the Kite docs (O13). The ban list URL is the least certain.
- The staleness `ban_list_max_age_hours` is not yet cross-checked against `risk.toml` `hard_limits.max_ban_list_age_hours` (add where the scanner consumes it, BZ-409/519).
- `KiteClient` paces every call (shared limiter, historical and default buckets, bounded wait queue per bucket; a full queue is refused with `KiteError::Busy` and nothing is sent) (BZ-405b part a). A failed `GET` is retried only when `kite::retry::retry_decision` says so (429, 500, 502-504, timeout, failed connection; never another 4xx, bad or oversize body, a non-GET, or a refusal by the client), at most `max_retries` times, waiting `retry_base_ms` doubling up to `retry_max_ms` with no jitter; a `Retry-After` in whole seconds replaces the wait when within `retry_max_ms` (never less than `retry_base_ms`, so 0 is not an instant retry), else (including a number too large to hold) the call gives up; a date or other text is ignored; every attempt takes a limiter slot, and a retry refused by a full queue returns the previous attempt's error, logged at warn (`Busy` only when nothing was sent); one call can take about 130 s (190 s historical) with the shipped values (`config/data.toml`); logs carry endpoint label, attempt number and category only (BZ-405b part b). Test caveat: retry tests over a real socket use the real clock with 50 ms waits, because paused tokio time jumps to the request timeout while socket I/O is pending. The new `[kite]` keys are engineering defaults, not Kite facts. Its mock-server constructor exists only in `data`'s own tests. `POST` is added by the slice that needs it, as a fixed endpoint list, never a free path: today only the login's `/session/token`.

## Deferred
- BZ-411 (WebSocket ticks, optional).
- `config/calendar.toml` covers only 2026 while the history fetch asks for 3 or more years: `defer: slice 10b (history_range_inside_calendar_years)`.
- Muhurat stays fail-closed in 10a (error names the date and the calendar; never skip and report). `defer: slice 10b (special_session_bar_accepted_when_in_calendar)`: 10b adds special sessions with hours to calendar.toml, each with `source` and `verified_on`, before the first real run.
- Adjusted bases: no change in 10a. `defer: slice 10b (resume_after_corporate_action_never_mixes_bases)`.
- Credential read review (PR 289) minors:
  - CR-289-1: no test covers the setuid, setgid or sticky bits of the file mask `0o7177`: defer: backlog (minor, 2026-12-10; team.md minor_policy = backlog).
  - CR-289-2: `Rule` and `CredentialErrorKind` are the same ten variants: defer: backlog (minor, 2026-12-10; team.md minor_policy = backlog).
  - CR-289-3: most helpers in `data/tests/common/mod.rs` have no user until the token store: defer: backlog (nit, 2026-12-10; team.md minor_policy = backlog).
  - CR-289-4: on non-Unix targets `MAX_BYTES` and most `Rule` variants are unused: defer: backlog (nit, 2026-12-10; team.md minor_policy = backlog).
  - CR-289-5: the PR 289 guard-proof table has no row for the owner, not-regular (fifo) or UTF-8 guards: defer: backlog (nit, 2026-12-10; team.md minor_policy = backlog).
- QUAN-254-2: quote endpoints paced in their own bucket at a sourced `quote_per_sec`: defer: slice 8 (quote_paths_use_their_own_bucket, quote_bucket_paced_at_configured_rate).
- RISK-254-1: gate and exit quote reads in their own lane, never queued behind bulk calls: defer: slice 8 (quote_read_not_queued_behind_bulk_calls).
- RISK-254-2: a Busy, rate-limited or over-timeout quote read maps to Unknown and blocks the gate naming the rule: defer: slice 8 (kite_busy_or_rate_limited_quote_blocks_gate_g15).
- Login review (PR 307), accepted by the owner (Q237):
  - RISK-307-1: the callback route runs `complete` in a spawned task, so a client disconnect cannot cancel the exchange, save or clear: defer: slice 7 (callback_disconnect_mid_exchange_still_saves_and_logs_in).
  - SEC-307-3: the route never logs the login link or callback query, keeps the callback strict and spawns `complete`: defer: slice 7 (slice 7 review).
  - RISK-307-2 (slice 7 part): the callback answer and the UI read `status()` after `complete`, never `Ok` alone: defer: slice 7 (callback_reply_after_cutoff_says_login_required). Accepted by the owner (Q237).
- AC-31 client-level proof under the AC names: defer: slice 3c (ac31_paces_calls_to_config_rate, ac31_clones_share_one_budget).
- QUAN-254-7: the client test proves the held historical call is sent once the slot frees: defer: slice 3c (ac31_paces_calls_to_config_rate).

## History
- 2026-11-21: BZ-404 contracts.
- 2026-11-25: BZ-405a Kite HTTP client base.
- 2026-12-06: BZ-405b part a: rate limiter and bounded queue (`KiteError::Busy`), four new `[kite]` keys; retry follows in 3b.
- 2026-12-06: BZ-405b part b: bounded retry of `GET` (`kite/retry.rs`), CR-186-2 closed (old `a_failed_call_is_not_repeated` replaced by the retry tests and `retry_decision` unit tests).
- 2026-12-07: BZ-406a1 part a: credential files read with owner, mode, link and size checks (`data/src/secrets.rs`, ADR 0002); new direct dependency `rustix`.
- 2026-12-10: Kite client backlog batch (LIVE slice 48): a refused retry returns the upstream error, `Retry-After` floor and overflow, worst-case wait documented, test tidy-ups (CR-254-1/2/3, QUAN-254-3/5, CR-256-1/2/3/4, QUAN-256-2/3, CR-258-1/2, QUAN-258-1/2/3/4).
- 2026-12-10: BZ-406a2 client part (LIVE slice 6a): `GET` and the new fixed `POST /session/token` helper share one send loop; the `POST` is never retried, sends no `Authorization` header and has no caller until the login (LIVE slice 6).
- 2026-12-10: BZ-406a1 disk steps (LIVE slice 4c): atomic save (temp born 0600, fsync, rename, directory fsync) and clear for the daily token file (`data/src/token_store.rs`); private, no caller until the token store (slice 4b).
- 2026-12-10: BZ-406a1 part two (LIVE slice 4b): file token store with atomic save, fail-closed load, expiry by `Clock` and clear (`data/src/token_store.rs`).
- 2026-12-11: BZ-407 part one, step 1 of 3 (LIVE slice 10a): `kite.historical_adjusted` and `bars::normal_window`.
- 2026-12-10: BZ-406a2 login (LIVE slice 6): Kite login link and token exchange (`kite/login.rs`); `data` now uses the workspace crates `sha2`, `subtle`, `getrandom`.
- 2026-12-10: Login review fixes (PR 307): the login page must be under `zerodha.com` (pinned in code, on top of `allowed_hosts`); `complete` takes the step lock before the waiting nonce; the cutoff test also checks `LoggedOut` (QUAN-307-1, SEC-307-1, SEC-307-2).
- 2026-12-11: BZ-406b Kite login routes (LIVE slice 7); `KiteLogin` gained a read-only `expires_at`.
