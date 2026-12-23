---
name: sqlite-drop-race
description: Dropping a WAL SqliteStore does not await the pool close; a byte-compare of the db file right after drop is racy
metadata:
  type: feedback
---

`drop(store)` on a file-backed `SqliteStore` (WAL) closes the sqlx pool in the background; the close-time checkpoint can rewrite the main file later. Tests that read the file bytes after a drop must close the pool first (`store.pool.close().await` inside the crate).

**Why:** F9E 15b0a tester test `reads_work_and_every_write_fails` failed almost every run for this reason (2026-12-12).

**How to apply:** when writing store tests that compare files or reopen read-only, close the writer explicitly; flag the pattern in tester tests early instead of chasing it as a production bug.
