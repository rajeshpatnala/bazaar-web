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
- BZ-410 part a (quotes, LIVE slice 8a): `data::kite::KiteQuotes` reads `GET /quote` (NSE). It keeps no access token: the caller passes the current one on every read, either `quotes(&token, &[symbol])` or `with_token(&token)`, a core `QuoteSource` built for one read, with `quotes` returning one result per symbol, split at `[kite] max_quote_batch`. Quote paths have their own rate lane and queue (`Bucket::Quote`, new key `kite.quote_per_sec`, at most `default_per_sec`). Each batch has one `request_timeout_secs` deadline over queue wait, retries and backoff. Unknown is `Unavailable`: no login or an expired one (nothing sent), a failed batch, a symbol Kite left out, no price above zero, no exchange time or one after the clock, or a `last_trade_time` that is missing, unreadable, after `timestamp` or more than `data.max_quote_age_secs` (G15, passed to `new`) before it (RISK-319-1). A circuit limit not above zero is `None`; `bar_volume` is always `None` (Kite sends the day's volume); the quote time is the exchange `timestamp`. Nothing calls it yet.

## Decisions
- `data.toml` `verified_on` means "checked against the provider docs": while `unverified` is non-empty it is only the authoring date, the file is reported UNVERIFIED (never fresh) by `stale_warnings` and `check-connections` until the owner check (BZ-490/BZ-491) clears the list.
- Token storage: file under `secrets/`, 0600, atomic write, never read by agents: `docs/adr/0002-kite-token-storage.md`.
- Read-only client, REST polling for M1, host allowlist from config.

## Known limits
- `kite.quote_per_sec` is from memory and listed in `unverified` until the owner confirms Kite's quote limit (O13), before first real use.
- A quote stamped even one second ahead of this machine's clock is unknown, so a slow local clock blocks entries until it is corrected.
- A quiet stock with no trade within `data.max_quote_age_secs` of the quote is unknown, so G15 refuses it. How an exit of a quiet held stock is treated is decided when slice 18 wires quotes in.
- Batches run one after another, so a read of n batches can take up to n times `request_timeout_secs`.
- `config/data.toml` `kite.*` is owner confirmed (2026-11-22). The other values were written from memory without network access; only the keys still in `unverified` (`nse.*` keys, `staleness`, `history`) need the owner's check against the NSE docs before the first real fetch. The ban list URL is the least certain.
- The staleness `ban_list_max_age_hours` is not yet cross-checked against `risk.toml` `hard_limits.max_ban_list_age_hours` (add where the scanner consumes it, BZ-409/519).
- `KiteClient` paces every call (shared limiter, historical, quote and default buckets, bounded wait queue per bucket; a full queue is refused with `KiteError::Busy` and nothing is sent) (BZ-405b part a). A failed `GET` is retried only when `kite::retry::retry_decision` says so (429, 500, 502-504, timeout, failed connection; never another 4xx, bad or oversize body, a non-GET, or a refusal by the client), at most `max_retries` times, waiting `retry_base_ms` doubling up to `retry_max_ms` with no jitter; a `Retry-After` in whole seconds replaces the wait when within `retry_max_ms` (never less than `retry_base_ms`, so 0 is not an instant retry), else (including a number too large to hold) the call gives up; a date or other text is ignored; every attempt takes a limiter slot, and a retry refused by a full queue returns the previous attempt's error, logged at warn (`Busy` only when nothing was sent); one call can take about 130 s (190 s historical) with the shipped values (`config/data.toml`); logs carry endpoint label, attempt number and category only (BZ-405b part b). Test caveat: retry tests over a real socket use the real clock with 50 ms waits, because paused tokio time jumps to the request timeout while socket I/O is pending. The new `[kite]` keys are engineering defaults, not Kite facts. Its mock-server constructor exists only in `data`'s own tests. `POST` is added by the slice that needs it, as a fixed endpoint list, never a free path: today only the login's `/session/token`.

## Deferred
- BZ-411 (WebSocket ticks, optional).
- Credential read review (PR 289) minors:
  - CR-289-1: no test covers the setuid, setgid or sticky bits of the file mask `0o7177`: defer: backlog (minor, 2026-12-10; team.md minor_policy = backlog).
  - CR-289-2: `Rule` and `CredentialErrorKind` are the same ten variants: defer: backlog (minor, 2026-12-10; team.md minor_policy = backlog).
  - CR-289-3: most helpers in `data/tests/common/mod.rs` have no user until the token store: defer: backlog (nit, 2026-12-10; team.md minor_policy = backlog).
  - CR-289-4: on non-Unix targets `MAX_BYTES` and most `Rule` variants are unused: defer: backlog (nit, 2026-12-10; team.md minor_policy = backlog).
  - CR-289-5: the PR 289 guard-proof table has no row for the owner, not-regular (fifo) or UTF-8 guards: defer: backlog (nit, 2026-12-10; team.md minor_policy = backlog).
- QUAN-254-2: quote endpoints paced in their own bucket at a sourced `quote_per_sec`: closed in slice 8a (quote_paths_use_their_own_bucket_ac81, quote_bucket_paced_at_configured_rate_ac81).
- RISK-254-1: gate and exit quote reads in their own lane, never queued behind bulk calls: closed in slice 8a (quote_read_not_queued_behind_bulk_calls_ac82).
- RISK-254-2: a Busy, rate-limited or over-timeout quote read maps to Unknown and blocks the gate naming the rule: source and gate halves closed in slice 8a (kite_busy_or_rate_limited_quote_blocks_gate_g15_ac83, unknown_kite_quote_blocks_gate_g15_ac83); the wiring that names G15 for a failed read: defer: slice 18 (err_quote_reaches_gate_as_unknown_and_names_g15).
- Login review (PR 307), accepted by the owner (Q237):
  - RISK-307-1: the callback route runs `complete` in a spawned task, so a client disconnect cannot cancel the exchange, save or clear: defer: slice 7 (callback_disconnect_mid_exchange_still_saves_and_logs_in).
  - SEC-307-3: the route never logs the login link or callback query, keeps the callback strict and spawns `complete`: defer: slice 7 (slice 7 review).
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
- 2026-12-10: BZ-406a2 login (LIVE slice 6): Kite login link and token exchange (`kite/login.rs`); `data` now uses the workspace crates `sha2`, `subtle`, `getrandom`.
- 2026-12-10: Login review fixes (PR 307): the login page must be under `zerodha.com` (pinned in code, on top of `allowed_hosts`); `complete` takes the step lock before the waiting nonce; the cutoff test also checks `LoggedOut` (QUAN-307-1, SEC-307-1, SEC-307-2).
- 2026-12-11: BZ-410 part a (LIVE slice 8a): Kite REST quotes with their own rate lane (`kite/quote.rs`); `data` enables the `serde_json` `raw_value` feature so prices are read as sent, never through `f64`.
