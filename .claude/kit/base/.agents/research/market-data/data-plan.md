# Market data plan: what Bazaar needs, where it comes from, how it is downloaded and stored (architect, 2026-12-04)

Status: draft for the owner and tech lead. Design only: no code, config or branch. Not investment advice.
Path note: written here because `.agents/research/data/` is blocked by the owner-data rule (same cause as Q21).
Inputs: `.agents/project.md`, `.agents/plans/{ROADMAP,F3-kite-data,F12-candle-store}.md`,
`.agents/research/strategies/*.md` (daily-strategist section 7), `config/data.toml`, `crates/{data,store}`, `bz-market-data` handbook.
Web checks stopped early (manager's turn limit): everything not marked VERIFIED below is UNVERIFIED.

## 0. Key findings (read first)
1. **Kite Connect is the only source the app should fetch from automatically.** It is a paid broker API the owner subscribes to, and it returns adjusted daily and intraday candles, the instrument master, index and quote data. VERIFIED: Connect plan Rs 500 per app per month includes historical candles and live data; the free Personal plan has none (Zerodha support, S1).
2. **NSE website files (bhavcopy, corporate actions, board meetings, insider filings) should not be fetched by a program without permission.** NSE's terms of use (S6, quoted via search result; the page refused automated fetch) prohibit "any systematic or automated data collection, including scraping, data mining, data extraction and data harvesting". The archive host `nsearchives.nseindia.com` serves those website files. The current plan (ROADMAP slices 11, 12; F3 BZ-409) has a HUMAN-ONLY CLI that downloads from the archive: that is still a program collecting data. **Proposal: change those slices to "import from a file the owner downloaded in the browser"** (no network), and keep a downloader only if NSE confirms in writing.
3. **NSE's Non-Display policy (VERIFIED, S7) covers End-of-Day data used "as part of automated calculations or algorithms to support trading decision making", including derived data for internal analysis**, and asks subscribers to sign an agreement and pay a fee. It is written for subscribers of NSE Data vendors; whether it reaches one person using Kite data or published files for his own decisions is UNVERIFIED. Owner question Q6.
4. **Kite candles are adjusted after the fact** (VERIFIED, S4: bonus, split, rights, spin-off/demerger, dividends of 2% and above). Kite gives no corporate-action list and no raw series (forum, S5, UNVERIFIED). So stored history changes when a stock goes ex: the store must keep versions, or a past day cannot be replayed (section 4.3).
5. **Unattended download is impossible by design**: the Kite token needs a manual login each day and expires about 06:00 IST next day. Every daily update therefore runs when the app is open and logged in, and anything missed is caught up at the next login. Kite keeps history, so a missed day is never a permanent gap (unlike ticks).
6. Config bug to fix: Kite documents **quote at 1 request/second** (VERIFIED, S3); `config/data.toml` has only `default_per_sec = 10`, which the quote adapter would use. Slice 3/8 must add a quote bucket.

## 1. Datasets needed
History lengths are proposals; final values live in `config/data.toml [history]` with `source`/`verified_on`.

| # | Dataset | Used by | History needed | Update | Phase |
|---|---|---|---|---|---|
| 1 | Daily OHLCV, adjusted, equities in the universe | all F8 strategies (donchian_breakout, trend_pullback, bollinger_reversion), regime per stock (F7), scanner (F11), backtest (F9), evening position review | **10 years recommended** (min 6, O6): 200-day averages + walk-forward over several regimes incl. 2020; momentum needs 12 months lookback before its first signal | daily after close | M1 |
| 2 | Daily index bars: Nifty 50 (market mode), India VIX (context), Nifty 500 or sector indices (optional) | market regime / market mode (F7, daily-strategist 2.1), benchmark "beats holding a Nifty 50 fund", turn_of_month_index | same as 1 | daily | M1 |
| 3 | Instrument master (tokens, tick size, lot size, segment, ISIN not in Kite dump) | everything that names an instrument; gate tick rounding | daily snapshot kept (already stored), from first refresh onwards | daily before open | M1 |
| 4 | Universe list with source and date (and historical membership for momentum) | scanner universe (O5), momentum_rank (survivorship-free), sector map for exposure rule (O4) | current list now; history of index changes for momentum | when the index provider rebalances (semi-annual, UNVERIFIED) | M1 (current), P7 (history) |
| 5 | Corporate actions list (ex-date, kind, ratio) | (a) explaining restated Kite history; (b) paper positions held across a split or bonus (quantity changes); (c) the F8 rule "unadjusted instrument = no signals" | from the backfill start | weekly + detector daily | M1 detector, P3 list |
| 6 | Market holidays and special sessions | calendar, job due-ness, gap detection | current and next year | yearly + circulars | exists (2026); 2027 owed (O11, by 2026-12-20) |
| 7 | Results / board-meeting dates with announcement time | G07 events rule, results-in-hold rule (Q-2), results_drift | 2 years past (backtest of results_drift), forward 2-3 months | weekly | P6 |
| 8 | Insider (PIT) disclosures with filing time | insider_buy_follow only (research) | since 2015 for the study | weekly | P8, defer |
| 9 | ETF daily bars (e.g. a Nifty 50 ETF) and ETF charges | turn_of_month_index, benchmark comparison | same as 1 | daily (same Kite path as 1) | P8; charges row missing in `charges.toml` (STT on ETF units UNVERIFIED) |
| 10 | Charges and statutory rates | cost model (F9), sizing, Why panel | current rates exist (2026-11-20); historical rates for the backtest window per O2 | when Zerodha/SEBI change them | exists; O2 open |
| 11 | Raw (unadjusted) daily prices + delivery % (NSE bhavcopy, security-wise file) | cross-check of Kite closes, delivery % context, breadth, delisted names | optional; 1-2 years for cross-checks | optional daily | later, only per Q1 |
| 12 | Live quotes at approval | gate G15 freshness, paper fills | none stored beyond the order record | on demand | M1 (slice 8) |
| 13 | Intraday candles (15-minute, 1-minute) | not used by any current daily strategy; later intraday work and paper-fill realism | 15m 1 year (config now); 1m none | daily | not M1 (Q4) |
| 14 | F&O ban list | F&O only (later phase); cash equity does not need it | current day only | daily | F&O phase |

## 2. Sources, terms, limits (checked 2026-12-04)
| Dataset | Source | Automated download allowed? | Format, limits, price | Status |
|---|---|---|---|---|
| 1, 2, 9, 13 | Kite Connect `GET /instruments/historical/{token}/{interval}?from&to` (S2) | Yes: our own paid API subscription, read-only | JSON candles `[ts+0530, o, h, l, c, v]`; intervals minute..60minute, day (VERIFIED S2); **3 requests/s** (VERIFIED S3); max days per call (minute 60, 3/5/10m 100, 15/30m 200, 60m 400, day 2000) **not on the docs page**, only forum (S8): UNVERIFIED, already in `data.toml [kite.span_days]` as owner-confirmed; daily data from about 1990, minute from 2015 (forum staff, S9, UNVERIFIED); Rs 500/month (VERIFIED S1) | adjusted retroactively (S4) |
| 3 | Kite `GET /instruments` (CSV, once a day) | Yes | gz CSV; 10 req/s class (S3); current instruments only (delisted names absent: survivorship) | parser built (F2) |
| 12 | Kite `GET /quote` | Yes | **1 request/s** (VERIFIED S3); up to 500 instruments per call (owner-confirmed 2026-11-22, not re-checked) | slice 8 |
| 2 (TRI), 4 | niftyindices.com constituent CSVs and index methodology/press releases | UNVERIFIED terms; treat like NSE site: owner downloads by hand | CSV | manual |
| 5 | NSE "Corporate actions" page export; BSE corporate actions | **No** (NSE terms, S6); owner exports CSV by hand | CSV export UNVERIFIED (column names to be read from a real file) | manual |
| 6 | NSE holiday circular / holidays page | No (owner copies once a year, as done for 2026) | circular text | exists |
| 7 | NSE/BSE "board meetings" and corporate announcements | No; owner exports by hand | CSV export UNVERIFIED | manual |
| 8 | NSE/BSE insider trading (PIT) disclosures | No; owner exports by hand | CSV export UNVERIFIED | defer |
| 10 | Zerodha charges page; SEBI/NSE circulars for statutory rates | owner copies (done 2026-11-20) | text | exists |
| 11 | NSE archive UDiFF CM bhavcopy `.../content/cm/BhavCopy_NSE_CM_0_0_0_{YYYYMMDD}_F_0000.csv.zip` (pattern from a third-party catalogue and a 2024 forum example, S10: UNVERIFIED); security-wise delivery file | **No by program** (S6) unless NSE agrees; yes by browser | zip CSV, about one file per trading day; NSE also sells historical EOD data via NSE Data & Analytics (S11, price UNVERIFIED) | manual |
| 14 | NSE archive `fo_secban` file | as 11 | URL from memory (UNVERIFIED) | F&O phase |

Never: scraping HTML or NSE's internal JSON endpoints, spoofed browser headers, cookies replay, TradingView extraction, unofficial mirrors (third-party GitHub "downloaders" included).

## 3. How to download
### 3.1 Who runs it
One component, the **data refresh job** inside `bazaar-server` (ROADMAP slice 22), driven by `Clock` + `MarketCalendar`; the same use cases are HUMAN-ONLY `bazaar-cli` commands as fallback (`refresh-instruments`, `fetch-historical`, `import-bhavcopy`, new `import-actions`, `import-events`). A file lock under the data dir ensures one writer at a time (server or CLI, never both).

### 3.2 First back-fill (owner runs once, after login)
1. `refresh-instruments` -> today's snapshot in SQLite.
2. Resolve the universe (Q2) to instrument tokens, plus Nifty 50, India VIX (and the ETF if Q-9 picks turn-of-month).
3. `fetch-historical --interval day --years <Q3>`: per symbol, split the range into windows of `span_days.day` (2000 days), oldest first; each window is one request through the 3/s bucket.
   Cost: 10 years = 2 requests per symbol; Nifty 100 = ~200 requests = **about 1-2 minutes**; Nifty 500 = ~1,000 requests = **about 6 minutes** (at 3/s, before retries).
   15-minute, 1 year (only if Q4 says so): 2 requests per symbol, same order of time.
4. Each window is written as one transaction into the candle store, then its progress row is committed (`import_log`); a crash resumes at the next window, no duplicates (upsert by close time).
5. Report: symbols done / failed, first and last bar per symbol, **gaps** (calendar trading days with no bar; never filled, listed), symbols with listing after the start date (normal, not a gap).

### 3.3 Daily update
| Step | When | What |
|---|---|---|
| Instruments | first login of the day, before the open | new snapshot; if it fails, yesterday's stays and the data panel says so; F&O blocked, equities keep yesterday's master (tick sizes rarely change; flag if older than `max_age`) |
| Daily bars | evening, after `data.toml [history] eod_ready_time` (new key; the time Kite's day candle is final is UNVERIFIED, measure on first runs) | fetch from the last stored bar's date minus `restate_check_days` (new key, proposal 10 sessions) to today; compare the overlap (3.5); append new closed bars |
| Index bars | same run | as above for Nifty 50, VIX |
| Owner files | whenever the owner drops a file in `data/inbox/` (weekly for actions and events) | import, validate, report; the file moves to `data/raw/<kind>/` with its SHA-256 |
| Freshness | end of run | per-source `data_status` row (as_of, fetched_at, result); the scanner and gate read it |

### 3.4 A Mac that sleeps or is closed
- Due-ness is computed from **what is missing**, never from "did the timer fire" (`bz-architecture` section 9). Triggers: server start, wake (clock jump detected by the scheduler tick), and **successful Kite login** (new trigger: without a token nothing can run).
- Missed evening run: the next login fetches every missing trading day oldest first (Kite keeps history), within `catchup_max_days` (proposal 30); beyond that the owner is asked to run `fetch-historical`.
- The evening plan (ideas for tomorrow) runs once for the latest closed date only; missed scans are recorded `missed`, never back-run as if they were on time.
- No launchd or wake scheduling: it cannot help because login is manual each day (Q5 explains the choice to the owner).

### 3.5 Corporate-action adjustment
- Kite already adjusts. The app stores Kite's adjusted bars as **adjusted** (key `adjusted = 1`) and never adjusts them again.
- **Restatement detector** (new): each daily run re-fetches the last `restate_check_days` sessions; if any stored bar differs (beyond 0), Kite has restated that symbol. The job then re-fetches the symbol's full history and writes it as a **new generation** (section 4.3), logs `{symbol, ex_date guess, ratio = old/new close}` and raises a data notice. Strategies for that symbol are blocked until the refetch succeeds.
- Owner-exported corporate-action CSV (dataset 5) is used to label restatements ("1:5 split on 2027-02-10") and for paper positions held across an ex-date (split/bonus change quantity and average price: flag for risk-guardian; not designed here).
- Overnight move beyond `ca_jump_threshold_pct` (new key) with no restatement and no action row: flagged, never auto-fixed.
- Raw bhavcopy prices (if Q1 enables them) stay raw, `adjusted = 0`; adjusted and raw never mix in one read (F12 AC4, already built).

### 3.6 Retries, rate limits, timeouts
- Token buckets per endpoint class from `data.toml` (historical 3/s, quote 1/s, other 10/s); one in-flight historical request at a time.
- GET only is retried: 429 and 5xx with capped exponential backoff plus jitter, `max_attempts` from config (proposal 4), then that symbol is marked failed and the run continues; 4xx other than 429 is not retried; 403 token = "login required", the whole run stops cleanly.
- Every call has connect and request timeouts and a body cap (already in the client base, slice 2).
- One failed source never stamps others fresh and never blocks server start.

### 3.7 Validation (reject, log, never repair)
Per bar: `low <= open, close <= high`, prices > 0, volume >= 0, timestamp on a calendar trading day and inside the session, strictly increasing, no forming bar (a day bar for today only after `eod_ready_time`; intraday bars only when closed). Per run: bar count per symbol vs calendar (gap list), symbols returned vs requested, `max_reject_ratio` (from config) aborts the symbol without writing. Per file import: SHA-256 de-duplication, size and zip-entry caps, header checked by name, file date equals the row date. Optional cross-check: on days with a bhavcopy, the Kite close vs bhavcopy close for un-restated symbols (difference = notice).

## 4. Storage
### 4.1 Layout
| Store | What | Notes |
|---|---|---|
| SQLite `data/bazaar.sqlite` | instruments + daily snapshots (exists, migration 0001); `job_runs` (job, key, status, started, ended, error class); `import_log` (source, key, file sha256, counts, report); `data_status` (source, as_of, fetched_at, result); `candle_generations` manifest (4.3); `corporate_actions` (handbook schema, source, verified_on); `events` (results/board meetings: symbol, ISIN, date, announced_at, source, verified_on); later `insider_disclosures`; universe lists with source/date | all new tables = new migrations, forward-only |
| Parquet `data/candles/` | candles (exists: `<root>/<symbol>/<interval>_<raw\|adj>.parquet`, decimal text, atomic temp+rename) -> extended with a generation suffix (4.3) | one writer |
| Parquet `data/bhavcopy/`, `data/delivery/` | only if Q1 enables NSE files | by date |
| Raw files `data/raw/<kind>/` | every owner-supplied file as received, with sha256 in `import_log`; instrument dumps kept 30 days | evidence for replays and re-imports |
| DuckDB | in-process query engine over the Parquet files (exists, `store/src/duck.rs`); no DuckDB database file is a system of record | rebuildable |

### 4.2 Size estimate (rough, UNVERIFIED until the first back-fill measures it)
| Data | Rows | Disk |
|---|---|---|
| Daily, Nifty 500, 10 years | 500 x 10 x ~248 = ~1.24 M | ~50-100 MB |
| Daily, Nifty 100, 10 years | ~0.25 M | ~10-20 MB |
| 15-minute, Nifty 100, 1 year | 100 x 248 x 25 = ~0.62 M | ~30-60 MB |
| 1-minute, 100 symbols, 1 year | ~9.3 M | ~400-700 MB |
| Generations (restatements, ~a few % of symbols per year) | full copies of restated symbols | +5-10 % a year |
| SQLite (instrument snapshots ~ cash+index rows only, a year) | depends on the filter (CR-34-4) | ~100-300 MB a year; prune policy decided in slice 9 |
Total for M1 (Nifty 100 daily + snapshots): well under 1 GB.

### 4.3 Versioning so a day can be replayed (proposal; ADR needed)
- A **generation** is one immutable copy of a symbol's series: `<symbol>/day_adj.g<N>.parquet`. Inside a generation rows are **append-only**: the writer refuses to change an existing row; any difference (restatement, correction) creates generation N+1 with a reason.
- `candle_generations(symbol, interval, adjusted, generation, created_at, reason, source, first_close, last_close, rows, sha256)` in SQLite.
- A **data snapshot id** for a run = the set of `(symbol, interval, generation)` current at run time + the as-of date. Because rows after the as-of date are filtered out on read and rows up to it never change inside a generation, `replay(run_id)` reads exactly what the run read (daily-strategist 6.3). Old generations are never deleted while a run record points at them.
- Cost: daily appends rewrite one small file per symbol (fine at daily sizes); intraday later may need per-year files.
- This changes F12's single-file-per-series layout: one store slice, readers take a generation argument (default: latest).

### 4.4 Backup
- Time Machine (or any full-disk backup) covering `data/`; FileVault on.
- New HUMAN-ONLY `bazaar-cli backup`: SQLite online copy (`VACUUM INTO`) + Parquet tree + raw files into `data/backups/<date>/`, rotate 7 daily + 4 weekly; `secrets/` is never included.
- Old generations and owner files cannot be re-downloaded from Kite (Kite only serves today's adjusted view), so they are the parts that must be backed up; the latest generation can be rebuilt by re-fetching.
- A restore check (`backup --verify`) recomputes sha256 against the manifest.

## 5. What exists, gaps, build slices, owner steps
### 5.1 Already built or merged (develop, codemap 2026-12-03)
- `config/data.toml`: kite hosts, timeouts, rate limits, span days (owner-confirmed 2026-11-22); `nse.*`, `staleness`, `history` unverified.
- Kite HTTP client base: allowlisted GET, timeouts, body cap, typed errors (ROADMAP slice 2, PR 186).
- Instrument CSV parser + SQLite instruments and dated snapshots (F2).
- Candle store: `CandleSource`/`CandleSink` ports, SQLite adapter, Parquet writer and DuckDB reader with atomic writes (F12).
- Bar builder 1m -> 3..60m and daily (F4); `MarketCalendar` with 2026 holidays; `charges.toml`; `events.toml` placeholder; `watchlists.toml` EXAMPLE.

### 5.2 Planned but not started (ROADMAP Part A data lane)
Slice 3 rate limiter, 4-7 token store and login, 8 quotes/margins, 9 instrument refresh, 10 historical fetch, 11 bhavcopy, 12 ban list, 22 daily refresh job, 39 connections screen.

### 5.3 Gaps this plan adds
G1 quote 1 req/s bucket (config + slice 3/8). G2 slices 11/12 change from download to import-from-file (unless NSE agrees). G3 `job_runs`, `import_log`, `data_status` tables. G4 candle generations + manifest + snapshot id (ADR). G5 restatement detector. G6 login and wake triggers for catch-up. G7 corporate-actions CSV import. G8 events (results/board meetings) CSV import replacing the `events.toml` placeholder for company events (macro events stay in config). G9 universe/constituents import with source and date. G10 index and VIX tokens in the fetch list. G11 backup command. G12 ETF charges row (owner sources it). Later: insider import, ban list, intraday storage.

### 5.4 Phased slices (rough lines, <= 400 each; tech lead finalises)
| Phase | Slice | Size | Depends on |
|---|---|---|---|
| D1 | rate limiter incl. quote 1/s (slice 3 + G1) | ~250 | - |
| D1 | token store, login, callback (slices 4-7) | as planned | - |
| D1 | `job_runs` + `import_log` + `data_status` migration and repos (G3) | ~300 | - |
| D2 | instrument refresh (slice 9) | ~250 | 3, 6 |
| D2 | candle generations + manifest + snapshot id, store side (G4, ADR first) | ~350 | - |
| D2 | historical fetch day bars incl. index/VIX, back-fill + resume + gap report (slice 10 + G10) | ~390 | 3, 6, G3, G4 |
| D3 | restatement detector + full-series refetch (G5) | ~300 | 10, G4 |
| D3 | daily refresh job with login/wake catch-up (slice 22 + G6) | ~350 | 9, 10, G5 |
| D3 | universe import (G9) | ~250 | G3 |
| D4 | corporate-actions CSV import (G7) | ~300 | G3 |
| D4 | events CSV import (G8) | ~300 | G3, Q7 |
| D4 | backup command (G11) | ~200 | G4 |
| D5 (Q1) | bhavcopy + delivery import from local file (slice 11 reworked) | ~350 | G3 |
| Later | insider import; ban list (F&O); 15m/1m storage | M each | owner |
Tests: fake Kite server, fixture files, temp dirs only; restatement test changes a past bar and proves old runs replay unchanged.

### 5.5 What the owner does himself (plain steps)
1. **Kite account and app**: on developers.kite.trade create a Kite Connect app (paid Connect plan, Rs 500 a month, includes historical data). Redirect URL `http://127.0.0.1:8787/api/v1/kite/callback` (O1). Keep the API key and secret private; enter them only with `just set-secret` after slice 5 merges.
2. **Decide the universe and history** (Q2, Q3) and write the list into `config/watchlists.toml` with its source and date (or approve the list the team proposes from an official index file you downloaded).
3. **First download** (after slices 9 and 10 merge): start the app (`just run`), log in to Kite, then run `bazaar-cli refresh-instruments` and `bazaar-cli fetch-historical`. Expect a few minutes; read the report (symbols done, gaps). Tell the team about any failure message; do not retry in a loop.
4. **Every trading day**: open the app and log in to Kite (morning). Leave it open in the evening after the close so the evening run fetches the day; if you miss it, the next login catches up.
5. **Weekly (5 minutes, if Q7 = a)**: on nseindia.com, export the board-meetings/results calendar and the corporate-actions list as CSV in your browser, drop them in `data/inbox/`; the app imports them and shows a report.
6. **Yearly**: copy the next year's NSE holiday list into `config/calendar.toml` (2027 due by 2026-12-20, O11).
7. **Backups**: keep Time Machine on; run `bazaar-cli backup` weekly once it exists.

## 6. Questions for the owner (plain language; recommendation in bold)
1. **NSE files (bhavcopy, delivery %):** NSE's website terms forbid programs collecting data. (a) the app downloads them anyway; (b) you download them in the browser and the app imports them; (c) skip NSE files for now and use Kite only; (d) email NSE (marketdata@nse.co.in) and ask for written permission first. **Recommend (c) now, (b) when delivery % or cross-checks are wanted, (d) only if you want automation.**
2. **Which stocks?** (a) Nifty 50; (b) Nifty 100; (c) Nifty 500. **Recommend (b)**: 1-2 minutes to download, enough choice for ideas; move to (c) when momentum ranking is built.
3. **How many years of daily history?** (a) 3; (b) 6; (c) 10. **Recommend (c)**: costs only seconds more and tests strategies through more market types, including 2020.
4. **Intraday (15-minute or 1-minute) data?** (a) none for now; (b) 15-minute for 1 year. **Recommend (a)**: every current strategy uses daily bars only.
5. **When does the daily download run?** (a) the evening run while the app is open and logged in, with catch-up at your next login; (b) also wake the Mac on a schedule. **Recommend (a)**: (b) cannot work because Kite needs your manual login each day.
6. **NSE's "non-display" data policy** may cover using market data in automated trading calculations, even end-of-day data. (a) proceed on the Kite subscription for personal use; (b) ask NSE first. **Recommend (b), a short email, while building on (a)**: this is a legal reading, not something the team can verify.
7. **Results and board-meeting dates:** (a) you export a CSV weekly from NSE (5 minutes); (b) no dates, the app only warns "results dates not checked". **Recommend (a)**: the results-in-hold rule (Q-2 in the strategist plan) needs it.
8. **Insider buying data:** (a) later, only if the study shows enough events; (b) now. **Recommend (a).**
9. **Backups:** (a) Time Machine only; (b) Time Machine plus the app's own weekly backup. **Recommend (b)**: old price versions cannot be downloaded again.

## 7. Decisions to record (ADRs for the tech lead / next architect run; not written yet)
- ADR: candle generations and snapshot id for replay (4.3).
- ADR: NSE website files are imported from owner-downloaded files, not fetched by the app (depends on Q1, Q6).
- Plan edits: ROADMAP slices 11/12 and F3 BZ-409 scope; quote 1/s key in `data.toml`.

## Sources (accessed 2026-12-04)
- S1 Zerodha support, Kite API charges: https://support.zerodha.com/category/trading-and-markets/kite-api/articles/what-are-the-charges-for-kite-apis (VERIFIED: Personal free, no historical/real-time; Connect Rs 500 per app per month incl. historical and WebSocket)
- S2 Kite Connect historical docs: https://kite.trade/docs/connect/v3/historical/ (VERIFIED: endpoint, intervals, from/to format, continuous, oi; max days and adjustment not stated)
- S3 Kite Connect exceptions/rate limits: https://kite.trade/docs/connect/v3/exceptions/ (VERIFIED: quote 1/s, historical 3/s, other 10/s, orders 10/s, 400/min, 5000/day)
- S4 Zerodha support, charts vs NSE/BSE records: https://support.zerodha.com/category/trading-and-markets/charts-and-orders/charts/articles/kite-charts-not-matching-as-per-the-records-in-nse-or-bse (VERIFIED: adjustments for bonus, split, rights, spin-off/demerger by COA, dividends >= 2%)
- S5 Kite forum on adjustments / no CA API: https://kite.trade/forum/discussion/comment/43741/ (via search summary, UNVERIFIED)
- S6 NSE terms of use: https://www.nseindia.com/static/nse-terms-of-use (clause quoted from search result; page returned 403/timeout to automated fetch: re-read by hand)
- S7 NSE Data & Analytics, Policy for Non-Display Usage of Market Data: https://nsearchives.nseindia.com/web/sites/default/files/inline-files/Non_Display_Policy.pdf (VERIFIED, read in full; undated)
- S8 Kite forum, per-request day limits: https://kite.trade/forum/discussion/comment/10462/ (UNVERIFIED)
- S9 Kite forum, data availability: https://kite.trade/forum/discussion/comment/53245/ (UNVERIFIED, year not shown)
- S10 NSE UDiFF file name example: https://tradingqna.com/t/has-nse-changed-bhavcopy-location/169551 (third party, UNVERIFIED)
- S11 NSE EOD historical data subscription: https://www.nseindia.com/static/market-data/eod-historical-data-subscription (not opened, UNVERIFIED)
