# LIVE PR 254 (slice 3a) - tech lead decisions, 2026-12-06

No kit command writes tech-lead decision cells; these go into the fix brief. Review files are not hand-edited.

Already decided (manager): QUAN-254-1 fix now, SEC-254-1 fix now, QUAN-254-3 defer: backlog.
RISK-254-2 (corrected 2026-12-06; the earlier "fix now" here was stale): defer: slice 8 (kite_busy_or_rate_limited_quote_blocks_gate_g15).

| id | decision |
|---|---|
| QUAN-254-4 | fix now: move the cancelled-caller remark (limiter.rs:92) below the summary line of `acquire`'s doc comment. Same file as QUAN-254-1; no extra round. Close with `just verify-fixes`. |
| RISK-254-3 | fix now: same fix as QUAN-254-4 (duplicate); closes with it. |
| QUAN-254-2 | defer: slice 8 (quote_paths_use_their_own_bucket, quote_bucket_paced_at_configured_rate). No quote caller exists yet, and an unverified number in config breaks the source/verified_on rule. Slice 8 gets AC: Given `[kite] quote_per_sec` in data.toml with source and verified_on, when `/quote`, `/quote/ohlc` or `/quote/ltp` is called, then it goes through its own `Bucket::Quote` paced at that rate; the loader refuses `quote_per_sec` > `default_per_sec` (`quote_paths_use_their_own_bucket`, `quote_bucket_paced_at_configured_rate`). Owner input needed before slice 8 is dispatched: confirm Kite's quote rate limit (and recheck historical 3/s, others 10/s) from the official Kite Connect docs, with the date (add to O13). |
| RISK-254-1 | defer: slice 8 (quote_read_not_queued_behind_bulk_calls). Slice 8 AC: Given a full bulk queue (`/instruments`, historical), when a gate re-run or exit review reads a quote, then the read waits only in the quote lane (own queue cap), never behind bulk calls, and a wait past `io_timeout_secs` returns Unknown, so the idea is blocked naming the rule (`quote_read_not_queued_behind_bulk_calls`). Slice 8's files-owned column adds `kite/limiter.rs`, `core/src/config/data.rs`, `config/data.toml` (3a-3c are merged first, no overlap). |

Feature record (F3) Deferred line for the developer's fix round:
- QUAN-254-2: quote bucket paced at a sourced `quote_per_sec`: defer: slice 8 (quote_paths_use_their_own_bucket, quote_bucket_paced_at_configured_rate).
- RISK-254-1: quote reads in their own lane, never queued behind bulk calls: defer: slice 8 (quote_read_not_queued_behind_bulk_calls).
- RISK-254-2: a Busy or rate-limited quote read blocks the gate, naming the rule: defer: slice 8 (kite_busy_or_rate_limited_quote_blocks_gate_g15).

## Ruling: AC-41..46 in `just pre-pr` (2026-12-06)

AC-41..46 are slice 4 criteria (secrets.rs). Slice 3a does not own that file, so they are out of scope for PR 254: not a FIX FIRST for 3a and no test owed here. Slice 4's own `just pre-pr` checks them. At d663195c1 pre-pr lists them as "cannot tell" and passes overall. AC-32, AC-33 and the retry part of AC-36 belong to slice 3b in the same way.

## Round 6 rulings (fd68e14, 2026-12-06)

| item | decision |
|---|---|
| QUAN-254-6 | duplicate of QUAN-254-2: defer: slice 8 (quote_paths_use_their_own_bucket, quote_bucket_paced_at_configured_rate). Written in quant.md. |
| CR-254-4 (historical bucket client test, AC-36) | SUPERSEDED below: fix now. Was: defer: slice 3c (ac31_paces_calls_to_config_rate). That tester test on `test/LIVE-and-base-webapp-s3c-acceptance` already paces a historical path at `historical_per_sec` through the client; 3c owns client-level proof. Written in code-review.md. |
| CR-254-5 (Busy log attempt number) | defer: slice 3b (busy_refusal_log_has_attempt_number). Attempts exist only once 3b adds retry (AC-35 log part). Written in code-review.md. |
| GUARD literal (limiter.rs:38) | reject: not a rate, retry, backoff or queue number (AC-31). It is a named, documented 1 ms margin that the QUAN-254-1 fix asked for; making it config would let it be set to 0 and reopen QUAN-254-1. |
| tokio `time` feature (crates/data/Cargo.toml) | reject: not a defect. `tokio.workspace = true` inherits the workspace features, which include `time` (Cargo.toml:25). |

F3 Deferred lines: see the pre-pr section below (it supersedes this one).

## Pre-pr FIX FIRST at fd68e14 (2026-12-06)

Merge-check needs pre-pr PASS (`pre_pr_check`). Pre-pr is one tool-free call that sees only the plan's acceptance criteria, the slice checklist and the diff. It never reads review files, and it reads the F3 record only as part of the diff. So Deferred lines in F3 help, but they do not reliably turn "not met" into "cannot tell".

**1. Real fix (developer, one commit). CR-254-4 is now fix now; this replaces my slice 3c deferral.**
- Add `historical_call_waits_in_historical_bucket` in `crates/data/src/kite/client/tests.rs`.
- Setup: a client with `historical_per_sec = 1` and a high `default_per_sec`, on paused tokio time.
- Two historical-path GETs take at least 1 s. A default-path GET made between them is not delayed.
- The test must fail if `get_bytes` (client.rs:160) always uses `Bucket::Default`.
- This clears the major problem and the client-routing part of AC-36. Keep the tester's 3c names (`ac31_*`) unused in 3a.

**2. Exact F3 Deferred lines (replace the current combined QUAN-254-2/RISK-254-1 line and the RISK-254-2 line):**
- QUAN-254-2: quote endpoints paced in their own bucket at a sourced `quote_per_sec`: defer: slice 8 (quote_paths_use_their_own_bucket, quote_bucket_paced_at_configured_rate).
- RISK-254-1: gate and exit quote reads in their own lane, never queued behind bulk calls: defer: slice 8 (quote_read_not_queued_behind_bulk_calls).
- RISK-254-2: a Busy, rate-limited or over-timeout quote read maps to Unknown and blocks the gate naming the rule: defer: slice 8 (kite_busy_or_rate_limited_quote_blocks_gate_g15).
- AC-31 client-level proof under the AC names: defer: slice 3c (ac31_paces_calls_to_config_rate, ac31_clones_share_one_budget).
- AC-31 every retry attempt waits for a slot: defer: slice 3b (ac31_every_retry_attempt_waits_for_a_slot).
- AC-32 bounded retry and backoff: defer: slice 3b (ac32_retries_429_then_gives_up, ac32_retry_after_over_cap_gives_up, ac32_login_required_not_retried).
- AC-33 non-GET never retried, `retry_decision`, CR-186-2 closed: defer: slice 3b (ac33_non_get_never_retried).
- AC-35 attempt number in the retry and refusal logs (CR-254-5): defer: slice 3b (busy_refusal_log_has_attempt_number, ac35_retry_log_has_no_secret).
- AC-36 retry-cap, backoff-cap and no-retry guard proofs, and CR-186-2 removed from Deferred: defer: slice 3b (ac32_backoff_doubles_and_is_capped_without_jitter, ac33_non_get_never_retried).

**3. What pre-pr should then accept:**
- Should pass: AC-34 and AC-35 (already met); AC-31 and AC-36 for 3a (met, with the new test plus the unit tests).
- Not certain: AC-32 and AC-33 are tagged "(3, ...)" in the plan, so the call may still say "not met" for slice 3 work. That is because the plan was not retagged after the split into 3a, 3b and 3c, and the Deferred lines may not override it.
- The sure cure is to retag AC-31..36 in the plan by sub-slice (31: 3a limiter, 3b retry wait, 3c client proof; 32-33: 3b; 34: 3a; 35: 3a loader, 3b logs; 36: 3a, 3b and 3c parts) and allow the named 1 ms pacing margin in AC-31.
- I have not edited the plan, because any edit voids the owner's plan OK (slice-ready HELD until re-OK). Recommended order: the developer commits 1 and 2 and runs pre-pr. If it still says FIX FIRST only on AC-32 or AC-33, I retag and the manager asks the owner for the plan OK again.

GUARD literal and tokio `time`: rejected as above (pre-pr only listed GUARD inside the AC-31 note, not as a problem).

## Round 8 (091ddc2, 2026-12-06)

- QUAN-254-7: defer: slice 3c (ac31_paces_calls_to_config_rate). F3 Deferred line, carried by the next PR that edits F3 (3b): "QUAN-254-7: the client test proves the held historical call is sent once the slot frees: defer: slice 3c (ac31_paces_calls_to_config_rate)."
- Plan OK: Q109 matches the current plan hash (70f74e9d81d8de73), so nothing changed the plan after it. But it was noted under id LIVE-AND-BASE-WEBAPP, and merge-check looks up `plan:LIVE`, the branch's feature id. The OK is needed under `LIVE`.

Approval: not given. QUAN-254-1 is major and the quant verdict is REQUEST CHANGES, so the quant reviewer re-checks after the fix round; approve after that.
