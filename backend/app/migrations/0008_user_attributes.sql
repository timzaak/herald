-- user-attributes: declarative per-realm attribute definitions + values.
-- Values are keyed by attribute NAME with no FK to the definition, so
-- deleting a definition keeps stored values hidden until the same name is
-- re-declared (DEC-user-attributes-005).
CREATE TABLE user_attribute_definition (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    name TEXT NOT NULL,
    display_name TEXT NOT NULL,
    value_type TEXT NOT NULL,
    required BOOLEAN NOT NULL DEFAULT FALSE,
    max_length INTEGER,
    enum_options TEXT[],
    regex TEXT,
    multi_value BOOLEAN NOT NULL DEFAULT FALSE,
    self_editable BOOLEAN NOT NULL DEFAULT FALSE,
    third_party_visible BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_user_attribute_definition_realm_name UNIQUE (realm_id, name),
    CONSTRAINT chk_user_attribute_definition_value_type
        CHECK (value_type IN ('string', 'integer', 'decimal')),
    CONSTRAINT chk_user_attribute_definition_max_length
        CHECK (max_length IS NULL OR max_length >= 1)
);

CREATE TABLE user_attribute_value (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    realm_id TEXT NOT NULL,
    user_id UUID NOT NULL,
    attribute_name TEXT NOT NULL,
    values TEXT[] NOT NULL DEFAULT '{}'::TEXT[],
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_user_attribute_value UNIQUE (realm_id, user_id, attribute_name)
);

-- Conflict check on definition save scans all stored values for one name.
CREATE INDEX idx_user_attribute_value_realm_attribute
    ON user_attribute_value(realm_id, attribute_name);

-- Physical user deletion clears values by user_id alone (no realm in
-- scope there); keep it on an index like every other user_id-keyed
-- cleanup (user_roles, provider, totp — 0001 convention).
CREATE INDEX idx_user_attribute_value_user
    ON user_attribute_value(user_id);
