---
name: core-tests-need-test-util
description: Selected-package test runs including bazaar-core fail to compile without the test-util feature; tester tests may also fail lint
metadata:
  type: project
---

`just cargo nextest run -p bazaar-core ...` fails with `unresolved import bazaar_core::testutil` unless you add `--features bazaar-core/test-util`.

**Why:** `testutil` is feature-gated and only the full workspace run turns it on.

**How to apply:** add the flag for targeted core runs. Also run `just dev-gate` soon after taking the tester's tests: the acceptance branch is not necessarily lint-clean (seen in LIVE 8a, 2026-12-11).
