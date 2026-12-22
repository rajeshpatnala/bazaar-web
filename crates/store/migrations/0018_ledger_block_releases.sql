-- F10 AC-82: the owner's releases of the ledger-refused block. Append-only; 0017 and its rows are
-- never touched. through_id is the highest ledger_block_events.id the owner saw; audit_seq names
-- the audit row of kind ledger_block_released written in the same transaction (checked by get).
CREATE TABLE ledger_block_releases (
    id         INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT CHECK (id >= 1),
    through_id INTEGER NOT NULL CHECK (through_id >= 1),
    actor      TEXT    NOT NULL CHECK (actor = 'owner'),
    reason     TEXT    NOT NULL CHECK (length(reason) >= 1),
    at_ns      INTEGER NOT NULL,
    audit_seq  INTEGER NOT NULL CHECK (audit_seq >= 1)
) STRICT;

CREATE TRIGGER ledger_block_releases_no_update BEFORE UPDATE ON ledger_block_releases
BEGIN SELECT RAISE(ABORT, 'ledger_block_releases is append-only'); END;
CREATE TRIGGER ledger_block_releases_no_delete BEFORE DELETE ON ledger_block_releases
BEGIN SELECT RAISE(ABORT, 'ledger_block_releases is append-only'); END;
-- A REPLACE removes the old row without firing the DELETE trigger (see 0012).
CREATE TRIGGER ledger_block_releases_no_replace BEFORE INSERT ON ledger_block_releases
WHEN EXISTS (SELECT 1 FROM ledger_block_releases WHERE id = NEW.id)
BEGIN SELECT RAISE(ABORT, 'ledger_block_releases is append-only: key reuse refused'); END;
