-- Triggers only: no row, id or sequence changes, no table rebuild, and stored rows are not judged.
-- A REPLACE removes the old row without firing the DELETE trigger, so a reused primary or UNIQUE
-- key is refused before the insert. approvals.rs reads the approvals text as "already decided".
-- order_events is WITHOUT ROWID (0003), so (order_id, version) is its only key.
CREATE TRIGGER paper_ledger_no_replace BEFORE INSERT ON paper_ledger
WHEN EXISTS (SELECT 1 FROM paper_ledger WHERE id = NEW.id)
BEGIN SELECT RAISE(ABORT, 'paper_ledger is append-only: key reuse refused'); END;
CREATE TRIGGER approvals_no_replace BEFORE INSERT ON approvals
WHEN EXISTS (SELECT 1 FROM approvals
             WHERE approval_id = NEW.approval_id OR order_id = NEW.order_id)
BEGIN SELECT RAISE(ABORT, 'approvals is append-only: key reuse refused'); END;
CREATE TRIGGER order_events_no_replace BEFORE INSERT ON order_events
WHEN EXISTS (SELECT 1 FROM order_events WHERE order_id = NEW.order_id AND version = NEW.version)
BEGIN SELECT RAISE(ABORT, 'order_events is append-only: key reuse refused'); END;
CREATE TRIGGER kill_switch_events_no_replace BEFORE INSERT ON kill_switch_events
WHEN EXISTS (SELECT 1 FROM kill_switch_events WHERE version = NEW.version)
BEGIN SELECT RAISE(ABORT, 'kill_switch_events is append-only: key reuse refused'); END;
-- Inside a BEFORE INSERT trigger an unset integer key reads as -1, so one stored row with that key
-- would refuse every later append for good. AFTER INSERT sees the assigned key.
CREATE TRIGGER paper_ledger_key_positive AFTER INSERT ON paper_ledger
WHEN NEW.id < 1
BEGIN SELECT RAISE(ABORT, 'paper_ledger key must be positive'); END;
CREATE TRIGGER approvals_key_positive AFTER INSERT ON approvals
WHEN NEW.approval_id < 1
BEGIN SELECT RAISE(ABORT, 'approvals key must be positive'); END;
CREATE TRIGGER kill_switch_events_key_positive AFTER INSERT ON kill_switch_events
WHEN NEW.version < 1
BEGIN SELECT RAISE(ABORT, 'kill_switch_events key must be positive'); END;
-- Only the four kinds the replay knows: any other spelling would pass by the fill and sign rules.
CREATE TRIGGER paper_ledger_known_kind BEFORE INSERT ON paper_ledger
WHEN NEW.kind NOT IN ('opening', 'charge', 'buy', 'sell')
BEGIN SELECT RAISE(ABORT, 'paper_ledger unknown kind'); END;
-- A sell is a credit, a buy or charge a debit, never zero. Amounts are decimal text, so the text
-- is tested (no number conversion rounds it): an optional leading '-', then digits with at most
-- one inner point and a non-zero digit. GLOB stops at NUL, hence the length test.
CREATE TRIGGER paper_ledger_amount_sign BEFORE INSERT ON paper_ledger
WHEN NEW.kind IN ('charge', 'buy', 'sell') AND (
    length(NEW.amount) <> length(CAST(NEW.amount AS BLOB))
    OR (NEW.kind <> 'sell' AND substr(NEW.amount, 1, 1) <> '-')
    OR substr(NEW.amount, CASE NEW.kind WHEN 'sell' THEN 1 ELSE 2 END) NOT GLOB '[0-9]*'
    OR substr(NEW.amount, CASE NEW.kind WHEN 'sell' THEN 1 ELSE 2 END) GLOB '*[^0-9.]*'
    OR substr(NEW.amount, CASE NEW.kind WHEN 'sell' THEN 1 ELSE 2 END) NOT GLOB '*[1-9]*'
    OR NEW.amount GLOB '*.*.*'
    OR NEW.amount GLOB '*.')
BEGIN SELECT RAISE(ABORT, 'paper_ledger amount sign invalid'); END;
