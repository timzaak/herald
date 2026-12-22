-- external_mcp_resource: realm-scoped whitelist of trusted external MCP
-- server resource URIs. authorize/token accept a resource parameter only
-- when it exactly matches an enabled row here (or the realm's own implicit
-- canonical MCP resource, which is NOT stored). scopes is the maximal scope
-- set an authorization may request for this resource; every external
-- authorization must request at least one scope, so an empty list authorizes
-- nothing (an unusable placeholder until a scope is registered). generation
-- mirrors client_app's
-- mcp_token_generation semantics: bumped by the atomic disable UPDATE, never
-- by re-enable, so families issued before a disable can never refresh again
-- after re-enable (US-MSA-002 scenario 2).

CREATE TABLE external_mcp_resource (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    realm_id text NOT NULL,
    resource_uri text NOT NULL,
    display_name text NOT NULL,
    scopes jsonb NOT NULL DEFAULT '[]'::jsonb,
    enabled boolean NOT NULL DEFAULT TRUE,
    generation bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT NOW(),
    updated_at timestamptz NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_external_mcp_resource_realm_uri UNIQUE (realm_id, resource_uri),
    CONSTRAINT chk_external_mcp_resource_scopes_array
        CHECK (jsonb_typeof(scopes) = 'array'),
    CONSTRAINT chk_external_mcp_resource_display_name
        CHECK (length(display_name) > 0 AND length(display_name) <= 100)
);
CREATE INDEX idx_external_mcp_resource_realm_enabled
    ON external_mcp_resource(realm_id, enabled);

-- Per-user memory of external-resource authorizations, keyed by
-- (user, client_id string, resource) — client_id is the CIMD https identity
-- or a registered ClientApp client_id; NO FK to client_app because CIMD
-- clients have no local row (and no stub rows are planted). granted_scopes
-- grows monotonically (old UNION new) at token exchange; a request is silent
-- only when its scope set is a subset. Rows of deleted/disabled entries are
-- kept: authorize can no longer seed state for such resources, so stale
-- rows are unreachable, and history survives re-registration.
CREATE TABLE external_resource_grant (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    realm_id text NOT NULL,
    user_id uuid NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    client_id text NOT NULL,
    resource_uri text NOT NULL,
    granted_scopes jsonb NOT NULL DEFAULT '[]'::jsonb,
    granted_at timestamptz NOT NULL DEFAULT NOW(),
    updated_at timestamptz NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_external_resource_grant UNIQUE (user_id, client_id, resource_uri),
    CONSTRAINT chk_external_resource_grant_scopes_array
        CHECK (jsonb_typeof(granted_scopes) = 'array')
);
CREATE INDEX idx_external_resource_grant_realm_user
    ON external_resource_grant(realm_id, user_id);

COMMENT ON TABLE external_mcp_resource IS 'Realm-level whitelist of external MCP server resources; authorize/token only issue for enabled rows or the implicit own canonical resource';
COMMENT ON COLUMN external_mcp_resource.resource_uri IS 'Exact-match https resource URI (RFC 8707 audience); no wildcard/prefix matching';
COMMENT ON COLUMN external_mcp_resource.scopes IS 'Maximal scope tokens authorizable for this resource (jsonb string array; default empty = authorizes nothing — external authorizations must request at least one scope)';
COMMENT ON COLUMN external_mcp_resource.generation IS 'Bumped on every enabled->false transition (atomic UPDATE), never on re-enable; stale vs family record = family dead';
COMMENT ON TABLE external_resource_grant IS 'Per-user consent memory with resource+scope dimensions for external-resource and CIMD own-resource flows; user_client_grant stays untouched for registered-client browser/own flows';
