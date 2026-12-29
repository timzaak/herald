-- Enforce realm+RP-wide uniqueness of WebAuthn credential_id so one user cannot
-- register a shadow credential with another user's credential_id and shadow-DoS
-- authentication lookups (which query by realm_id, rp_id, credential_id).
DROP INDEX IF EXISTS uniq_user_passkey_credential_realm_user_rp_cred;
CREATE UNIQUE INDEX IF NOT EXISTS uniq_user_passkey_credential_realm_rp_cred
    ON user_passkey_credential(realm_id, rp_id, credential_id);
