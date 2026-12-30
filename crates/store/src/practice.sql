-- The Practice account's tables, as the Python engine's data layer makes them.
-- A test compares them with an account Python made.
CREATE TABLE capital (
    id           TEXT PRIMARY KEY DEFAULT 'default',
    initial      REAL NOT NULL,
    current      REAL NOT NULL,
    used_margin  REAL NOT NULL DEFAULT 0.0,
    updated_at   REAL NOT NULL
);

CREATE TABLE sandbox_config (
    id                    TEXT PRIMARY KEY DEFAULT 'default',
    starting_capital      REAL NOT NULL,
    equity_leverage       INTEGER NOT NULL DEFAULT 1,
    futures_leverage      INTEGER NOT NULL DEFAULT 1,
    option_buy_leverage   INTEGER NOT NULL DEFAULT 1,
    option_sell_leverage  INTEGER NOT NULL DEFAULT 1,
    squareoff_time        TEXT NOT NULL DEFAULT '15:20',
    fno_squareoff_time    TEXT NOT NULL DEFAULT '15:25',
    mcx_squareoff_time    TEXT NOT NULL DEFAULT '23:25',
    updated_at            REAL NOT NULL
);

CREATE TABLE sandbox_migrations (
    source_key   TEXT PRIMARY KEY,
    row_counts   TEXT NOT NULL,
    migrated_at  REAL NOT NULL
);

CREATE TABLE orders (
    order_id    TEXT PRIMARY KEY,
    symbol      TEXT NOT NULL,
    exchange    TEXT NOT NULL,
    action      TEXT NOT NULL CHECK (action IN ('BUY', 'SELL')),
    quantity    INTEGER NOT NULL,
    price       REAL NOT NULL,
    trigger_price REAL NOT NULL DEFAULT 0.0,
    stop_triggered INTEGER NOT NULL DEFAULT 0 CHECK (stop_triggered IN (0, 1)),
    pricetype   TEXT NOT NULL DEFAULT 'MARKET',
    product     TEXT NOT NULL DEFAULT 'MIS',
    strategy    TEXT NOT NULL DEFAULT '',
    status      TEXT NOT NULL DEFAULT 'COMPLETE'
                CHECK (status IN ('PENDING', 'COMPLETE', 'CANCELLED', 'REJECTED', 'PARTIAL')),
    filled_qty  INTEGER NOT NULL DEFAULT 0,
    avg_fill_px REAL,
    fill_time   REAL,
    price_source TEXT,
    price_age_s INTEGER,
    unit_margin REAL,
    exit_only   INTEGER NOT NULL DEFAULT 0 CHECK (exit_only IN (0, 1)),
    created_at  REAL NOT NULL,
    updated_at  REAL NOT NULL
);

CREATE INDEX idx_orders_created ON orders (created_at);

CREATE INDEX idx_orders_status  ON orders (status)
    WHERE status IN ('PENDING', 'PARTIAL');

CREATE TABLE trades (
    trade_id      TEXT PRIMARY KEY,
    order_id      TEXT NOT NULL REFERENCES orders(order_id) ON DELETE CASCADE,
    symbol        TEXT NOT NULL,
    exchange      TEXT NOT NULL,
    action        TEXT NOT NULL CHECK (action IN ('BUY', 'SELL')),
    quantity      INTEGER NOT NULL,
    price         REAL NOT NULL,
    product       TEXT NOT NULL DEFAULT 'MIS',
    strategy      TEXT NOT NULL DEFAULT '',
    price_source  TEXT,
    price_age_s   INTEGER,
    traded_at     REAL NOT NULL,
    charges       REAL NOT NULL DEFAULT 0.0,
    charges_json  TEXT NOT NULL DEFAULT ''
);

CREATE INDEX idx_trades_traded_at ON trades (traded_at DESC);

CREATE INDEX idx_trades_order ON trades (order_id);

CREATE TABLE positions (
    position_id     TEXT PRIMARY KEY,
    symbol          TEXT NOT NULL,
    exchange        TEXT NOT NULL,
    product         TEXT NOT NULL DEFAULT 'MIS',
    net_qty         INTEGER NOT NULL DEFAULT 0,
    avg_price       REAL NOT NULL DEFAULT 0.0,
    buy_qty         INTEGER NOT NULL DEFAULT 0,
    buy_value       REAL NOT NULL DEFAULT 0.0,
    sell_qty        INTEGER NOT NULL DEFAULT 0,
    sell_value      REAL NOT NULL DEFAULT 0.0,
    realised_pnl    REAL NOT NULL DEFAULT 0.0,
    unrealised_pnl  REAL NOT NULL DEFAULT 0.0,
    price_source    TEXT,
    price_age_s     INTEGER,
    unit_margin    REAL,
    updated_at      REAL NOT NULL,
    UNIQUE (symbol, exchange, product)
);

CREATE INDEX idx_positions_sym_ex
    ON positions (symbol, exchange, product);

CREATE TABLE pnl (
    session_date     TEXT PRIMARY KEY,
    realised_total   REAL NOT NULL DEFAULT 0.0,
    unrealised_total REAL NOT NULL DEFAULT 0.0,
    gross_pnl        REAL NOT NULL DEFAULT 0.0,
    charges          REAL NOT NULL DEFAULT 0.0,
    net_pnl          REAL NOT NULL DEFAULT 0.0,
    total_trades     INTEGER NOT NULL DEFAULT 0,
    high_water_mark  REAL NOT NULL DEFAULT 0.0,
    max_drawdown     REAL NOT NULL DEFAULT 0.0,
    updated_at       REAL NOT NULL
);

CREATE TABLE mtm (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    position_id     TEXT NOT NULL REFERENCES positions(position_id) ON DELETE CASCADE,
    tick_ts         REAL NOT NULL,
    ltp             REAL NOT NULL,
    qty             INTEGER NOT NULL,
    unrealised      REAL NOT NULL
);

CREATE INDEX idx_mtm_position_ts ON mtm(position_id, tick_ts DESC);

CREATE TRIGGER mtm_cap AFTER INSERT ON mtm
WHEN (NEW.id % 1000 = 0)
BEGIN
    DELETE FROM mtm WHERE id < NEW.id - 100000;
END;

CREATE TABLE exits (
    exit_id         TEXT PRIMARY KEY,
    scope           TEXT NOT NULL CHECK (scope IN ('leg', 'position')),
    legs            TEXT NOT NULL,
    side            INTEGER NOT NULL DEFAULT 0,
    stop            REAL,
    target          REAL,
    trail           REAL,
    trail_ref       REAL,
    status          TEXT NOT NULL DEFAULT 'ACTIVE'
                    CHECK (status IN ('ACTIVE', 'TRIGGERED', 'CLOSED', 'CANCELLED')),
    reason          TEXT,
    trigger_value   REAL,
    exit_order_ids  TEXT NOT NULL DEFAULT '[]',
    created_at      REAL NOT NULL,
    updated_at      REAL NOT NULL
);

CREATE INDEX idx_exits_status ON exits (status) WHERE status = 'ACTIVE';
