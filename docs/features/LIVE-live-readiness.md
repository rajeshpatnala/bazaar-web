# LIVE - Getting the app ready to run on real market data

Status: building
Summary: slices of the LIVE plan; each lands in the code of an existing feature.
Owner area: per slice (Kite data work is also recorded in `F3-kite-data.md`)

## What was built
- Slice 0c, shared text checks: `core::text_guard` (`is_hidden`, `name_ok`, `text_ok`, `MAX_NAME_LEN`) refuses blank,
  over-long, control and hidden characters, and non-ASCII names; `core::field` holds `Field<T>` and `UnknownReason`.
  Moved from PR 310 (95bbb66, with fixes SEC-310-1 and SEC-310-3). They are used by `core::recommendation` (slice 0b).
- Slice 6, Kite login (BZ-406a2): `data::kite::KiteLogin` in `crates/data/src/kite/login.rs` builds the login link
  and exchanges the reply for the daily access token through the `TokenStore` port.
- Slice 7b, Kite login at server start (BZ-406c, AC-76, AC-77): with both key files readable in `secrets/` the
  server sets up the login and restores a still-valid token before it listens; otherwise it starts anyway, the
  Kite routes answer "not configured" and the log names the file and rule only. Restart after saving keys.
  Details: `F3-kite-data.md`.
- Slice 7, Kite login routes (BZ-406b): `GET /api/v1/kite/login-url` and `/status` (session) and the exempt
  `/api/v1/kite/callback`. Wired at startup by slice 7b. Details: `F3-kite-data.md`.
  Config keys: `[kite] login_url`, `allowed_hosts`, `token_expiry_hour_ist`, `token_expiry_minute_ist`.
  Details and design: `F3-kite-data.md`.
- Slice 4b, token store (BZ-406a1 part two): `data::secrets::FileTokenStore` keeps the daily token in a protected file.
  Nothing calls it yet. Details and design: `F3-kite-data.md`.
- Slice 0b, stored trade idea: `core::recommendation::RecommendationSnapshot` holds one scan idea. A figure that
  cannot be known is `Field::Unknown` with a reason, never zero, and a known price, risk or qty at or below zero is
  refused. Its `IdeaId` is a SHA-256 of the figures (layout tag `bazaar-idea-v1`), so it changes when price, qty or
  stop change. `low_evidence` is set when the stock's own trades are below
  `min_trades_evidence` (a 0 threshold always counts as low). Nothing calls it yet.
- Slice 0, proposal contract: an idea id is read from text only by `IdeaId::parse` (64 lowercase hex; decoding and
  `TryFrom` go through it; errors never repeat the text). `ProposalRequest` is an idea id plus an `IdempotencyKey`
  and refuses any other field, so a client cannot send a price, qty or stop. One key rule,
  `decision_replay::check_key` (8 to 64 printable ASCII), serves the approvals route and proposals.
  `RecommendationSnapshotRepo` is the storage port (first write wins, same id with other content is `Conflict`,
  unknown id is `None`), with an in-memory fake; the real store is slice 1. Nothing calls them yet.
  AC-05 still holds: `Deserialize` is on `IdeaId`, `IdempotencyKey` and `ProposalRequest` only (client input,
  each checked on decode). `snapshot_has_no_default_and_no_decoding_ac5` checks, at compile time, that
  `RecommendationSnapshot` is not `DeserializeOwned` and that neither the snapshot nor `IdeaId` is `Default`.
  `snapshot_and_proposal_cannot_be_built_around_their_checks_ac5` scans for no pub field on the snapshot or `IdeaId`.
  Both pass unchanged from develop.
  Signed tests changed after the tester's tip 56bd4a2e8, test by test, for the tester's re-sign:
  `run_evidence.rs` and the scanner's `run_evidence_source.rs` are byte-identical to develop (the tip predated
  0a/0b). In `recommendation_snapshot.rs`, the 0b tests and helpers (`evidence`, `base`, `with`, `snap`,
  `idea_id_changes_with_price_qty_stop_ac5`, `snapshot_and_proposal_cannot_be_built_around_their_checks_ac5`
  and the rest) are develop's versions, not the tip's older copies. The slice 0 tests are the tip's, unchanged except:
  `approvals_route_uses_the_shared_check_key_ac7` and `proposal_refusals_name_the_field_and_never_echo_input_ac7`
  were rustfmt-wrapped; `snapshot_repo_conflict_on_every_non_id_field_keeps_first_row_ac6` had 3 closures
  wrapped in braces with a `;` (clippy). No assertion was removed or loosened. Only the header and imports
  were merged.
- Slice 9a, instrument rows (BZ-408 part a, first half): a bad instrument file is refused as a whole, naming the row
  and rule (`INDICES` rows are only counted), and the constructor and the store refuse an unchecked row. Details: `F3-kite-data.md`.
- Slice 9a2, newer stock list (BZ-408 part a2): an import now replaces the stored list in one step; a symbol the
  new file lacks leaves it and stays in earlier dated copies. An empty file or an older date changes nothing, and
  `import-instruments` prints how many index rows it skipped. Details: `F3-kite-data.md`.
- Slice 5, `set-secret`: the owner types the Kite API key or secret at a hidden prompt and it is saved to a private
  file under `secrets/`. `.env.example` and the justfile comments no longer mention the Keychain (CR-290-1).
  New dependency `rpassword` (`cli` only, Q241). Details and design: `F3-kite-data.md`.
- Slice 27b2, saved decision replies: the approval decision route (`server/src/routes/approvals.rs`) stores each
  finished reply in SQLite (per actor, order and `Idempotency-Key`) before sending it, so a retry after a restart
  gets the same answer. Kept for `[hard_limits] max_approval_ttl_secs`; purged at start (after reload, before the
  bind) and on each write. A failed lookup, or no store wired, is 503 `storage_unavailable` and nothing is decided.
  Details: `F10-execution-pipeline.md`.
- Slice 9a1, exits on a stale master (AC-97): a stale stock list still loads the stored specs marked stale; paper
  then accepts only a `reduce_only` sell of what is held and refuses entries naming the stale master.
  Details: `F10-execution-pipeline.md`.
- Slice 9a1h, held stocks after a restart (AC-119, RISK-320-1): every stock held in paper gets a spec at start,
  even off every watchlist or dropped from the stock list, taken from its latest stored row and marked exit-only;
  paper then accepts only a `reduce_only` sell of it. Open positions that cannot be read leave every watchlist spec exit-only, with a start-up warning.
  Details: `F10-execution-pipeline.md`.
- Slice 9a3, stock dropped from the list (AC-505): a watched stock counts as in the stock list only when its row is
  dated the latest import day; one missing, older or newer gets no spec at start and is named in a warning, so a buy
  of it is refused ("unknown instrument"). A held dropped stock stays exit-only; an unreadable imports log or row date
  gives no spec, never a normal one. Details: `F10-execution-pipeline.md`.
- Slice 10a, step 1 of 3 (past price download, groundwork): new key `kite.historical_adjusted` in `data.toml`
  (unverified until O13; nothing reads it yet) and the crate-private `bars::normal_window`. Details: `F3-kite-data.md`.
- Slice 10a2, step 2 of 3: the list of price bars the calendar expects and the checks on Kite's reply
  (`crates/data/src/kite/historical.rs`). Special-session days are refused until slice 10b. Nothing calls it yet.
  Details: `F3-kite-data.md`.
- Slice 10a, step 3 of 3: `data::kite::fetch_candles` downloads past bars into the candle store, stores only closed
  ones and reports every missing range. Nothing calls it until slice 10b. Details: `F3-kite-data.md`.
- Slice 8a, broker quotes (BZ-410 part a): `data::kite::KiteQuotes` in `crates/data/src/kite/quote.rs` reads quotes
  through its own rate-limited queue; the caller passes the access token on each read, so none is kept. A missing
  price or exchange time, an old or missing last trade, or a failed read, is unknown;
  a missing or non-positive circuit limit is `None`. Nothing calls it yet (the gate wiring is slice 18:
  `err_quote_reaches_gate_as_unknown_and_names_g15`). Config key: `[kite] quote_per_sec` (unverified until O13).
  Details and design: `F3-kite-data.md`.
- Slice 8b, broker margins (BZ-410 part b): `data::kite::KiteMargins` in `crates/data/src/kite/margins.rs` asks
  Kite what margin one order needs (`POST /margins/orders`, a calculation; no order is placed). A failed, late or
  incomplete answer, or a total of 0 or below, is unknown with a typed reason, never 0 or an earlier figure.
  Nothing calls it yet; carrying the reason to the gate is slice 21 (`margin_unknown_reason_reaches_the_gate`).
  Details: `F3-kite-data.md`.
- Slice 10b1, special trading sessions (AC-506): a special session on a weekend or holiday gives price bars from
  its `start` and `end` in `config/calendar.toml`; a missing bar is a gap. Without hours, or beside regular
  trading, the history fetch refuses naming the date. No real session is listed yet: the owner supplies the
  announced hours. Details: `F3-kite-data.md`.
- Slice 10b4, a day with only a special session (AC-510, AC-512): on a weekend or holiday that opens only for a
  special session, the market now shows closed in regular hours and the day ends when that session ends. The server
  still starts on and after such a day (the paper square-off time is checked on the latest regular day), so the kill
  switch stays reachable. There are no paper fills on such a day.
  An entry waits; an exit approved on a special-only day does not fill that day. Like every paper order it has DAY validity, so it expires at the first clock pass on the next date and must be approved again in the next regular session (keeping exits alive across days is an owner decision, not made here).
  A calendar that lists a special session overlapping that day's regular hours is refused at load, naming the date.
- Slice 11a1, bhavcopy parse (BZ-409a part one-a; AC-113, AC-513, AC-514): `data::bhavcopy::parse_bhavcopy`
  reads one day's NSE price file (CSV) strictly: exactly the 34 known columns, bounded rows and fields, no
  control characters, symbol and series in printable ASCII, every row dated the asked day. One bad row refuses
  the whole file; no error repeats a cell value. The parse part is in; the download and unzip are not yet
  (slice 11a2). Nothing calls it yet. Tests use the synthetic `fixtures/bhavcopy/` only. Details: `F3-kite-data.md`.
- Slice 11a2, price-file download and unzip (BZ-409a part one-b; AC-111, AC-112, AC-114, AC-115):
  `BhavcopyClient::download` fetches one day's official zip from the configured NSE address only (https, allowed
  host, no redirect, no retry, timeout, size caps while streaming and after unzipping), reads the single entry
  in memory and parses it; any failure returns no rows and nothing is written to disk. New dependency `zip`
  (deflate only, pinned). Nothing calls it yet. Details: `F3-kite-data.md`.
- Slice 10b3, human-run candle command (AC-105, AC-509): `cli::commands::candle_fetch` checks keys, login and the
  symbol before any request, then calls only `fetch_candles` or (with the replace flag) `replace_series`; exit 0 only
  for a clean run, one code per step, 7 for a gap, 8 for nothing new stored. Not yet wired to a subcommand or a justfile line
  (waits for the owner's OK); the end-to-end run is the owner's first real run after O13 and O16 (F3 Known limits).
- Slice 10b5, `fetch-candles` subcommand (AC-527, AC-509, AC-105): `bazaar-cli fetch-candles --symbol --interval
  --from --to [--secrets-dir] [--replace-series]` (interval checked by clap) loads the master row and the SQLite store,
  runs `candle_fetch` and prints the report (to stderr when not clean). Exit 0 only for a clean run; 2 to 6 the failed
  step, 7 gap, 8 nothing new, 9 calendar, 1 for a setup failure (store, config, master) before any request. Replace runs
  only with the flag (`run_candle_plan` + `CandleRunner`, faked in tests). No justfile line yet (owner's OK).
- Slice 10b2b, whole-series replace and closing-price method (AC-123, AC-516, AC-517): `CandleSink::replace_candles`
  swaps one series in one transaction (refuses by default); `data::kite::replace_series` fetches first, then swaps once.
  `core::calendar::closing_method` reads Auction vs PreAuction from a `closing_auction` row (never stored; it never
  moves `close_time`, AC-121); the row in `config/calendar.toml` is an UNVERIFIED placeholder (O16, F3 Known limits).
  The backtest shows a series that spans the switch (`close_method_changes`, one CLI warning). QUAN-322-3 and the
  resume test are closed in F3 in a later docs PR.
- Slice 1, recommendation snapshot store (AC-11..AC-15): migration 0015 `recommendation_snapshots` (append-only: id CHECK, update/delete/replace triggers, money as TEXT) and `SqliteRecommendationSnapshotRepo` (`put` inserts or compares in one transaction: Stored, AlreadyStored or Conflict; `get` gives None, Corrupt or Unavailable). It stores and returns the idea as saved, never recomputes risk, and nothing calls it yet (the propose step uses it in slice 26). Size: about 1,238 changed lines in all (the tester's test file is most of it); the kit's review-plan figure counts 514 developer lines against the Q325 cap of 520, with the tester's file not counted. The tech lead accepted the overage over the 300-line plan on 2026-12-18.
- Slice 11b0a, safe keeping of a downloaded price file (AC-518): `BhavcopyClient` gains `download_zip`, `check_zip`,
  `zip_file_name` and `max_download_bytes` (and `open_nofollow` in a new data module); new `bhavcopy_kept` store in the cli
  writes a zip via a temp file and a hard link, so a file already at the real name is never replaced. Nothing reads kept
  files or dates and nothing calls it yet (part 1 of 3 of the PR 354 split).
- Slice 11b0d, test-only download door (AC-520): `BhavcopyClient::for_loopback` behind a new `test-util` feature of `bazaar-data`, switched on only by the cli dev-dependencies (with `wiremock`), never in a normal build; the loopback guard test also checks every feature and dependency table; test_door_guard checks the resolved manifests and that only tests call the door. Moved unchanged from PR 357, which lands its tests.
- Slice 11b0, keep the price files (AC-129): a file already kept under a day's name is read (capped by `nse.max_download_bytes`) and checked: good means kept (`from_disk`), bad is `refused_kept` and left alone; the blanket fail-closed refusal is gone. Details: `F3-kite-data.md`.
- Slice 11b, the HUMAN-ONLY `fetch-bhavcopy --from <day> [--to <day>]` command (AC-116, AC-128): builds the client from `data.toml` `[nse]` (https only, allowed hosts), runs `bhavcopy_fetch`, exits 0 only when every trading day is kept whole; bad arguments (step `arguments`), the first download failure, and any kept file that fails its re-check (`refused_kept`, named with its day) exit 1; nothing is ever replaced. `--to` defaults to today (IST, through the `Clock`). `newest_kept_bhavcopy_date` reads the newest kept day from file names. New fixture `fixtures/config_bhavcopy/data.toml` (copy of `config/data.toml`); the acceptance tests now use that folder as their config. Gate refusal end to end stays `defer: slice 22 (bhavcopy_stale_kept_date_blocks_under_a3)`.
- Slice 9b, instrument list download (AC-91, AC-92, AC-523): `refresh_instruments` in `data/src/instruments/refresh.rs` downloads `/instruments` (size and time capped), unzips with a cap on the unzipped size and a trailer check, parses the whole file, refuses an empty file, and writes only through `upsert_instruments_new_day` under today's IST date; any failure keeps the old master and does not use up the day. New dependency `flate2`. Nothing calls it yet.

## Decisions
- The login page must be under `zerodha.com`, pinned in code, so config cannot widen it (SEC-307-2).

## Deferred
- RISK-378-1: defer: slice 26 (propose_uses_fresh_quote_not_stored_risk). Acceptance note: the stored snapshot names the idea only. Rupee risk, sizing and charges at propose and at approve come from a gate re-run with a fresh quote, never from stored figures. A store `Conflict`, `Corrupt` or `Unavailable` refuses the proposal and names the rule; none falls back to stored figures.
- SEC-378-1: defer: slice 26 (propose_oversized_body_refused). Acceptance note: the propose route keeps a request body-size limit, with a test on the route that an oversized body is refused (decoding allocates the whole string before the length check).
- QUAN-357-1: defer: slice 11b0 (bhavcopy_kept_file_is_atomic_and_byte_identical)
- QUAN-357-2: defer: slice 11b0 (bhavcopy_range_downloads_only_missing_days)
- QUAN-357-3: defer: slice 11b0 (bhavcopy_range_keeps_a_special_session_on_a_weekend)
- defer: slice 21a (missing_source_asof_blocks_entry_naming_rule); 11b bhavcopy_cli_exit_codes covers exit non-zero, nothing written
- Slice 21a criterion for margins, when they are wired into the gate: `defer: slice 21a (margin_unknown_reason_reaches_the_gate, reduce_only_exit_never_asks_margin, margin_reasked_at_approval_with_order_qty, margin_read_after_logout_sends_nothing)`.
  - The margin port answers a bare `Unavailable` (the reason is only logged); the gate's block must name the reason.
  - RISK-323-1: a reduce-only exit approves while the margin source answers Unknown (it is never asked); the approval
    re-run asks again with the order's own quantity.
  - SEC-323-1: each read takes the current login's token, so a read after logout sends nothing.
- SEC-319-1: the `QuoteSource` that reads the token from the login, and a test that a read after logout sends nothing:
  `defer: slice 18a (quote_source_reads_current_login_token, quote_read_after_logout_sends_nothing)`
- RISK-307-1: `complete` runs in a spawned task so a client disconnect cannot cancel it: defer: slice 7
  (callback_disconnect_mid_exchange_still_saves_and_logs_in). Accepted by the owner (Q237).
- SEC-307-3: never log the login link or callback query, keep the callback strict: defer: slice 7 (slice 7 review).
  Accepted by the owner (Q237).
- RISK-307-2 (slice 7 part): the callback answer and the UI read `status()` after `complete`, never `Ok` alone: defer: slice 7 (callback_reply_after_cutoff_says_login_required). Accepted by the owner (Q237).
- `config/calendar.toml` covers only 2026 while the history fetch asks for 3 or more years: `defer: slice 10b (history_range_inside_calendar_years)`. Closed in slice 10b.
- Muhurat stays fail-closed in 10a (error names the date and the calendar; never skip and report). `defer: slice 10b (special_session_bar_accepted_when_in_calendar)`: 10b adds special sessions with hours to calendar.toml, each with `source` and `verified_on`, before the first real run. Closed in slice 10b1 for the rule and the config fields; no real entry is listed.
- Adjusted bases: no change in 10a. `defer: slice 10b (resume_after_corporate_action_never_mixes_bases)`. The overlap check is closed in slice 10b2a; the replace follows in slice 10b2b.
- PR 372 (slice 9a3): `defer: backlog batch (RISK-372-1 gave_later read-count assert; RISK-372-2 Flaky get_dated passthrough; RISK-372-3 clearer refusal wording)`

## History
- 2026-12-17: slice 0 (AC-06 to AC-08): idea id parsing, the proposal contract, the shared idempotency-key rule (the approvals route now calls `check_key`) and the snapshot repo port with its fake. 0b's `idea_id_no_text_yet.rs` is deleted, as its header asked. One PR past the 300-line cap (443 counted with tests at half: 170 code lines, the rest the signed tests), manager decision 2026-12-17 under the owner's Q302/Q303 precedent.
- 2026-12-16: slice 9a3 (AC-505): a watchlist symbol whose row is not dated the latest import gets no spec (`not_in_master`) and its buy is refused; held ones stay exit-only; read errors fail closed. One PR past the 300-line cap, owner Q302 (the overage is the signed tests).
- 2026-12-15: slice 11b0e (AC-521): `bhavcopy_fetch` in the cli downloads a range of trading days and keeps each zip (anything already at a day's name fails closed, step `keep`), with its two name-check unit tests; moved unchanged from PR 357, which lands its acceptance tests next. Nothing calls it until slice 11b.
- 2026-12-15: slice 10b2a (AC-508): a resume re-fetches the last stored bar; if open/high/low/close differ, that symbol and interval is refused with `CandleFetchError::BasisMismatch` (date and both closes), nothing is written, other series go on; a failed overlap fetch is never a match; an empty series skips the check. The whole-series replace is 10b2b (AC-516), so a refused series cannot be repaired until then (fails closed).
- 2026-12-15: slice 10b (AC-504, AC-124, AC-507): the candle fetch stores a bar only once its close plus `kite.bar_settle_secs` (new, unverified until O13: intraday 60, daily 10800) has passed; intraday rows of an F&O stock inside the closing auction are skipped and counted (`skipped_auction`, a repeated stamp refuses the chunk); both ends of a range must lie in covered calendar years; `default_from` gives the default start from `[history]`. Closes `history_range_inside_calendar_years`.
- 2026-12-11: slice 10b4 (AC-510, AC-512): no regular hours on a special-only day; server start on such a day.
- 2026-12-11: slice 9a2 (AC-96): an import replaces the stored instrument list.
- 2026-12-11: slice 9a first half: checked instrument rows and whole-file refusal.
- 2026-12-11: Kite login routes (slice 7).
- 2026-12-11: slice 7b (AC-76, AC-77): the server sets up the Kite login at start.
- 2026-12-11: slice 10b1 (AC-506): special-session hours in the calendar and the history fetch.
- 2026-12-11: slice 51 (AC-127, TS-s50-1..4): kill switch warnings show in reserved space so buttons stay put, dialogs open scrolled to the top, most engage text sits under the buttons, the idea figures stack at 400 px and below. Browser re-check is T2.
- 2026-12-10: slice 0b: stored trade idea and its fingerprint id (AC-03 to AC-05).
- 2026-12-10: PR 307: Kite login (slice 6) and its review fixes (QUAN-307-1, SEC-307-1, SEC-307-2).
- 2026-12-10: PR 302: file token store (slice 4b) and its review fixes (CR-302-1, CR-302-2, QUAN-302-1, SEC-302-1 to SEC-302-4).
- 2026-12-15: LIVE 11b0b: `bhavcopy_fetch` in the cli downloads a range of trading days (from `calendar.toml`) into `<data_dir>/bhavcopy/<yyyy>/`; the first failure stops the run naming the day, anything already at a day's real name fails closed (step `keep`) until the re-check slice; test door `BhavcopyClient::for_loopback` behind the `test-util` feature (dev-dependency of cli only, never in default); cli dev-dependency `wiremock` added.
- 2026-12-15: LIVE 9b0 (AC-522): `InstrumentRepo::upsert_instruments_new_day` refuses a day already imported (`same_day`) inside the replace transaction, so two imports at once give one success; the default body refuses (`same_day_unsupported`); the manual `upsert_instruments` is unchanged.
- 2026-12-24: LIVE 9 (AC-93): HUMAN-ONLY `bazaar-cli refresh-instruments` over `refresh_instruments`; no flags (host from `data.toml`, keys and login from `secrets/`); exits 2 config, 3 credentials, 4 login, 5 `same_day`, 1 other refusal, each naming the step and leaving the master untouched (after login, the lock file and an empty store may be created); a login rejected during the download also exits 4; no server or other crate calls it. Success path covered by a wiremock test through the `test-util` door `KiteClient::for_loopback` (tests/instrument_refresh_loopback.rs). Signed tester files touched, with the coordinator's approval: `crates/cli/tests/instrument_refresh_cli.rs` (RISK-431-1: dead assert and its comment deleted; RISK-431-3: the no-caller guard also searches `refresh_with_client`; CI fix: the binary helper forwards LD_LIBRARY_PATH, DYLD_FALLBACK_LIBRARY_PATH and LLVM_PROFILE_FILE after `env_clear`); `crates/core/tests/instrument_constructor.rs` is identical to develop (restored after `take-tests` deleted it).
- 2026-12-16: LIVE 9b2 (AC-524..AC-526): `refresh_instruments` refuses before `kite.instruments_ready_after_ist` (`before_publish`, nothing requested, day not used up) and refuses a whole file holding a contract that expired before today's IST date (`stale_file`; this backs up the publish-time check and does not prove freshness alone); it asks for `Accept-Encoding: gzip` and has no plain-CSV fallback. The key is an UNVERIFIED placeholder "08:30" until owner input O17; a missing or malformed value is a config error naming the key.
- 2027-01-02: LIVE 12a (AC-1208): the NSE archive address checks (https, host, no login, no port, no redirect), bounded fetch (size cap, timeout) and ArchiveError moved from bhavcopy into crates/data/src/nse_archive.rs; bhavcopy uses it; no behaviour change.
- 2027-01-02: LIVE 12 (AC-1201..AC-1207): `data::banlist` downloads and strictly reads the F&O ban list for one trade date, and `ban_list_read` says Available or Unavailable with one reason variant per rule. No caller yet (21 and 23 wire it), nothing written; detail in `F3-kite-data.md`. Deferred: ban age never looser than the G06 ceiling, slice 21 (`ban_list_age_never_looser_than_g06_ceiling`). URL and format unverified (O13).
