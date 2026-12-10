-- What a trade line traded. Added in place: no rebuild, no row changes, and older lines keep
-- NULL (never an invented fill).
ALTER TABLE paper_ledger ADD COLUMN symbol TEXT;
ALTER TABLE paper_ledger ADD COLUMN qty INTEGER;
ALTER TABLE paper_ledger ADD COLUMN product TEXT;
-- The store's `fill_ok`, again for a write that does not come through it. NULL is tested by
-- name because a comparison with NULL never fires. `GLOB` stops at NUL, so the character
-- length must equal the byte length.
CREATE TRIGGER paper_ledger_trade_fill BEFORE INSERT ON paper_ledger
WHEN NEW.kind IN ('buy', 'sell') AND (
    NEW.symbol IS NULL OR NEW.qty IS NULL OR NEW.product IS NULL
    OR typeof(NEW.qty) <> 'integer' OR NEW.qty NOT BETWEEN 1 AND 4294967295
    OR NEW.product NOT IN ('cnc', 'mis', 'nrml')
    OR length(CAST(NEW.symbol AS BLOB)) NOT BETWEEN 1 AND 64
    OR length(NEW.symbol) <> length(CAST(NEW.symbol AS BLOB))
    OR NEW.symbol GLOB '*[^A-Z0-9_&-]*')
BEGIN SELECT RAISE(ABORT, 'paper_ledger trade line fill fields invalid'); END;
CREATE TRIGGER paper_ledger_no_fill BEFORE INSERT ON paper_ledger
WHEN NEW.kind NOT IN ('buy', 'sell')
    AND (NEW.symbol IS NOT NULL OR NEW.qty IS NOT NULL OR NEW.product IS NOT NULL)
BEGIN SELECT RAISE(ABORT, 'paper_ledger non-trade line carries fill fields'); END;
