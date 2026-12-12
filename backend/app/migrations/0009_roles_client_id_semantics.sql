-- Documentation-only migration: pins the semantics of the two client_id
-- columns in the flat RBAC chain. Both are management namespace / provenance,
-- NOT an authorization boundary. Permission evaluation resolves
-- (realm_id, principal_type, principal_id) -> roles -> role_policies and
-- reads neither column, so a granted role is effective realm-wide no matter
-- which client the role definition is grouped under. Client-App scoping
-- lives elsewhere: client_api_keys.client_app_id and
-- organizations.client_app_id.
-- Precedent for in-schema provenance semantics: user_roles.expires_at in 0001.

COMMENT ON COLUMN roles.client_id IS
    'Management namespace only: the client app this role definition is grouped under (admin UI filtering/grouping; builtin roles sit under admin-web-console). NOT an authorization boundary - enforcement never reads this column and a granted role is effective realm-wide. Plain text, not a FK: role creation does not require an existing client app.';

COMMENT ON COLUMN user_roles.client_id IS
    'Pure provenance: the client context the grant was made from (admin console writes admin-web-console; payment grants write NULL). NOT an authorization boundary - role lookups key on (realm_id, principal_type, principal_id) and never read this column.';
