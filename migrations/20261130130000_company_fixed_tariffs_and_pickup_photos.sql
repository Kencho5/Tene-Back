ALTER TABLE company_tariffs DROP COLUMN price_per_kg;
ALTER TABLE company_pickups DROP COLUMN unit_price;

CREATE TABLE company_pickup_photos (
    id           SERIAL PRIMARY KEY,
    pickup_id    INTEGER NOT NULL REFERENCES company_pickups(id) ON DELETE CASCADE,
    photo_uuid   UUID NOT NULL UNIQUE,
    extension    VARCHAR(10) NOT NULL,
    uploaded_by  INTEGER REFERENCES users(id) ON DELETE SET NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_company_pickup_photos_pickup_id ON company_pickup_photos(pickup_id);
