---
name: env-clear-binary-tests
description: Tests that env_clear() before spawning a workspace binary pass on macOS but fail in Linux coverage CI
metadata:
  type: project
---

A test spawning a workspace binary with `env_clear()` must pass through `LD_LIBRARY_PATH`, `DYLD_FALLBACK_LIBRARY_PATH` and `LLVM_PROFILE_FILE`.

**Why:** Linux CI loads the system libduckdb through the loader path (macOS Homebrew has an absolute install name, so it passes locally). Without the profile variable, a coverage build writes `default_*.profraw` into the child's working directory.

**How to apply:** check locally with `just slot cargo llvm-cov nextest -p bazaar-<crate> --test <name> --no-report`.
