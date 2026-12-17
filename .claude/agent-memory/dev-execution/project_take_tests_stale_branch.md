---
name: take-tests-stale-branch
description: A tests branch cut before earlier slices merged gives add/add conflicts on take-tests, and its tests may fail rustfmt/clippy; how to resolve and disclose
metadata:
  type: project
---

Seen 2026-12-17 (LIVE slice 0): `test/LIVE-and-base-webapp-s0-acceptance` predated the 0a/0b merges, so `just take-tests` hit add/add conflicts in 3 test files. Resolved by keeping develop's merged-slice versions and adding only this slice's new tests (dropping the tester's stale copy of an older test). pre-pr then lists all 3 files under "tests the developer changed": explain each in the PR and handoff. The signed tests also failed `cargo fmt --check` and clippy `semicolon_if_nothing_returned`: applied rustfmt + 3 semicolons only (no assertion change), disclosed.

**Why:** the tests were written against a stub branch, never run through the gate.

**How to apply:** after take-tests, run the gate at once; fix only whitespace/lint-mechanical issues in agreed tests and name them; anything touching an assertion is a test-list question. Also: when a guard-proof run goes to the background, wait for its notification before restoring the file, or the proof is void. Related: [[stub-compiled-tests]], [[pre-pr-wrong-plan]].
