# Rust lean checklist (one line per check; distilled from the owner's generic rust skills, 2026-12-10)

Applies with known-pitfalls #9/#10 (lean code; needless length is a MINOR). CLAUDE.md and bz-core golden rules win on any conflict.

## Write it shorter
- `?` with `From`/`#[from]` instead of `match` ladders that only re-wrap errors.
- `let-else` for early returns; let-chains instead of nested `if let`.
- Iterator adapters (`map`, `filter_map`, `find`, `any`, `all`, `sum`, `flat_map`) instead of index loops; no collect-then-iterate.
- `collect::<Result<Vec<_>, _>>()` to stop at the first bad row instead of a manual loop with early return.
- `Option`/`Result` combinators (`map_or`, `ok_or_else`, `is_some_and`, `is_none_or`) over 4-line matches.
- `entry` API for map upserts; `matches!` for one-variant checks; `std::mem::take`/`replace` to move out.
- Derives (`Debug, Clone, PartialEq, Eq, Default, serde`) instead of hand-written impls; `thiserror` for every error `Display`.
- Newtypes with `TryFrom` validate once at the edge (`Price`, `Qty`, `Symbol`), so no re-checks downstream (golden rule 10).
- `std::sync::LazyLock`/`OnceLock`, not `lazy_static`/`once_cell`; inline format args `format!("{x}")`.
- `codemap find <word>` before writing a helper: reuse beats a second copy (pitfall #9).

## Structure
- Dependency direction: domain (core) <- application <- adapters (store, data, broker) <- server; no cycles, no `utils.rs`.
- Separate wire DTOs, domain types and DB rows; convert with `From`/`TryFrom` at the boundary, never pass a row upward.
- `pub(crate)` by default; `pub` is a decision. One concept per module; thin `lib.rs`/`main.rs`.
- Enums over bools and strings for states (pitfall #3); exhaustive `match` on own enums, no `_ =>` that hides a new variant.
- Params borrow (`&str`, `&[T]`, `impl AsRef<Path>`), returns own; no `&String`/`&Vec<T>`/`&Box<T>`.
- No boolean flag params (`run(true, false)`); a named enum or two functions.
- `#[must_use]` on pure money/risk results and builders; `dyn Trait` only for ports needing runtime choice (fakes vs adapters).

## Errors
- One `thiserror` enum per module/bounded context, variants carry context; `anyhow` only in binaries (Cargo.toml note).
- Map to HTTP once, in the server's `ApiError`; log the internal cause once there; clients never see internals.
- No `unwrap`/`expect`/`panic!`/indexing outside tests (golden rule 4); `lock().unwrap()` is NOT an accepted idiom here.
- No `let _ =` / `.ok()` discarding a meaningful `Result` (pitfall #1).
- Integer/Decimal maths: `checked_*`; `as` casts that truncate or change sign become `try_from` (pitfall #6).
- `#[expect(lint, reason = "...")]` over `#[allow]`, scoped to the item, not the file.

## Async
- Never block a Tokio worker: SQLite and CPU-heavy work via `spawn_blocking` or the async driver; no `std::thread::sleep`.
- No `std::sync::Mutex` guard held across `.await`; scope the guard in a block.
- Bounded channels only (`mpsc::channel(n)`), bounded concurrency (`Semaphore`, `buffer_unordered(n)`) (golden rule 11).
- Every outbound call has a timeout; every waiting loop takes a cancellation token (golden rule 7).
- No fire-and-forget `tokio::spawn`: keep the `JoinHandle`/`JoinSet` and handle its error.
- `select!` arms are cancel-safe; a dropped arm must not leave a half-written row or a sent-but-unrecorded order.
- Prefer one owning task + messages (actor, `oneshot` reply) over `Arc<Mutex<_>>` webs; ReplyLost vs Closed stay distinct.
- Don't make a fn `async` unless it awaits; tests use `tokio::time::pause()` and the `Clock` trait, never wall time.

## Performance (only where measured)
- Fix the algorithm first: no O(n^2) on unbounded input, no N+1 queries, batch inserts in one transaction.
- `Vec::with_capacity` when the size is known; reuse buffers in loops; no `format!`/`to_string()` in hot loops.
- Return `impl Iterator` instead of a `Vec` the caller walks once; `Cow` when a value is only sometimes changed.
- `Arc<str>`/`Arc<[T]>` for shared read-only data (instrument master); clone an `Arc`, not the data.
- Bound SQL reads (LIMIT/rowid batches) instead of loading a whole table into memory.
- "Faster" claims come with a before/after measurement; no new perf crates without the owner (new dependency).

## Review smells (code-reviewer: MINOR unless it hides a bug)
- `.clone()`/`.to_string()` added to quiet the borrow checker.
- The same job done in 5x the lines, or a second copy of an existing helper (pitfall #10).
- Manual `impl Display`/`Debug`/`PartialEq` where a derive fits.
- `match` that re-wraps every error variant by hand instead of `#[from]`.
- Functions over ~50 lines doing several jobs; long closures not extracted and named.
- Commented-out code, `dbg!`, `println!` in services (use `tracing` with structured fields, no secrets).
- Stale or file-wide `#[allow]`; `Box<dyn Error>` or `String` errors in library APIs.
- Tests asserting only `is_err()` instead of the variant/rule (pitfall #5): this one is MAJOR on safety paths.
