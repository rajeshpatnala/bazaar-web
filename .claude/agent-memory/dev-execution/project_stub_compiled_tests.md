---
name: stub-compiled-tests
description: Tester tests written before the code (compiled against a stub) can break on rules an earlier merged slice added; run them on the real code at once and report, never edit them
metadata:
  type: project
---

Seen 2026-12-10 (LIVE slice 0b): the tester's `evidence(own)` helper built `RunEvidence` with own_trades 0 and a non-zero own net, which merged slice 0a refuses (`OwnNetWithoutTrades`), so 3 agreed tests panicked in the helper for any implementation.

**Why:** the tests were only compiled against a signature stub, never run against the merged constructors they call.

**How to apply:** right after `just take-tests` + a first build, run the slice's tests; a failure inside a test helper (not an assertion) is a test bug: post it with `just test-list add ... --section question`, prove the code passes with a local uncommitted helper fix, restore the file, and hand back `blocked` (gate cannot pass, so no pre-pr/PR).
