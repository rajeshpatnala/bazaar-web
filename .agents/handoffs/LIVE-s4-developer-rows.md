# LIVE slice 4: in-crate unit-test rows the developer must add (security rulings 2, 3, 7)

Integration tests (branch `test/LIVE-and-base-webapp-s4-acceptance`) cannot reach these. Put them in `#[cfg(test)]` in `crates/data/src/secrets.rs`. The PR may not drop any row.

## Ruling 2: failure seam (private fn pointer or trait inside the module; no public API, no cfg flag that weakens production code)
One test per failing step. Each asserts: old `kite_token` bytes identical, `load` returns the old token, no `kite_token.tmp` left, error is `Unavailable`, one log line `file=kite_token rule=io`.

| test | step forced to fail |
|---|---|
| `ac42_failed_create_keeps_old_token` | temp create |
| `ac42_failed_write_keeps_old_token` | write |
| `ac42_failed_fsync_keeps_old_token` | file `sync_all` |
| `ac42_failed_rename_keeps_old_token` | rename (the integration test of the same name covers only the read-only-dir create failure) |
| `ac42_failed_dir_fsync_keeps_old_token` | directory fsync after rename (result per your design; document it) |
| `ac42_failed_cleanup_keeps_first_error` | step fails, then temp removal fails: first error returned, BOTH rules in the log (two lines), no token content |

## Ruling 3: mode at creation
| test | assert |
|---|---|
| `ac42_open_helper_born_0600_under_umask_000` | the open helper returns a file whose `fstat` mode is 0600 right after open, umask 000 (`OpenOptions::mode(0o600)`, no chmod after create) |

## Ruling 1: guards only unit-testable
| test | assert |
|---|---|
| `owner_mismatch_refused_rule_owner` | file or dir owner != euid is refused, rule `owner` (seam over the stat result) |
| `fifo_token_does_not_hang_rule_not_regular` | token path is a fifo: open `O_NONBLOCK`, fstat says not regular, `Unavailable`, rule `not_regular`, returns promptly |
| `over_size_enforced_by_bounded_read` | reader yielding more than 4097 bytes is cut at `take(4097)` and refused `too_large` even when metadata says small |

## Ruling 7: T20 guard-removal table (PR description, not a test)
Table `guard | how removed | test that failed | test name`. Mandatory rows: mode at creation, dir check, symlink (load and temp), size cap, version, expiry, temp cleanup, save lock. Reviewer spot-checks mode at creation, symlink, lock. Size-cap and version rows count only when `ac43_every_refusal_names_its_rule_in_the_log` fails for them.

## Names the integration tests assume (beyond the earlier note)
- Log line per refusal: `tracing::warn!` with fields `file="kite_token"` and `rule=<value>`; rule values: `symlink file_mode dir_mode not_regular owner io bad_json version blank_token bad_expires_at missing_field too_large not_utf8`. Tests strip quotes, so `rule="x"` and `rule=x` both pass; exactly one `rule=` line per refusal.
- Rule mapping the tests pin: missing `version`/`access_token`/`expires_at` field -> `missing_field`; version present but not 1 -> `version`; empty/truncated/garbage -> `bad_json`; 0000 file -> `io`; read-only dir on save -> `io`; wide dir on save -> `dir_mode`.
- `read_credentials` on a missing dir: kind `Missing`, file `kite_api_key`.
- Dev-dependencies for `crates/data`: `tracing`, `tracing-subscriber`, `chrono-tz`, `serde_json`, `tokio` (rt, macros, rt-multi-thread).
