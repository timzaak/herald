-- ====================================
-- Index email_verification_code.created_at for the expired-row cleanup
-- ====================================
-- The global expired-row cleanup in
-- PostgresVerificationRepository::create_verification_code
-- (`DELETE ... WHERE created_at < now - EMAIL_VERIFICATION_CODE_TTL_SECONDS`)
-- that runs on every verification-code issuance (register / verify_email /
-- reset_password_request — unauthenticated hot paths). 0001_core.sql only
-- indexes (realm_id, email, type) and (realm_id, verification_code), neither
-- of which can serve a bare created_at range predicate, so every issuance
-- paid a full-table sequential scan that grows linearly with the issuance
-- rate times the 30-minute TTL. This index turns the cleanup into a ranged
-- delete; issuance-rate rows within the TTL are bounded, so the index stays
-- proportionally small.

CREATE INDEX IF NOT EXISTS idx_email_verification_code_created_at
    ON email_verification_code (created_at);
