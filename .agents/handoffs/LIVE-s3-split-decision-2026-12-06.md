# LIVE slice 3 (BZ-405b) over the cap: tech lead decision, 2026-12-06

Branch `feat/LIVE-s3-limiter-retry`, pre-pr 1142 counted lines (cap 500; tests count at half).

## Why (a) alone and (b) do not work
- (b) waive the cap: no. The 500 cap is an owner rule and `team.md max_slice_changed_lines`; pre-pr hard-refuses
  above it. Only the owner can change it, and splitting is cheaper than asking.
- (a) tests in a second PR is not enough. Without the two tester files the branch still counts ~770: production
  ~410 plus test code that sits on production paths and counts in full (`kite/test_server.rs` 155,
  `client/tests.rs` hunk 75, inline `mod tests` in `limiter.rs` ~42 and `retry.rs` ~88). The tester's
  `client/tests/retry.rs` alone is 329 counted.

## Decision: three PRs, one developer (af0a6489f56f8e6c0, continued), in order 3a -> 3b -> 3c
Each is a new branch from `just base` (develop). Bring code over with `git checkout feat/LIVE-s3-limiter-retry -- <path>`
and hand-split `client.rs`, `mod.rs`, `Cargo.toml`. Commit nothing else from the old branch's history.
Move test-only code to test paths so it counts at half (kit counts tests by path):
`kite/test_server.rs` -> `kite/tests/test_server.rs` declared in `mod.rs` as `#[cfg(test)] #[path = "tests/test_server.rs"] mod test_server;`
(module path unchanged, so `crate::kite::test_server` still resolves); inline unit tests in `limiter.rs` and `retry.rs`
-> `limiter/tests/unit.rs`, `retry/tests/unit.rs` (`mod unit;` inside the existing `#[cfg(test)] mod tests`).

| PR | branch | contents | est. counted |
|---|---|---|---|
| 3a | `feat/LIVE-s3a-kite-limiter` | `config/data.toml` (all four new keys), `core/src/config/data.rs` (keys + bounds), tester file `core/tests/kite_retry_config.rs`, `kite/limiter.rs` + its unit tests, `KiteError::Busy`, limiter wired into `client.rs` (pacing + bounded queue only, so nothing is dead code), `mod limiter;`, Cargo deps, F3 record (limiter part). ACs: AC-31, AC-34, AC-35 (loader) at unit level | ~330 |
| 3b | `feat/LIVE-s3b-kite-retry` | `kite/retry.rs` (`retry_decision`, backoff) + unit tests, retry loop in `client.rs`, `mod retry;`, `kite/tests/test_server.rs`, developer's `client/tests.rs` tests (keep `ac35_our_retry_log_has_label_attempt_category_only`; drop any test that duplicates a tester test), F3 record (retry part). ACs: AC-32, AC-33, AC-35 (logs), AC-36 | ~380 |
| 3c | `feat/LIVE-s3c-kite-acceptance` | tester file `client/tests/retry.rs` unchanged (taken with `just take-tests`) + the one `mod retry;` line in `client/tests.rs`. Client-level proof of AC-31..35 | ~335 |

Order: 3b starts after 3a merges, 3c after 3b merges (no early start: each needs the previous code on develop).
Condition: 3c merges before any slice wires the Kite client to the server or a real fetch (slice 3 wires nothing).
Reject-ifs of slice 3 carry to all three; add for 3c: "a tester test weakened or edited by the developer".

## Tester work (tester a7fdc597aed0925da, continued)
The developer's two fixes are correct and accepted: `include_str!` needs 6 `../` (tests -> client -> kite -> src ->
data -> crates -> root), and the clippy format!-in-iterator fix in `kite_retry_config.rs`. The tester applies them
on two new branches from develop (old `test/LIVE-and-base-webapp-s3-acceptance` stays as history; never delete):
- `test/LIVE-and-base-webapp-s3a-acceptance`: `crates/core/tests/kite_retry_config.rs` (clippy fix).
- `test/LIVE-and-base-webapp-s3c-acceptance`: `crates/data/src/kite/client/tests/retry.rs` (6 `../`).
The developer then takes them with `just take-tests` on 3a and 3c, so no tester file shows as developer-edited.

## Rebase: no
Develop's 4 new commits (PRs 247, 248, 252, 253) touch no file in this slice. The conflict at ce53293 comes from the
branch's own duplicated tester commits (ce53293/bce20c4, fd94d83/6999431) and the `-s ours` merge, not from develop.
New branches cut from the base replace the rebase; `feat/LIVE-s3-limiter-retry` stays untouched as history.

## Plan edit (manager's call on timing)
Rows 3a/3b/3c and their checklists (copied from the slice 3 checklist, AC ids per the table above) replace row 3 in
`.agents/plans/LIVE-and-base-webapp.md`. Any plan edit voids the owner's plan OK (slice-ready HELD for every slice
until the owner OKs again), so I make it in one batch when the manager says go; until then slice-ready for 3a fails.
Lesson for the plan: slice 3 was estimated ~250 and came in at 1142; estimates must include tester acceptance tests
(at half) and test helpers on production paths.
Cost: about +250-350k tokens (two more review rounds and the split), against an owner question that would only
reach the same cap.
