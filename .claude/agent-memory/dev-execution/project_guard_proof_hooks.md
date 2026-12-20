---
name: guard-proof-hooks
description: Command guards block shell functions, loops with `just $var`, and python heredocs; guard proofs need a mutation script file plus one plain command per mutation
metadata:
  type: project
---

Seen 2026-12-19 (PR 405): the hooks refused a bash function, a `for g in ...; just cargo ...` loop (kit command named by a variable), and `python3 - <<EOF` (inline code that starts programs).

**Why:** the guards must be able to read every command that runs.

**How to apply:** write a script in the scratchpad that applies one keyed `str.replace` mutation (assert that the anchor is found), back up the file, and run `python3 script.py gN && just cargo nextest run -p <crate> <filter> --no-fail-fast | grep ...; cp backup file` as one plain command per guard. For record edits, use the Edit tool, not a heredoc.
