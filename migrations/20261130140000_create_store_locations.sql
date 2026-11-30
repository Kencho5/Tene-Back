CREATE TABLE store_locations (
    id             SERIAL PRIMARY KEY,
    title          TEXT NOT NULL,
    address        TEXT,
    working_hours  TEXT,
    assortment     TEXT,
    latitude       DOUBLE PRECISION NOT NULL,
    longitude      DOUBLE PRECISION NOT NULL,
    search_text    TEXT NOT NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_store_locations_search_trgm ON store_locations USING gin (search_text gin_trgm_ops);
