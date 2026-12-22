CREATE TABLE referral_settings (
    id BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (id),
    is_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    discount_percent NUMERIC(5, 2) NOT NULL DEFAULT 5
        CHECK (discount_percent >= 0 AND discount_percent < 100),
    reward_percent NUMERIC(5, 2) NOT NULL DEFAULT 5
        CHECK (reward_percent >= 0 AND reward_percent < 100),
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW()
);

INSERT INTO referral_settings DEFAULT VALUES;

CREATE TABLE referral_accounts (
    user_id INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    code VARCHAR(16) NOT NULL UNIQUE,
    iban VARCHAR(34),
    account_holder VARCHAR(255),
    discount_percent NUMERIC(5, 2)
        CHECK (discount_percent >= 0 AND discount_percent < 100),
    reward_percent NUMERIC(5, 2)
        CHECK (reward_percent >= 0 AND reward_percent < 100),
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW()
);

ALTER TABLE orders
    ADD COLUMN referrer_id INTEGER REFERENCES referral_accounts(user_id) ON DELETE SET NULL,
    ADD COLUMN referral_code VARCHAR(16),
    ADD COLUMN referral_discount INTEGER,
    ADD COLUMN referral_reward INTEGER;

CREATE INDEX idx_orders_referrer_id ON orders(referrer_id) WHERE referrer_id IS NOT NULL;
CREATE INDEX idx_orders_phone_digits
    ON orders (RIGHT(regexp_replace(phone_number, '[^0-9]', '', 'g'), 9));

CREATE TABLE referral_payouts (
    id SERIAL PRIMARY KEY,
    referrer_id INTEGER NOT NULL REFERENCES referral_accounts(user_id) ON DELETE CASCADE,
    amount INTEGER NOT NULL CHECK (amount > 0),
    iban VARCHAR(34) NOT NULL,
    account_holder VARCHAR(255) NOT NULL,
    note TEXT,
    created_by_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_referral_payouts_referrer_id ON referral_payouts(referrer_id, created_at DESC);
