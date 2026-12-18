-- Duplicate provider identities require operator reconciliation before migration.
-- No automatic winner: each row may own grants, payments and history.
ALTER TABLE subscription ADD CONSTRAINT uq_subscription_provider_external
    UNIQUE (payment_provider, external_subscription_id);
DROP INDEX idx_subscription_external_provider;
ALTER TABLE subscription DROP COLUMN client_app_id;
COMMENT ON TABLE subscription IS 'User subscriptions scoped to a realm and identified by provider';
