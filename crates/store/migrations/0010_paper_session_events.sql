-- Paper session events: append-only. `session` is `paper_ledger.epoch` (epoch n is P#n).
-- `paper_ledger` is only read here: no row, id or sequence changes and no table rebuild.
CREATE TABLE paper_session_events (
    id        INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT CHECK (id >= 1),
    session   INTEGER NOT NULL CHECK (session >= 1),
    event     TEXT    NOT NULL CHECK (event IN ('opened', 'resumed')),
    ts_ist    TEXT    NOT NULL CHECK (length(ts_ist) <= 64),
    actor     TEXT    NOT NULL CHECK (length(actor) <= 500),
    audit_seq INTEGER UNIQUE CHECK (audit_seq >= 1) -- NULL passes: the backfill
) STRICT;
-- Backfill: one `opened` event per epoch, ascending, timed by its opening line (never the
-- clock). Only these rows have no audit link. An epoch without an opening line gives a NULL
-- `ts_ist`, which fails the whole migration.
INSERT INTO paper_session_events (session, event, ts_ist, actor, audit_seq)
SELECT s.epoch, 'opened',
       (SELECT o.ts_ist FROM paper_ledger o
        WHERE o.epoch = s.epoch AND o.kind = 'opening' ORDER BY o.id LIMIT 1),
       'migration_0010', NULL
FROM (SELECT DISTINCT epoch FROM paper_ledger) s
ORDER BY s.epoch;
CREATE TRIGGER paper_session_events_no_update BEFORE UPDATE ON paper_session_events
BEGIN SELECT RAISE(ABORT, 'paper_session_events is append-only'); END;
CREATE TRIGGER paper_session_events_no_delete BEFORE DELETE ON paper_session_events
BEGIN SELECT RAISE(ABORT, 'paper_session_events is append-only'); END;
-- INSERT OR REPLACE removes the old row without firing the DELETE trigger, so a reused id or
-- audit link is refused here.
CREATE TRIGGER paper_session_events_no_replace BEFORE INSERT ON paper_session_events
WHEN EXISTS (SELECT 1 FROM paper_session_events
             WHERE id = NEW.id OR audit_seq = NEW.audit_seq)
BEGIN SELECT RAISE(ABORT, 'paper_session_events is append-only'); END;
CREATE TRIGGER paper_session_events_audit_link BEFORE INSERT ON paper_session_events
WHEN NEW.audit_seq IS NULL
BEGIN SELECT RAISE(ABORT, 'paper_session_events needs an audit link'); END;
