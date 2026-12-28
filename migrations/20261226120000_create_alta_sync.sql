CREATE TABLE alta_products (
    alta_item INTEGER PRIMARY KEY,
    product_id TEXT UNIQUE REFERENCES products(id) ON DELETE SET NULL,
    mpn TEXT,
    alta_name TEXT NOT NULL,
    alta_price DECIMAL(10, 2) NOT NULL,
    alta_specifications JSONB NOT NULL,
    image_urls TEXT[] NOT NULL,
    image_uuids UUID[] NOT NULL,
    pricing_mode TEXT CHECK (pricing_mode IN ('fixed', 'margin')),
    pricing_value DECIMAL(10, 2) CHECK (pricing_value >= 0),
    is_listed BOOLEAN NOT NULL DEFAULT TRUE,
    enable_when_listed BOOLEAN NOT NULL DEFAULT FALSE,
    details_checked_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CHECK ((pricing_mode IS NULL) = (pricing_value IS NULL))
);

CREATE TABLE alta_settings (
    id BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (id),
    is_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    start_hour INTEGER NOT NULL DEFAULT 7 CHECK (start_hour BETWEEN 0 AND 23),
    end_hour INTEGER NOT NULL DEFAULT 20 CHECK (end_hour BETWEEN 0 AND 23),
    interval_hours INTEGER NOT NULL DEFAULT 2 CHECK (interval_hours BETWEEN 1 AND 24),
    CHECK (start_hour <= end_hour)
);

INSERT INTO alta_settings DEFAULT VALUES;

CREATE TABLE alta_sync_runs (
    id SERIAL PRIMARY KEY,
    is_manual BOOLEAN NOT NULL,
    status TEXT NOT NULL DEFAULT 'running' CHECK (status IN ('running', 'success', 'failed')),
    created_count INTEGER NOT NULL DEFAULT 0,
    updated_count INTEGER NOT NULL DEFAULT 0,
    delisted_count INTEGER NOT NULL DEFAULT 0,
    errors TEXT[] NOT NULL DEFAULT '{}',
    started_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    finished_at TIMESTAMPTZ
);

CREATE INDEX idx_alta_sync_runs_started_at ON alta_sync_runs(started_at DESC);
