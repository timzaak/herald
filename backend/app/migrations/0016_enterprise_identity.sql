-- Denials must survive SCIM directory deletion to prevent restoring revoked access.

CREATE TABLE IF NOT EXISTS org_identity_connections (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    client_app_id UUID NOT NULL REFERENCES client_app(id) ON DELETE RESTRICT,
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    protocol TEXT NOT NULL CHECK (protocol IN ('saml', 'scim', 'ldap')),
    enabled BOOLEAN NOT NULL DEFAULT FALSE,
    paused BOOLEAN NOT NULL DEFAULT FALSE,
    config_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    secret_ciphertext BYTEA NULL,
    secret_key_version INTEGER NOT NULL DEFAULT 1,
    version INTEGER NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT org_identity_connections_org_protocol_unique UNIQUE (org_id, protocol)
);

CREATE INDEX IF NOT EXISTS idx_org_identity_connections_scope
    ON org_identity_connections (realm_id, client_app_id, org_id);

CREATE UNIQUE INDEX IF NOT EXISTS idx_org_single_enabled_login
    ON org_identity_connections (org_id)
    WHERE enabled = TRUE AND protocol IN ('saml', 'ldap');

CREATE TABLE IF NOT EXISTS org_scim_tokens (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    connection_id UUID NOT NULL REFERENCES org_identity_connections(id) ON DELETE CASCADE,
    realm_id TEXT NOT NULL,
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    token_prefix TEXT NOT NULL,
    token_sha256 BYTEA NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'revoked')),
    last_used_at TIMESTAMPTZ NULL,
    revoked_at TIMESTAMPTZ NULL,
    created_by UUID NULL REFERENCES account(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_org_scim_tokens_hash
    ON org_scim_tokens (token_sha256);

CREATE UNIQUE INDEX IF NOT EXISTS idx_org_scim_tokens_single_active
    ON org_scim_tokens (connection_id)
    WHERE status = 'active';

CREATE TABLE IF NOT EXISTS org_identity_links (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    client_app_id UUID NOT NULL REFERENCES client_app(id) ON DELETE RESTRICT,
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    protocol TEXT NOT NULL CHECK (protocol IN ('saml', 'ldap')),
    external_subject TEXT NOT NULL,
    user_id UUID NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    email_at_link TEXT NULL,
    display_name TEXT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT org_identity_links_subject_unique UNIQUE (org_id, protocol, external_subject),
    CONSTRAINT org_identity_links_user_unique UNIQUE (org_id, protocol, user_id)
);

CREATE INDEX IF NOT EXISTS idx_org_identity_links_user
    ON org_identity_links (user_id, org_id);

CREATE TABLE IF NOT EXISTS org_scim_users (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    realm_id TEXT NOT NULL,
    external_id TEXT NULL,
    user_name TEXT NOT NULL,
    directory_email TEXT NULL,
    display_name TEXT NULL,
    active BOOLEAN NOT NULL DEFAULT TRUE,
    deleted_at TIMESTAMPTZ NULL,
    linked_user_id UUID NULL REFERENCES account(id) ON DELETE SET NULL,
    pending_link_conflict BOOLEAN NOT NULL DEFAULT FALSE,
    is_placeholder_account BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_org_scim_users_external_id
    ON org_scim_users (org_id, external_id)
    WHERE external_id IS NOT NULL AND deleted_at IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_org_scim_users_user_name
    ON org_scim_users (org_id, LOWER(user_name))
    WHERE deleted_at IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_org_scim_users_linked_user
    ON org_scim_users (org_id, linked_user_id)
    WHERE linked_user_id IS NOT NULL AND deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS org_scim_groups (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    realm_id TEXT NOT NULL,
    external_id TEXT NULL,
    display_name TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT org_scim_groups_display_name_unique UNIQUE (org_id, display_name)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_org_scim_groups_external_id
    ON org_scim_groups (org_id, external_id)
    WHERE external_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS org_scim_group_members (
    group_id UUID NOT NULL REFERENCES org_scim_groups(id) ON DELETE CASCADE,
    scim_user_id UUID NOT NULL REFERENCES org_scim_users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (group_id, scim_user_id)
);

CREATE INDEX IF NOT EXISTS idx_org_scim_group_members_user
    ON org_scim_group_members (scim_user_id);

CREATE TABLE IF NOT EXISTS org_identity_denials (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    realm_id TEXT NOT NULL,
    user_id UUID NULL REFERENCES account(id) ON DELETE CASCADE,
    external_subject TEXT NULL,
    reason TEXT NOT NULL CHECK (reason IN ('scim_deactivated', 'scim_deleted')),
    denied_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_org_identity_denials_user
    ON org_identity_denials (org_id, user_id)
    WHERE user_id IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_org_identity_denials_subject
    ON org_identity_denials (org_id, external_subject)
    WHERE external_subject IS NOT NULL;

ALTER TABLE org_memberships
    ADD COLUMN IF NOT EXISTS manual_source BOOLEAN NOT NULL DEFAULT TRUE;

ALTER TABLE org_memberships
    ADD COLUMN IF NOT EXISTS scim_source BOOLEAN NOT NULL DEFAULT FALSE;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_constraint
        WHERE conname = 'org_memberships_at_least_one_source'
          AND conrelid = 'org_memberships'::regclass
    ) THEN
        ALTER TABLE org_memberships
            ADD CONSTRAINT org_memberships_at_least_one_source
            CHECK (manual_source OR scim_source);
    END IF;
END
$$;
