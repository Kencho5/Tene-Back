ALTER TABLE company_contracts
    ADD COLUMN contract_type TEXT NOT NULL DEFAULT 'standard'
        CHECK (contract_type IN ('standard', 'free'));
