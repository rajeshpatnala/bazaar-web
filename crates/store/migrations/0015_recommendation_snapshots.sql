-- Recommendation snapshots (LIVE slice 1): one append-only row per scanned idea, keyed by its
-- idea id (64 lowercase hex, `IDEA_ID_LEN` in core). Forward-only, no earlier table is touched.
-- Money, prices and ratios are decimal TEXT (stored as written, so no rounding and the scale is kept);
-- an unknown figure is the text `unknown:<reason>`; times are RFC 3339 with the IST offset.
-- Decimal and enum columns carry no CHECK on purpose: the read path
-- (`RecommendationSnapshot::from_stored`) judges every row and reports a bad one as corrupt.
CREATE TABLE recommendation_snapshots (
    idea_id             TEXT    NOT NULL PRIMARY KEY
        CHECK (length(idea_id) = 64 AND idea_id NOT GLOB '*[^0-9a-f]*'),
    strategy_id         TEXT    NOT NULL,
    instrument_token    INTEGER NOT NULL,
    symbol              TEXT    NOT NULL,
    side                TEXT    NOT NULL,
    entry               TEXT    NOT NULL,
    zone                TEXT    NOT NULL,
    stop                TEXT    NOT NULL,
    target              TEXT    NOT NULL,
    qty                 TEXT    NOT NULL,
    charges             TEXT    NOT NULL,
    risk_inr            TEXT    NOT NULL,
    regime              TEXT    NOT NULL,
    why                 TEXT    NOT NULL,
    as_of               TEXT    NOT NULL,
    evidence            TEXT    NOT NULL,
    min_trades_evidence INTEGER NOT NULL
) STRICT;

CREATE TRIGGER recommendation_snapshots_no_update BEFORE UPDATE ON recommendation_snapshots
BEGIN SELECT RAISE(ABORT, 'recommendation snapshot is append-only'); END;
CREATE TRIGGER recommendation_snapshots_no_delete BEFORE DELETE ON recommendation_snapshots
BEGIN SELECT RAISE(ABORT, 'recommendation snapshot is append-only'); END;
-- INSERT OR REPLACE removes the old row without firing the DELETE trigger: refuse a reused id.
CREATE TRIGGER recommendation_snapshots_no_replace BEFORE INSERT ON recommendation_snapshots
WHEN EXISTS (SELECT 1 FROM recommendation_snapshots WHERE idea_id = NEW.idea_id)
BEGIN SELECT RAISE(ABORT, 'recommendation snapshot is append-only: id reuse refused'); END;
