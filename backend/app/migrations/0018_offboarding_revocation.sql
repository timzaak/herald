ALTER TABLE account
    ADD COLUMN disable_attempt UUID,
    ADD COLUMN sessions_revoked BOOLEAN NOT NULL DEFAULT FALSE;

-- Outlive assignment removal and account deletion until the cache acknowledges revocation.
CREATE TABLE eic_session_revocations (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    batch_id UUID NOT NULL,
    user_id UUID NOT NULL,
    client_app_id UUID NOT NULL,
    next_run_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX eic_session_revocations_due ON eic_session_revocations(next_run_at);
CREATE INDEX eic_session_revocations_batch ON eic_session_revocations(batch_id);
