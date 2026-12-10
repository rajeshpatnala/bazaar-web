-- Backtest runs (F9E 14b): append-only run, fold and verdict rows. Forward-only, no existing table
-- is touched. Money and ratios are decimal TEXT (never REAL, so no rounding); dates are ISO text;
-- `created_at` is RFC 3339 with the IST offset. Enum and decimal columns carry no CHECK on purpose:
-- the read path (`BacktestRunRecord::from_stored`) judges every row and reports a bad one as
-- corrupt, so a damaged row is never served or skipped.
CREATE TABLE backtest_runs (
    run_id                   INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT CHECK (run_id >= 1),
    strategy_id              TEXT    NOT NULL,
    strategy_version         INTEGER NOT NULL,
    params_text              TEXT    NOT NULL,
    params_sha256            TEXT    NOT NULL,
    kind                     TEXT    NOT NULL,
    interval                 TEXT    NOT NULL,
    data_from                TEXT    NOT NULL,
    data_to                  TEXT    NOT NULL,
    universe                 TEXT    NOT NULL,
    cost_basis               TEXT    NOT NULL,
    instrument_basis         TEXT    NOT NULL,
    charges_config_sha256    TEXT    NOT NULL,
    backtest_config_sha256   TEXT    NOT NULL,
    charges_kind             TEXT    NOT NULL,
    charges_from             TEXT,
    charges_to               TEXT,
    trials                   INTEGER NOT NULL,
    pooled_trades            INTEGER NOT NULL,
    pooled_net_before_charges TEXT   NOT NULL,
    pooled_net_after_charges TEXT    NOT NULL,
    pooled_profit_factor     TEXT,
    pooled_expectancy_r      TEXT,
    created_at               TEXT    NOT NULL
) STRICT;
CREATE INDEX backtest_runs_lookup
    ON backtest_runs (strategy_id, strategy_version, params_sha256, run_id);

CREATE TABLE backtest_folds (
    run_id             INTEGER NOT NULL,
    fold_index         INTEGER NOT NULL,
    oos_from           TEXT    NOT NULL,
    oos_to             TEXT    NOT NULL,
    trades             INTEGER NOT NULL,
    net_before_charges TEXT    NOT NULL,
    net_after_charges  TEXT    NOT NULL,
    PRIMARY KEY (run_id, fold_index)
) STRICT;

-- One verdict per run. `verdict` is not_assessed, pass or fail; `basis` is set for a pass only;
-- `reasons` is a JSON array of texts, for a fail only.
CREATE TABLE backtest_verdicts (
    run_id  INTEGER NOT NULL PRIMARY KEY,
    verdict TEXT    NOT NULL,
    basis   TEXT,
    reasons TEXT
) STRICT;

CREATE TRIGGER backtest_runs_no_update BEFORE UPDATE ON backtest_runs
BEGIN SELECT RAISE(ABORT, 'backtest_runs is append-only'); END;
CREATE TRIGGER backtest_runs_no_delete BEFORE DELETE ON backtest_runs
BEGIN SELECT RAISE(ABORT, 'backtest_runs is append-only'); END;
-- INSERT OR REPLACE removes the old row without firing the DELETE trigger: refuse a reused key.
CREATE TRIGGER backtest_runs_no_replace BEFORE INSERT ON backtest_runs
WHEN EXISTS (SELECT 1 FROM backtest_runs WHERE run_id = NEW.run_id)
BEGIN SELECT RAISE(ABORT, 'backtest_runs is append-only: key reuse refused'); END;

CREATE TRIGGER backtest_folds_no_update BEFORE UPDATE ON backtest_folds
BEGIN SELECT RAISE(ABORT, 'backtest_folds is append-only'); END;
CREATE TRIGGER backtest_folds_no_delete BEFORE DELETE ON backtest_folds
BEGIN SELECT RAISE(ABORT, 'backtest_folds is append-only'); END;
-- A rowid table: an explicit reused rowid would also replace a row (an unset rowid reads as -1).
CREATE TRIGGER backtest_folds_no_replace BEFORE INSERT ON backtest_folds
WHEN EXISTS (SELECT 1 FROM backtest_folds
             WHERE (run_id = NEW.run_id AND fold_index = NEW.fold_index) OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'backtest_folds is append-only: key reuse refused'); END;

CREATE TRIGGER backtest_verdicts_no_update BEFORE UPDATE ON backtest_verdicts
BEGIN SELECT RAISE(ABORT, 'backtest_verdicts is append-only'); END;
CREATE TRIGGER backtest_verdicts_no_delete BEFORE DELETE ON backtest_verdicts
BEGIN SELECT RAISE(ABORT, 'backtest_verdicts is append-only'); END;
CREATE TRIGGER backtest_verdicts_no_replace BEFORE INSERT ON backtest_verdicts
WHEN EXISTS (SELECT 1 FROM backtest_verdicts WHERE run_id = NEW.run_id)
BEGIN SELECT RAISE(ABORT, 'backtest_verdicts is append-only: key reuse refused'); END;
