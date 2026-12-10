-- BZ-512 b1: first finished reply to an approval decision, keyed by actor, intent and key.
-- written_at is RFC3339 text in IST (+05:30) from the caller's Clock; no database default.
-- The outcome set is the finishing outcomes only: never queued, never error.
CREATE TABLE decision_replays (
    actor      TEXT NOT NULL CHECK (length(actor) > 0),
    intent_id  TEXT NOT NULL CHECK (length(intent_id) > 0),
    idem_key   TEXT NOT NULL CHECK (length(idem_key) BETWEEN 8 AND 64),
    decision   TEXT NOT NULL CHECK (decision IN ('approve', 'decline')),
    outcome    TEXT NOT NULL CHECK (outcome IN ('declined', 'expired', 'blocked', 'quote_drifted',
        'guard_blocked', 'placed', 'placed_unrecorded', 'exec_failed', 'decision_unconfirmed')),
    detail     TEXT,
    written_at TEXT NOT NULL,
    PRIMARY KEY (actor, intent_id, idem_key)
);
CREATE INDEX decision_replays_written_at ON decision_replays (written_at);
-- A stored reply is never changed: only the first write counts.
CREATE TRIGGER decision_replays_no_update BEFORE UPDATE ON decision_replays
BEGIN
    SELECT RAISE(ABORT, 'decision_replays rows are never updated');
END;
-- INSERT OR REPLACE removes the old row without firing a delete or update trigger: refuse a
-- reused key or rowid. put_first inserts only when the key is absent, so it never trips this.
-- The rowid branch relies on NEW.rowid being -1 for an implicit rowid in a BEFORE INSERT
-- trigger, so `NEW.rowid > 0` keeps it from matching anything then; only an explicit rowid is checked.
CREATE TRIGGER decision_replays_no_replace BEFORE INSERT ON decision_replays
WHEN EXISTS (SELECT 1 FROM decision_replays
             WHERE (actor = NEW.actor AND intent_id = NEW.intent_id AND idem_key = NEW.idem_key)
                OR (NEW.rowid > 0 AND rowid = NEW.rowid))
BEGIN
    SELECT RAISE(ABORT, 'decision_replays rows are never replaced');
END;
