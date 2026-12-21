CREATE TABLE partner_product_discounts (
    partner_id INTEGER NOT NULL REFERENCES partners(user_id) ON DELETE CASCADE,
    product_id TEXT NOT NULL REFERENCES products(id) ON DELETE CASCADE,
    discount_percent NUMERIC(5, 2)
        CHECK (discount_percent >= 0 AND discount_percent < 100),
    discounted_price DECIMAL(10, 2)
        CHECK (discounted_price > 0),
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW(),
    PRIMARY KEY (partner_id, product_id),
    CHECK (num_nonnulls(discount_percent, discounted_price) = 1)
);

CREATE INDEX idx_partner_product_discounts_product_id ON partner_product_discounts(product_id);
