-- 0017_enterprise_identity_center.sql
-- Enterprise Identity Center: managed app policy, static employee groups,
-- app assignments, Realm SAML 2.0 IdP & SP trust, and outbound SCIM 2.0 lifecycle.

-- 1. Extend client_app with managed assignment gate, per-app MFA, and portal login URL
ALTER TABLE client_app
    ADD COLUMN IF NOT EXISTS assignment_required BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS require_mfa BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS login_url TEXT NULL;

-- 2. Static employee groups per Realm (US-EIC-001)
CREATE TABLE IF NOT EXISTS eic_employee_groups (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL REFERENCES realm(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    description TEXT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_eic_employee_groups_realm_name_ci
    ON eic_employee_groups (realm_id, LOWER(BTRIM(name)));

-- 3. Static employee group memberships (US-EIC-001)
CREATE TABLE IF NOT EXISTS eic_employee_group_members (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    group_id UUID NOT NULL REFERENCES eic_employee_groups(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    created_by UUID NULL REFERENCES account(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT eic_employee_group_members_unique UNIQUE (group_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_eic_employee_group_members_realm_user
    ON eic_employee_group_members (realm_id, user_id);

CREATE INDEX IF NOT EXISTS idx_eic_employee_group_members_realm_group
    ON eic_employee_group_members (realm_id, group_id);

-- 4. User / Group -> Client App assignments (US-EIC-001)
CREATE TABLE IF NOT EXISTS eic_app_assignments (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    client_app_id UUID NOT NULL REFERENCES client_app(id) ON DELETE CASCADE,
    principal_type TEXT NOT NULL CHECK (principal_type IN ('user', 'group')),
    user_id UUID NULL REFERENCES account(id) ON DELETE CASCADE,
    group_id UUID NULL REFERENCES eic_employee_groups(id) ON DELETE CASCADE,
    created_by UUID NULL REFERENCES account(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT eic_app_assignments_principal_shape CHECK (
        (principal_type = 'user' AND user_id IS NOT NULL AND group_id IS NULL)
        OR (principal_type = 'group' AND group_id IS NOT NULL AND user_id IS NULL)
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_eic_app_assignments_user_unique
    ON eic_app_assignments (client_app_id, user_id)
    WHERE principal_type = 'user';

CREATE UNIQUE INDEX IF NOT EXISTS idx_eic_app_assignments_group_unique
    ON eic_app_assignments (client_app_id, group_id)
    WHERE principal_type = 'group';

CREATE INDEX IF NOT EXISTS idx_eic_app_assignments_realm_app
    ON eic_app_assignments (realm_id, client_app_id);

CREATE INDEX IF NOT EXISTS idx_eic_app_assignments_realm_user
    ON eic_app_assignments (realm_id, user_id)
    WHERE user_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_eic_app_assignments_realm_group
    ON eic_app_assignments (realm_id, group_id)
    WHERE group_id IS NOT NULL;

-- 5. Realm-scoped SAML 2.0 IdP signing certificates & dual-cert rotation (US-EIC-002)
CREATE TABLE IF NOT EXISTS eic_saml_idp_certificates (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL REFERENCES realm(id) ON DELETE CASCADE,
    key_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'standby', 'previous', 'retired')),
    certificate_pem TEXT NOT NULL,
    fingerprint_sha256 TEXT NOT NULL,
    private_key_ciphertext TEXT NULL,
    subject_dn TEXT NOT NULL,
    not_before TIMESTAMPTZ NOT NULL,
    not_after TIMESTAMPTZ NOT NULL,
    created_by UUID NULL REFERENCES account(id) ON DELETE SET NULL,
    activated_at TIMESTAMPTZ NULL,
    retired_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT eic_saml_idp_cert_active_requires_key CHECK (
        status = 'retired' OR private_key_ciphertext IS NOT NULL
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_eic_saml_idp_cert_one_active
    ON eic_saml_idp_certificates (realm_id)
    WHERE status = 'active';

CREATE UNIQUE INDEX IF NOT EXISTS idx_eic_saml_idp_cert_one_standby
    ON eic_saml_idp_certificates (realm_id)
    WHERE status = 'standby';

CREATE UNIQUE INDEX IF NOT EXISTS idx_eic_saml_idp_cert_one_previous
    ON eic_saml_idp_certificates (realm_id)
    WHERE status = 'previous';

-- 6. Downstream SAML 2.0 Service Provider configuration per Client App (US-EIC-002, US-EIC-006)
CREATE TABLE IF NOT EXISTS eic_saml_sp_apps (
    client_app_id UUID PRIMARY KEY REFERENCES client_app(id) ON DELETE CASCADE,
    realm_id TEXT NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    sp_entity_id TEXT NOT NULL,
    acs_url TEXT NOT NULL,
    sp_signing_certificates_pem JSONB NOT NULL DEFAULT '[]'::jsonb,
    request_email BOOLEAN NOT NULL DEFAULT FALSE,
    request_display_name BOOLEAN NOT NULL DEFAULT FALSE,
    source_metadata_xml TEXT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT eic_saml_sp_apps_realm_entity_unique UNIQUE (realm_id, sp_entity_id)
);

CREATE INDEX IF NOT EXISTS idx_eic_saml_sp_apps_realm
    ON eic_saml_sp_apps (realm_id);

-- 7. Stable random persistent NameID per (realm, client_app, sp_entity_id, user) (US-EIC-006)
CREATE TABLE IF NOT EXISTS eic_saml_subjects (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    client_app_id UUID NOT NULL REFERENCES client_app(id) ON DELETE CASCADE,
    sp_entity_id TEXT NOT NULL,
    user_id UUID NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    persistent_name_id TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT eic_saml_subjects_user_app_unique UNIQUE (client_app_id, sp_entity_id, user_id),
    CONSTRAINT eic_saml_subjects_name_id_unique UNIQUE (client_app_id, persistent_name_id)
);

CREATE INDEX IF NOT EXISTS idx_eic_saml_subjects_realm_user
    ON eic_saml_subjects (realm_id, user_id);

-- 8. Independent SAML attribute disclosure consent memory (US-EIC-006)
CREATE TABLE IF NOT EXISTS eic_saml_disclosure_grants (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    client_app_id UUID NOT NULL REFERENCES client_app(id) ON DELETE CASCADE,
    sp_entity_id TEXT NOT NULL,
    user_id UUID NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    consented_email BOOLEAN NOT NULL DEFAULT FALSE,
    consented_display_name BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT eic_saml_disclosure_grants_unique UNIQUE (client_app_id, sp_entity_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_eic_saml_disclosure_grants_realm_user
    ON eic_saml_disclosure_grants (realm_id, user_id);

-- 9. Short-lived SAML AuthnRequest continuation transactions (DEC-014)
CREATE TABLE IF NOT EXISTS eic_saml_authn_transactions (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    client_app_id UUID NOT NULL REFERENCES client_app(id) ON DELETE CASCADE,
    request_id TEXT NOT NULL,
    sp_entity_id TEXT NOT NULL,
    acs_url TEXT NOT NULL,
    relay_state TEXT NULL,
    sp_config_digest TEXT NOT NULL,
    probe_digest TEXT NULL,
    force_authn BOOLEAN NOT NULL DEFAULT FALSE,
    is_passive BOOLEAN NOT NULL DEFAULT FALSE,
    issue_instant TIMESTAMPTZ NOT NULL,
    status TEXT NOT NULL CHECK (
        status IN ('pending', 'approved', 'denied', 'passive_failed', 'expired')
    ),
    consumed_by_user_id UUID NULL REFERENCES account(id) ON DELETE SET NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_eic_saml_authn_tx_realm_expires
    ON eic_saml_authn_transactions (realm_id, expires_at);

-- 10. Verified SAML AuthnRequest ID replay guard (US-EIC-006, DEC-014)
CREATE TABLE IF NOT EXISTS eic_saml_request_replays (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    client_app_id UUID NOT NULL REFERENCES client_app(id) ON DELETE CASCADE,
    sp_entity_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT eic_saml_request_replays_unique UNIQUE (realm_id, sp_entity_id, request_id)
);

CREATE INDEX IF NOT EXISTS idx_eic_saml_request_replays_expires
    ON eic_saml_request_replays (expires_at);

-- 11. Per-app Outbound SCIM 2.0 configuration (US-EIC-003, DEC-014)
CREATE TABLE IF NOT EXISTS eic_scim_outbound_configs (
    client_app_id UUID PRIMARY KEY REFERENCES client_app(id) ON DELETE CASCADE,
    realm_id TEXT NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT FALSE,
    base_url TEXT NOT NULL,
    bearer_token_ciphertext TEXT NOT NULL,
    credentials_updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_eic_scim_outbound_configs_realm
    ON eic_scim_outbound_configs (realm_id);

-- 12. Authoritative downstream SCIM user link & lifecycle state (US-EIC-003, 004, 007, 008)
CREATE TABLE IF NOT EXISTS eic_scim_user_links (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    client_app_id UUID NOT NULL REFERENCES client_app(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    external_id TEXT NOT NULL,
    remote_user_id TEXT NULL,
    remote_user_name TEXT NULL,
    remote_email TEXT NULL,
    remote_display_name TEXT NULL,
    remote_active BOOLEAN NULL,
    desired_active BOOLEAN NOT NULL DEFAULT TRUE,
    intent_version BIGINT NOT NULL DEFAULT 1,
    link_status TEXT NOT NULL CHECK (
        link_status IN (
            'provisioning',
            'ready',
            'provision_failed',
            'conflict_pending',
            'conflict_cancelled',
            'deactivating',
            'deactivated',
            'deactivate_failed',
            'reactivating',
            'reactivate_failed'
        )
    ),
    conflict_remote_id TEXT NULL,
    conflict_summary_json JSONB NULL,
    downstream_session_note TEXT NOT NULL DEFAULT 'not_applicable' CHECK (
        downstream_session_note IN ('not_applicable', 'unverified_independent_session')
    ),
    last_error_code TEXT NULL,
    last_error_message TEXT NULL,
    last_synced_at TIMESTAMPTZ NULL,
    linked_by UUID NULL REFERENCES account(id) ON DELETE SET NULL,
    linked_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT eic_scim_user_links_user_app_unique UNIQUE (client_app_id, user_id),
    CONSTRAINT eic_scim_user_links_external_id_unique UNIQUE (client_app_id, external_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_eic_scim_user_links_remote_unique
    ON eic_scim_user_links (client_app_id, remote_user_id)
    WHERE remote_user_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_eic_scim_user_links_realm_app_status
    ON eic_scim_user_links (realm_id, client_app_id, link_status);

CREATE INDEX IF NOT EXISTS idx_eic_scim_user_links_realm_user
    ON eic_scim_user_links (realm_id, user_id);

-- 13. Async Outbound SCIM task queue (US-EIC-003, 007, 008, DEC-014)
CREATE TABLE IF NOT EXISTS eic_scim_outbound_tasks (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    client_app_id UUID NOT NULL REFERENCES client_app(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    link_id UUID NOT NULL REFERENCES eic_scim_user_links(id) ON DELETE CASCADE,
    operation TEXT NOT NULL CHECK (
        operation IN ('provision', 'reactivate', 'deactivate', 'confirm_link')
    ),
    intent_version BIGINT NOT NULL,
    status TEXT NOT NULL CHECK (
        status IN (
            'pending',
            'in_progress',
            'succeeded',
            'paused_conflict',
            'failed_permanent',
            'superseded'
        )
    ),
    attempt_count INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 6,
    outcome_unknown BOOLEAN NOT NULL DEFAULT FALSE,
    next_run_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    locked_until TIMESTAMPTZ NULL,
    last_http_status INTEGER NULL,
    last_error_code TEXT NULL,
    last_error_message TEXT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_eic_scim_tasks_one_active_per_link
    ON eic_scim_outbound_tasks (link_id)
    WHERE status IN ('pending', 'in_progress');

CREATE INDEX IF NOT EXISTS idx_eic_scim_tasks_due
    ON eic_scim_outbound_tasks (next_run_at)
    WHERE status = 'pending';

CREATE INDEX IF NOT EXISTS idx_eic_scim_tasks_realm_app
    ON eic_scim_outbound_tasks (realm_id, client_app_id);

-- Preserve individual sources for previews and last-source revocation.
CREATE VIEW eic_assignment_sources AS
SELECT a.realm_id, a.client_app_id, a.user_id, a.id AS assignment_id, a.group_id,
       NULL::text AS group_name, a.created_at AS assigned_at
FROM eic_app_assignments a WHERE a.principal_type='user'
UNION ALL
SELECT a.realm_id, a.client_app_id, m.user_id, a.id, a.group_id, g.name, a.created_at
FROM eic_app_assignments a
JOIN eic_employee_groups g ON g.id=a.group_id AND g.realm_id=a.realm_id
JOIN eic_employee_group_members m ON m.realm_id=a.realm_id AND m.group_id=g.id;
