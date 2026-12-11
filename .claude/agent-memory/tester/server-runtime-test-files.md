---
name: server-runtime-test-files
description: A new test file under server/src/runtime/tests needs a mod line in runtime.rs that the tester branch cannot carry
metadata:
  type: project
---

A new file in `crates/server/src/runtime/tests/` compiles only with a `mod x;` line inside `runtime.rs`'s test module. `just take-tests` refuses non-test files, so the developer adds that line.

**Why:** the paper executor's `accept` is crate-private, so executor refusals must be tested through this server rig, not `cli/tests/`.

**How to apply:** add the line locally to run the test, restore `runtime.rs` before committing, and tell the developer in the shared test list.
