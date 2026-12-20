---
name: dry-run-size-and-hang-proofs
description: pre-pr --dry-run header counts tester files (real check does not); timeout guard proofs hang, so run in background and kill the test pid; a new store migration breaks two migration tests
metadata:
  type: project
---

Seen 2026-12-20 (F10 5a2r, PR 408): `just pre-pr --dry-run` header said 672 counted (size_note counts all files), the real run said 290 (tester's files excluded via `tester_files`). Judge the cap by the real run's "Size:" line, not the dry-run header.

Timeout guard proof: with `timeout()` removed, a fake that awaits `pending()` makes the test hang forever (nextest has no slow-timeout here). `perl -e 'alarm N; exec'` kills only `just`, not the test binary; `ps -o etime` is blocked by the secret guard. Worked: run the test with run_in_background, `sleep 75; pgrep -fl "<binary>.*<test>"`, then `kill <pid>`: nextest reports SIGTERM FAIL.

A new SQLite migration (0017) broke `audit_tests::migrations_after_7_apply_on_an_existing_v7_database` (add `DROP TABLE <new>` to its rewind list) and `append_only_replace::migration_0012_adds_triggers_only_ac45` (add the table and `version N` to its `later` filter).

**How to apply:** for size use the real pre-pr; for hang proofs use the background+kill recipe; when adding a migration, update those two tests in the same branch. Related: [[pre-pr-wrong-plan]], [[guard-proof-hooks]].
