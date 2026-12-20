-- F10 AC-78: the durable ledger-refused block. Append-only; any row means the block is up.
-- order_id is decimal text (a u128 does not fit an INTEGER); rule is a fixed lowercase code.
CREATE TABLE ledger_block_events (
    id       INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT CHECK (id >= 1),
    order_id TEXT    NOT NULL CHECK (length(order_id) BETWEEN 1 AND 39 AND order_id NOT GLOB '*[^0-9]*'),
    rule     TEXT    NOT NULL CHECK (length(rule) BETWEEN 1 AND 64 AND rule NOT GLOB '*[^a-z_]*'),
    actor    TEXT    NOT NULL CHECK (actor = 'engine'),
    at_ns    INTEGER NOT NULL
) STRICT;

CREATE TRIGGER ledger_block_events_no_update BEFORE UPDATE ON ledger_block_events
BEGIN SELECT RAISE(ABORT, 'ledger_block_events is append-only'); END;
CREATE TRIGGER ledger_block_events_no_delete BEFORE DELETE ON ledger_block_events
BEGIN SELECT RAISE(ABORT, 'ledger_block_events is append-only'); END;
-- A REPLACE removes the old row without firing the DELETE trigger (see 0012); the key
-- CHECK keeps a stored -1 from refusing every later append.
CREATE TRIGGER ledger_block_events_no_replace BEFORE INSERT ON ledger_block_events
WHEN EXISTS (SELECT 1 FROM ledger_block_events WHERE id = NEW.id)
BEGIN SELECT RAISE(ABORT, 'ledger_block_events is append-only: key reuse refused'); END;
