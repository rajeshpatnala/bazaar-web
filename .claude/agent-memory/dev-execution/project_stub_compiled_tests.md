---
name: stub-compiled-tests
description: Tester tests written before the code (compiled against a stub) can break on rules an earlier merged slice added; run them on the real code at once and report, never edit them
metadata:
  type: project
---

Seen 2026-12-10 (LIVE slice 0b): the tester's `evidence(own)` helper built `RunEvidence` with own_trades 0 and a non-zero own net, which merged slice 0a refuses (`OwnNetWithoutTrades`), so 3 agreed tests panicked in the helper for any implementation.

Seen 2026-12-16 (F10 3f): agreed tests failed clippy -D warnings, one assert ran after a due call that must cancel what it checks, and three "tick before the call" tests ticked at 09:20, outside the fixture calendar's 10:00-14:00 normal session, so they passed with the guard removed. Always do the guard proof on agreed tests too.

Seen 2026-12-18 (F10 3i): paper `pad_ledger` padded to even counts (lone charge -> OrphanCharge -> Storage; real sessions are odd), and a server setup bought 1 share at 99.95 whose fixture charge rounds to 0 (BadCharge -> MarginUnavailable). Check ledger parity and zero-charge buys first; the build queue can take 25 min per run, so batch all test runs into one.

Seen 2026-12-22 (F10 5a3c): a store test planted audit seq 7 in an empty log (0008 continuity trigger refuses), a signed integration test file failed fmt and clippy (no outside expect possible), and an older slice's signed scan pinned the port's fn count. Run fmt --check and clippy on the signed files at once, before coding.

Seen 2026-12-24 (F10 5a3c, cd12d15b): a source scan planted its "mention" by appending to the end of lib.rs, but the scan cuts everything after the first `#[cfg(test)]`, so the plant could never be seen. Also `just take-tests` refuses when the test branch touches Cargo.lock, even when that change matches the dev branch byte for byte.

**Why:** the tests were only compiled against a signature stub, never run against the merged constructors they call.

**How to apply:** right after `just take-tests` + a first build, run the slice's tests; a failure inside a test helper (not an assertion) is a test bug: post it with `just test-list add ... --section question`, prove the code passes with a local uncommitted helper fix, restore the file, and hand back `blocked` (gate cannot pass, so no pre-pr/PR).
