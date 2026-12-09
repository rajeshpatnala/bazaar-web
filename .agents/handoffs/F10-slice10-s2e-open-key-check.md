dev-execution | F10 slice 10 s2e (RISK-274-3) | feat/F10-slice10-s2e-open-key-check
Status: done. Verify: T0 PASS; T1 open_key_check tests (refuse -1/0 per table with table named; key 1 opens).
Changed: store/src/sqlite.rs (refuse_nonpositive_keys at open), tests/open_key_check.rs, docs/features/F10 record (key-below-1 clause removed from the known limits; fix round RISK-276-1/2).
Merged develop (PR 274 migration 0012); conflict in tests/ledger_fill_fields.rs resolved by taking develop's version (no diff vs develop).
pre-pr: stays FIX FIRST only on AC-45 "cannot tell" and a "ledger_fill_fields changed" major: AC-45 shipped in PR 274 (already in develop); the file has zero diff vs develop. Minors: in-memory open path untested (left); no AC for RISK-274-3 (left).
Checklists: known-pitfalls, area done checklist, store/risk paths; self-check: key-1 case and order_events exemption added; none other.
