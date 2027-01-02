---
name: verify-by-backticks
description: kit save-review treats any backticked name in a finding's first "Verify by:" (or the security "verify by" column) as a test that must be added in the change; CI-job verification must be written without backticks
metadata:
  type: feedback
---

`verify_by_missing` (kit.py ~5910) takes the first `Verify by:` match from tech-lead decision, then suggested fix (or the
`verify by` column), and requires each `` `name` `` in it to appear in added test-file lines. So "the CI `deny` job"
blocks a fixed status. `just decide` only accepts bare `fix now` (DECIDE_RX), so the tech lead cannot override the
verify line; the reviewer rewords it (no backticks) on re-save, with the decision in `.agents/decisions.md`.

**Why:** PR 440 (2027-01-02) RISK-440-1: fix done, risk-guardian could not mark fixed.
**How to apply:** when a CI job or manual check is the proof, tell the reviewer to write "Verify by: CI deny job green at <sha>" without backticks. Related: [[verdict-gate]], [[review-file-edits]].
