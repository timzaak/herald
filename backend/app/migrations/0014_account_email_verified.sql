-- Track whether an account's email address was proved by its owner (e.g. via
-- verify-email, email change confirmation, OAuth verified claim, LDAP directory
-- mail, or admin creation). Existing rows default to TRUE; self-service password
-- registration sets email_verified = FALSE until mailbox proof completes, blocking
-- pre-squat OAuth/LDAP account takeover.
ALTER TABLE account
    ADD COLUMN email_verified BOOLEAN NOT NULL DEFAULT TRUE;

-- Pre-migration self-registered accounts still awaiting email verification
-- (UserStatus::WaitVerified = 0) have not proved mailbox ownership.
UPDATE account
SET email_verified = FALSE
WHERE status = 0;
