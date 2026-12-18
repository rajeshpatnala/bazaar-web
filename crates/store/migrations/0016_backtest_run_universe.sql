-- Backtest run universe (F9E 14d): the stock list, per-stock out-of-sample rows, skip counts and
-- worst single-stock drawdown of a run. Forward-only: existing rows are not touched. The new run
-- columns are nullable only because SQLite cannot add a NOT NULL column without a default; a NULL
-- (every 0014-era row) is read as corrupt and never served. Money and ratios are decimal TEXT.
ALTER TABLE backtest_runs ADD COLUMN universe_source TEXT;         -- config_named | ad_hoc
ALTER TABLE backtest_runs ADD COLUMN universe_sha256 TEXT;         -- of the member tokens, ascending, joined by ','
ALTER TABLE backtest_runs ADD COLUMN universe_basis TEXT;          -- current_members | point_in_time
ALTER TABLE backtest_runs ADD COLUMN pooled_distinct_entry_dates INTEGER;
ALTER TABLE backtest_runs ADD COLUMN pooled_skipped INTEGER;
ALTER TABLE backtest_runs ADD COLUMN pooled_order_cap_skips INTEGER;
-- Plain run only; all three NULL for a walk-forward run or a run with no trades.
ALTER TABLE backtest_runs ADD COLUMN worst_drawdown_token INTEGER;
ALTER TABLE backtest_runs ADD COLUMN worst_drawdown_abs TEXT;
ALTER TABLE backtest_runs ADD COLUMN worst_drawdown_pct TEXT;

CREATE TABLE backtest_universe_members (
    run_id INTEGER NOT NULL,
    token  INTEGER NOT NULL,
    PRIMARY KEY (run_id, token)
) STRICT;

CREATE TABLE backtest_instrument_rows (
    run_id            INTEGER NOT NULL,
    token             INTEGER NOT NULL,
    trades            INTEGER NOT NULL,
    net_after_charges TEXT    NOT NULL,
    sum_r             TEXT    NOT NULL,
    PRIMARY KEY (run_id, token)
) STRICT;

CREATE TRIGGER backtest_universe_members_no_update BEFORE UPDATE ON backtest_universe_members
BEGIN SELECT RAISE(ABORT, 'backtest_universe_members is append-only'); END;
CREATE TRIGGER backtest_universe_members_no_delete BEFORE DELETE ON backtest_universe_members
BEGIN SELECT RAISE(ABORT, 'backtest_universe_members is append-only'); END;
CREATE TRIGGER backtest_universe_members_no_replace BEFORE INSERT ON backtest_universe_members
WHEN EXISTS (SELECT 1 FROM backtest_universe_members
             WHERE (run_id = NEW.run_id AND token = NEW.token) OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'backtest_universe_members is append-only: key reuse refused'); END;

CREATE TRIGGER backtest_instrument_rows_no_update BEFORE UPDATE ON backtest_instrument_rows
BEGIN SELECT RAISE(ABORT, 'backtest_instrument_rows is append-only'); END;
CREATE TRIGGER backtest_instrument_rows_no_delete BEFORE DELETE ON backtest_instrument_rows
BEGIN SELECT RAISE(ABORT, 'backtest_instrument_rows is append-only'); END;
CREATE TRIGGER backtest_instrument_rows_no_replace BEFORE INSERT ON backtest_instrument_rows
WHEN EXISTS (SELECT 1 FROM backtest_instrument_rows
             WHERE (run_id = NEW.run_id AND token = NEW.token) OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'backtest_instrument_rows is append-only: key reuse refused'); END;
