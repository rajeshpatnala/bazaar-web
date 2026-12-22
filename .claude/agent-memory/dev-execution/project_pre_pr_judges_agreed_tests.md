---
name: pre-pr-judges-agreed-tests
description: pre-pr can mark an AC "not met" because the signed tester test falls short of the AC; a size waiver does not clear that
metadata:
  type: project
---
pre-pr checks the agreed (signed) tests against each AC, and a gap there is a FIX FIRST even when the code passes (F10 3b, 2026-12-16: AC-60 test used the pass-through gate).

Seen 2026-12-20 (PR 411 fix round): a new major on an old, unchanged signed scan (handle impl bounded by the first `}` line). Cleared without touching the signed file: a complementary developer test in a dev-owned file (brace-matched scan plus a planted case); the next pre-pr PASSed.

**Why:** the owner rule says no PR opens with FIX FIRST open, and developers may not edit agreed tests.
**How to apply:** run `just pre-pr --dry-run` as soon as the tests are taken, not after the gate, so a test-vs-AC gap goes to the tester early via `just test-list add ... --section question`. A size waiver from the manager covers only the size major. See [[project_stub_compiled_tests]].
