CREATE TABLE partners (
    user_id INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    company_name VARCHAR(255) NOT NULL,
    website VARCHAR(255),
    phone_number VARCHAR(20),
    iban VARCHAR(64),
    discount_percent NUMERIC(5, 2) NOT NULL DEFAULT 0
        CHECK (discount_percent >= 0 AND discount_percent < 100),
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    note TEXT,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW()
);

ALTER TABLE orders
    ADD COLUMN partner_id INTEGER REFERENCES partners(user_id) ON DELETE SET NULL,
    ADD COLUMN partner_commission INTEGER,
    ADD COLUMN external_order_id VARCHAR(255);

CREATE INDEX idx_orders_partner_id ON orders(partner_id) WHERE partner_id IS NOT NULL;
CREATE UNIQUE INDEX idx_orders_partner_external_order_id
    ON orders(partner_id, external_order_id)
    WHERE external_order_id IS NOT NULL;

ALTER TABLE order_items
    ADD COLUMN partner_price DECIMAL(10, 2);

CREATE TABLE partner_payouts (
    id SERIAL PRIMARY KEY,
    partner_id INTEGER NOT NULL REFERENCES partners(user_id) ON DELETE CASCADE,
    amount INTEGER NOT NULL CHECK (amount > 0),
    note TEXT,
    created_by_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_partner_payouts_partner_id ON partner_payouts(partner_id, created_at DESC);
