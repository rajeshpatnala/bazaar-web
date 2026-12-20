---
name: pre-pr-judges-agreed-tests
description: pre-pr can mark an AC "not met" because the signed tester test falls short of the AC; a size waiver does not clear that
metadata:
  type: project
---
pre-pr checks the agreed (signed) tests against each AC, and a gap there is a FIX FIRST even when the code passes (F10 3b, 2026-12-16: AC-60 test used the pass-through gate).

**Why:** the owner rule says no PR opens with FIX FIRST open, and developers may not edit agreed tests.
Fix rounds too (PR 412, 2026-12-21): the tech lead had a test deleted that the AC text names by name; pre-pr then said FIX FIRST "named test missing". If a fix brief deletes or renames a test named in an AC, read the AC text first (dry-run prints it) and flag the clash before building; do not push, return needs-decision (amend the AC text).

**How to apply:** run `just pre-pr --dry-run` as soon as the tests are taken, not after the gate, so a test-vs-AC gap goes to the tester early via `just test-list add ... --section question`. A size waiver from the manager covers only the size major. See [[project_stub_compiled_tests]].
