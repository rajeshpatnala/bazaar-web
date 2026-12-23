---
name: pre-pr-vs-agreed-tests
description: A pre-pr FIX FIRST can ask for behaviour that an earlier slice's agreed tests forbid; run the full gate before trusting the fix, then ask
metadata:
  type: project
---
pre-pr can flag a "major" whose fix breaks an earlier slice's merged acceptance tests (2026-12-11, F10 3a: AC-50 wanted
`StartError::Store` for a corrupt row met by `account.balances()`; slice 2b's `session_events_startup.rs` requires
`StartError::Paper`). Re-running pre-pr after reverting turned the major into a minor and PASS.

**Why:** pre-pr sees only the slice's criteria, not every agreed test in the repo.
**How to apply:** after a pre-pr fix, run `just dev-gate` (full tests) before pushing; if an older agreed test breaks,
revert, add a `just test-list add ... --section question`, say so in the PR and hand-back. Also: after merging develop,
older develop tests may still assert behaviour the slice removes (e.g. the open-lot refusal); updating those is in scope,
name them in the PR. See [[project_stub_compiled_tests]].
