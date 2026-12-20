// User attributes (user-attributes): declarative per-realm attribute
// definitions + per-user values. One flat module (webhook_outbound.rs
// precedent): entities, constants, the reserved-name list, the single
// validation engine, the repository port, and the three-surface service.
//
// The declaration IS the single source of truth (DEC-user-attributes-001):
// every write surface (admin / ext / self) and the definition-save conflict
// check run the same pure 'validate_values' engine, so no surface can drift.
// Values are keyed by attribute NAME with no FK to the definition table —
// deleting a definition keeps stored values hidden until the same name is
// re-declared (DEC-user-attributes-005).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::audit::{
    AuditAction, AuditCategory, AuditContext, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use crate::common::entities::app_errors::CoreError;
use crate::common::entities::generate_uuid_v7;
use crate::user::entities::UserStatus;
use crate::user::ports::UserRepository;

// Size caps guard OIDC token bulk and keep the definition-save conflict
// check bounded.

/// Attribute name shape '^[A-Za-z0-9._-]{1,64}' — the name is the identity
/// of already-stored values and is immutable after creation.
pub const ATTRIBUTE_NAME_MAX_LEN: usize = 64;
pub const ATTRIBUTE_DISPLAY_NAME_MAX: usize = 100;
/// Absolute cap on a declared per-value length limit.
pub const ATTRIBUTE_VALUE_MAX_LENGTH_CAP: usize = 1024;
/// Effective length limit when the declaration carries none.
pub const ATTRIBUTE_VALUE_MAX_LENGTH_DEFAULT: usize = 256;
/// Max elements in one multi-value write.
pub const ATTRIBUTE_MULTI_VALUE_MAX_ITEMS: usize = 20;
/// Max characters of a declared regex pattern.
pub const ATTRIBUTE_REGEX_MAX_LEN: usize = 256;
/// Max conflict samples returned by a rejected definition save.
pub const ATTRIBUTE_CONFLICT_SAMPLES: usize = 5;

/// Reserved attribute names, merged from four groups:
///
/// 1. built-in user field wire names; 2. claims this implementation can
///    actually issue in id_token / userinfo; 3. OIDC Core §5.1 standard and
///    optional claims; 4. JWT registered claims (RFC 7519) plus session
///    management claims that strict clients interpret even though Herald
///    never issues them. Comparison is ASCII case-insensitive ('Email',
///    'SUB' are just as dangerous); attribute names among themselves stay
///    case-sensitive-unique.
pub const RESERVED_ATTRIBUTE_NAMES: &[&str] = &[
    // 1. built-in user fields
    "id",
    "email",
    "username",
    "phone",
    "nickname",
    "status",
    "realm_id",
    "created_at",
    "updated_at",
    // 2. claims Herald itself can issue (OidcIdTokenClaims / OidcUserInfoResponse)
    "iss",
    "sub",
    "aud",
    "exp",
    "iat",
    "nonce",
    "email_verified",
    // 3. OIDC Core §5.1 standard + optional claims
    "auth_time",
    "acr",
    "amr",
    "azp",
    "at_hash",
    "c_hash",
    "name",
    "given_name",
    "family_name",
    "middle_name",
    "preferred_username",
    "profile",
    "picture",
    "website",
    "gender",
    "birthdate",
    "zoneinfo",
    "locale",
    "phone_number",
    "phone_number_verified",
    "address",
    // 4. JWT registered claims + session management claims
    "nbf",
    "jti",
    "sid",
    "session_state",
];

/// ASCII case-insensitive reserved-name check (claim names are
/// case-sensitive on the wire, but near-misses like 'Email' would be read
/// by claim-consuming clients just like 'email').
pub fn is_reserved_attribute_name(name: &str) -> bool {
    RESERVED_ATTRIBUTE_NAMES
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
}

/// Declared value type of an attribute ('valueType' on the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeValueType {
    String,
    Integer,
    Decimal,
}

impl AttributeValueType {
    pub fn as_str(&self) -> &'static str {
        match self {
            AttributeValueType::String => "string",
            AttributeValueType::Integer => "integer",
            AttributeValueType::Decimal => "decimal",
        }
    }

    pub fn try_from_str(value: &str) -> Option<Self> {
        match value {
            "string" => Some(AttributeValueType::String),
            "integer" => Some(AttributeValueType::Integer),
            "decimal" => Some(AttributeValueType::Decimal),
            _ => None,
        }
    }
}

/// One realm-level attribute declaration.
#[derive(Debug, Clone)]
pub struct UserAttributeDefinition {
    pub id: Uuid,
    pub realm_id: String,
    /// Identity of already-stored values; immutable after creation.
    pub name: String,
    pub display_name: String,
    pub value_type: AttributeValueType,
    /// Required means writes must not leave this attribute empty
    /// (DEC-user-attributes-007); users without a value are unconstrained.
    pub required: bool,
    /// Declared per-value length cap; None = server default (256). The
    /// declared value is echoed on the wire as null.
    pub max_length: Option<i32>,
    /// Enum constraint; None = not an enum.
    pub enum_options: Option<Vec<String>>,
    /// Regex constraint (RE2, fully anchored at match time); None = none.
    pub regex: Option<String>,
    pub multi_value: bool,
    pub self_editable: bool,
    /// Only gates the OIDC passive-exposure face (id_token / userinfo);
    /// permission-granted surfaces return every declared attribute
    /// regardless of this flag (DEC-user-attributes-006).
    pub third_party_visible: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Input for updating a definition. The name is NOT part of the patch — it
/// comes from the path and is immutable (renaming = delete + re-declare,
/// values are not migrated).
#[derive(Debug, Clone)]
pub struct DefinitionPatch {
    pub display_name: String,
    pub value_type: AttributeValueType,
    pub required: bool,
    pub max_length: Option<i32>,
    pub enum_options: Option<Vec<String>>,
    pub regex: Option<String>,
    pub multi_value: bool,
    pub self_editable: bool,
    pub third_party_visible: bool,
}

impl DefinitionPatch {
    /// Validation-only projection of the patched rules (conflict check):
    /// ids and timestamps are placeholders — never persisted. 'name' is the
    /// attribute name this patch applies to (immutable identity).
    pub fn draft(&self, name: &str) -> UserAttributeDefinition {
        let now = Utc::now();
        UserAttributeDefinition {
            id: generate_uuid_v7(),
            realm_id: String::new(),
            name: name.to_string(),
            display_name: self.display_name.clone(),
            value_type: self.value_type,
            required: self.required,
            max_length: self.max_length,
            enum_options: self.enum_options.clone(),
            regex: self.regex.clone(),
            multi_value: self.multi_value,
            self_editable: self.self_editable,
            third_party_visible: self.third_party_visible,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Input for creating (or re-declaring) a definition. The repository checks
/// name uniqueness and the stored-value conflict inside the save
/// transaction.
#[derive(Debug, Clone)]
pub struct DefinitionInput {
    pub name: String,
    pub patch: DefinitionPatch,
}

impl DefinitionInput {
    /// Validation-only projection (conflict check).
    pub fn draft(&self) -> UserAttributeDefinition {
        self.patch.draft(&self.name)
    }
}

/// One declared attribute together with the target user's current values —
/// the rendering shape every read surface returns (unset = empty array).
#[derive(Debug, Clone)]
pub struct UserAttributeEntry {
    pub name: String,
    pub display_name: String,
    pub value_type: AttributeValueType,
    pub required: bool,
    pub max_length: Option<i32>,
    pub enum_options: Option<Vec<String>>,
    pub regex: Option<String>,
    pub multi_value: bool,
    pub self_editable: bool,
    pub third_party_visible: bool,
    /// The user's current values; empty = unset.
    pub values: Vec<String>,
}

impl UserAttributeEntry {
    pub fn from_definition(definition: &UserAttributeDefinition, values: Vec<String>) -> Self {
        Self {
            name: definition.name.clone(),
            display_name: definition.display_name.clone(),
            value_type: definition.value_type,
            required: definition.required,
            max_length: definition.max_length,
            enum_options: definition.enum_options.clone(),
            regex: definition.regex.clone(),
            multi_value: definition.multi_value,
            self_editable: definition.self_editable,
            third_party_visible: definition.third_party_visible,
            values,
        }
    }
}

/// One user's stored values for one attribute name (conflict-check shape).
#[derive(Debug, Clone)]
pub struct StoredAttributeValue {
    pub user_id: Uuid,
    pub values: Vec<String>,
}

/// One op of a merge write: (attribute name, Some(values) = set,
/// None = clear). Both the wire union and the repository consume this
/// shape.
pub type ValueWrite = (String, Option<Vec<String>>);

/// One conflict sample of a rejected definition save (capped at
/// ATTRIBUTE_CONFLICT_SAMPLES).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictSample {
    pub user_id: Uuid,
    pub values: Vec<String>,
}

/// Closed 'reason' enumeration of value validation failures — part of the
/// wire contract inside details.errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueValidationReason {
    EmptyValue,
    TooLong,
    NotInEnum,
    RegexMismatch,
    NotInteger,
    NotDecimal,
    MultipleValuesNotAllowed,
    DuplicateValue,
    TooManyValues,
}

impl ValueValidationReason {
    pub fn message(self, cap: Option<usize>) -> String {
        match self {
            ValueValidationReason::EmptyValue => "value must not be empty".to_string(),
            ValueValidationReason::TooLong => format!(
                "value exceeds the maximum length of {}",
                cap.unwrap_or(ATTRIBUTE_VALUE_MAX_LENGTH_DEFAULT)
            ),
            ValueValidationReason::NotInEnum => {
                "value is not one of the declared enum options".to_string()
            }
            ValueValidationReason::RegexMismatch => {
                "value does not match the declared pattern".to_string()
            }
            ValueValidationReason::NotInteger => "value must be an integer".to_string(),
            ValueValidationReason::NotDecimal => "value must be a decimal number".to_string(),
            ValueValidationReason::MultipleValuesNotAllowed => {
                "only a single value is allowed for this attribute".to_string()
            }
            ValueValidationReason::DuplicateValue => "duplicate values are not allowed".to_string(),
            ValueValidationReason::TooManyValues => format!(
                "at most {} values are allowed",
                ATTRIBUTE_MULTI_VALUE_MAX_ITEMS
            ),
        }
    }
}

/// One per-attribute validation failure rendered as
/// '{ attribute, reason, message }' in a 400 'attribute_validation_failed'
/// body.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValueError {
    pub attribute: String,
    pub reason: ValueValidationReason,
    pub message: String,
}

impl ValueError {
    fn new(attribute: &str, reason: ValueValidationReason, cap: Option<usize>) -> Self {
        Self {
            attribute: attribute.to_string(),
            reason,
            message: reason.message(cap),
        }
    }
}

/// Strict decimal literal: '^[+-]?[0-9]+(\.[0-9]+)?$' — integer part
/// mandatory, no exponent / NaN / inf forms. ASCII digit classes only: the
/// RE2 digit class is Unicode-aware while the frontend mirror's JS digit
/// class is ASCII-only, so [0-9] is the only spelling with identical
/// semantics on both ends.
fn decimal_regex() -> &'static regex::Regex {
    static DECIMAL: OnceLock<regex::Regex> = OnceLock::new();
    DECIMAL.get_or_init(|| {
        regex::Regex::new(r"^[+-]?[0-9]+(\.[0-9]+)?$").expect("decimal literal regex compiles")
    })
}

/// Wrap a declared pattern as '^(?:<pattern>)$' for full-string matching —
/// a plain is_match would let 'free' match 'freebie'.
/// Storage keeps the admin's original text.
pub fn anchored_pattern(pattern: &str) -> String {
    format!("^(?:{pattern})$")
}

/// Effective per-value length cap: declared value or the default.
fn effective_max_length(definition: &UserAttributeDefinition) -> usize {
    definition
        .max_length
        .map(|m| m.max(1) as usize)
        .unwrap_or(ATTRIBUTE_VALUE_MAX_LENGTH_DEFAULT)
}

/// Validate one value set against one definition. Pure — no I/O. Order:
/// shape → type → length → enum → regex; errors are
/// aggregated per attribute and reported all at once. The required-clear
/// rejection happens one level up (plan_value_writes) because it needs the
/// write intent, not just the values.
pub fn validate_values(definition: &UserAttributeDefinition, values: &[String]) -> Vec<ValueError> {
    validate_values_with(definition, values, None)
}

/// Batch variant: callers validating many value sets against the same
/// definition (the definition-save conflict scan) compile the anchored
/// regex once and pass it, instead of recompiling per row inside the row
/// lock. `None` compiles lazily (or treats an uncompilable pattern as
/// unconstrained, same as save-time semantics).
pub fn validate_values_with(
    definition: &UserAttributeDefinition,
    values: &[String],
    compiled_regex: Option<&regex::Regex>,
) -> Vec<ValueError> {
    let name = definition.name.as_str();
    let cap = Some(effective_max_length(definition));
    let mut errors = Vec::new();

    // 1. Shape
    if !definition.multi_value && values.len() > 1 {
        errors.push(ValueError::new(
            name,
            ValueValidationReason::MultipleValuesNotAllowed,
            None,
        ));
    }
    if values.iter().any(|v| v.is_empty()) {
        errors.push(ValueError::new(
            name,
            ValueValidationReason::EmptyValue,
            None,
        ));
    }
    let unique: HashSet<&str> = values.iter().map(|v| v.as_str()).collect();
    if unique.len() != values.len() {
        errors.push(ValueError::new(
            name,
            ValueValidationReason::DuplicateValue,
            None,
        ));
    }
    if values.len() > ATTRIBUTE_MULTI_VALUE_MAX_ITEMS {
        errors.push(ValueError::new(
            name,
            ValueValidationReason::TooManyValues,
            None,
        ));
    }

    // 3. Type (integer = strict i64 parse: rejects empty, whitespace,
    // decimals, exponents, NaN/inf and non-ASCII digits; decimal = the
    // anchored literal above).
    match definition.value_type {
        AttributeValueType::Integer => {
            if values.iter().any(|v| v.parse::<i64>().is_err()) {
                errors.push(ValueError::new(
                    name,
                    ValueValidationReason::NotInteger,
                    None,
                ));
            }
        }
        AttributeValueType::Decimal => {
            if values.iter().any(|v| !decimal_regex().is_match(v)) {
                errors.push(ValueError::new(
                    name,
                    ValueValidationReason::NotDecimal,
                    None,
                ));
            }
        }
        AttributeValueType::String => {}
    }

    // 4. Length
    if values
        .iter()
        .any(|v| v.chars().count() > effective_max_length(definition))
    {
        errors.push(ValueError::new(name, ValueValidationReason::TooLong, cap));
    }

    // 5. Enum
    if let Some(options) = &definition.enum_options
        && values.iter().any(|v| !options.contains(v))
    {
        errors.push(ValueError::new(
            name,
            ValueValidationReason::NotInEnum,
            None,
        ));
    }

    // 6. Regex (RE2, fully anchored). A pattern that fails to compile
    // here was already rejected at save time; treat it as unconstrained
    // rather than failing the read.
    if let Some(pattern) = &definition.regex {
        let mismatch = match compiled_regex {
            Some(compiled) => values.iter().any(|v| !compiled.is_match(v)),
            None => match regex::Regex::new(&anchored_pattern(pattern)) {
                Ok(compiled) => values.iter().any(|v| !compiled.is_match(v)),
                Err(_) => false,
            },
        };
        if mismatch {
            errors.push(ValueError::new(
                name,
                ValueValidationReason::RegexMismatch,
                None,
            ));
        }
    }

    errors
}

/// Compile a declared pattern into its anchored RE2 form for
/// [`validate_values_with`] callers that validate many rows against the
/// same definition. `None` = the pattern does not compile (treated as
/// unconstrained — it was already rejected at save time).
pub fn compile_anchored_pattern(pattern: &str) -> Option<regex::Regex> {
    regex::Regex::new(&anchored_pattern(pattern)).ok()
}

/// Attribute-name shape + reserved-name gate (definition create).
pub fn validate_attribute_name(name: &str) -> Result<(), UserAttributeError> {
    let len = name.chars().count();
    if !(1..=ATTRIBUTE_NAME_MAX_LEN).contains(&len)
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(UserAttributeError::InvalidAttributeName(name.to_string()));
    }
    if is_reserved_attribute_name(name) {
        return Err(UserAttributeError::ReservedAttributeName(name.to_string()));
    }
    Ok(())
}

/// Definition-level validity (displayName / maxLength / enumOptions /
/// regex). Name validity is separate (validate_attribute_name).
pub fn validate_definition(
    display_name: &str,
    max_length: Option<i32>,
    enum_options: Option<&Vec<String>>,
    regex: Option<&str>,
) -> Result<(), UserAttributeError> {
    let display_len = display_name.chars().count();
    if !(1..=ATTRIBUTE_DISPLAY_NAME_MAX).contains(&display_len) {
        return Err(UserAttributeError::InvalidDefinition(format!(
            "displayName must be 1-{} characters",
            ATTRIBUTE_DISPLAY_NAME_MAX
        )));
    }
    if let Some(max_len) = max_length
        && !(1..=(ATTRIBUTE_VALUE_MAX_LENGTH_CAP as i32)).contains(&max_len)
    {
        return Err(UserAttributeError::InvalidDefinition(format!(
            "maxLength must be between 1 and {}",
            ATTRIBUTE_VALUE_MAX_LENGTH_CAP
        )));
    }
    if let Some(options) = enum_options {
        if options.is_empty() {
            // An empty list would reject every value (contains is always
            // false) — "not an enum" is expressed as null, never [].
            return Err(UserAttributeError::InvalidDefinition(
                "enumOptions must not be empty; omit it to declare a non-enum attribute"
                    .to_string(),
            ));
        }
        if options.iter().any(|o| o.is_empty()) {
            return Err(UserAttributeError::InvalidDefinition(
                "enum options must be non-empty".to_string(),
            ));
        }
        let unique: HashSet<&str> = options.iter().map(|o| o.as_str()).collect();
        if unique.len() != options.len() {
            return Err(UserAttributeError::InvalidDefinition(
                "enum options must be unique".to_string(),
            ));
        }
    }
    if let Some(pattern) = regex {
        // A blank pattern would anchor to "^(?:)$" — it matches only the
        // empty string, which EmptyValue rejects, making the attribute
        // permanently unwritable. "No regex" is null, not "".
        if pattern.trim().is_empty() {
            return Err(UserAttributeError::InvalidDefinition(
                "regex must not be blank; omit it to declare an unconstrained attribute"
                    .to_string(),
            ));
        }
        if pattern.chars().count() > ATTRIBUTE_REGEX_MAX_LEN {
            return Err(UserAttributeError::InvalidDefinition(format!(
                "regex must be at most {} characters",
                ATTRIBUTE_REGEX_MAX_LEN
            )));
        }
        // Compile at save time: a bad regex never enters the database. The
        // anchored form must compile too — value validation only ever sees
        // the anchored wrapping (anchored_pattern), and treating an
        // anchoring failure as "unconstrained" at match time would silently
        // disable the declared constraint (e.g. a `(?x)` pattern whose
        // trailing `#` comment swallows the wrapper's closing `$`).
        if regex::Regex::new(pattern).is_err()
            || regex::Regex::new(&anchored_pattern(pattern)).is_err()
        {
            return Err(UserAttributeError::InvalidDefinition(
                "regex does not compile".to_string(),
            ));
        }
    }
    Ok(())
}

/// Normalize + validate a merge write against the definitions the
/// repository just loaded (FOR SHARE). Pure. None = clear intent (wire null
/// or empty array); a required attribute rejects clearing with empty_value
/// (DEC-user-attributes-007). Non-required clears pass through as delete
/// ops.
pub fn plan_value_writes(
    definitions: &HashMap<String, UserAttributeDefinition>,
    writes: &[ValueWrite],
) -> Result<Vec<ValueWrite>, UserAttributeError> {
    let mut ops = Vec::with_capacity(writes.len());
    for (name, value) in writes {
        let definition = definitions
            .get(name)
            .ok_or_else(|| UserAttributeError::AttributeUndeclared(name.clone()))?;
        let effective = match value {
            // null / [] → delete intent; required attributes may not clear.
            None => {
                if definition.required {
                    return Err(UserAttributeError::AttributeValidation(vec![
                        ValueError::new(name, ValueValidationReason::EmptyValue, None),
                    ]));
                }
                None
            }
            Some(values) if values.is_empty() => {
                if definition.required {
                    return Err(UserAttributeError::AttributeValidation(vec![
                        ValueError::new(name, ValueValidationReason::EmptyValue, None),
                    ]));
                }
                None
            }
            Some(values) => {
                let errors = validate_values(definition, values);
                if !errors.is_empty() {
                    return Err(UserAttributeError::AttributeValidation(errors));
                }
                Some(values.clone())
            }
        };
        ops.push((name.clone(), effective));
    }
    Ok(ops)
}

/// Domain error of the attribute surfaces. Handlers map this onto the
/// single ErrorResponse envelope: attribute_undeclared
/// and attribute_validation_failed carry details.
#[derive(Debug, thiserror::Error)]
pub enum UserAttributeError {
    #[error(
        "attribute name '{0}' is invalid: use 1-64 characters from letters, digits, '.', '_' and '-'"
    )]
    InvalidAttributeName(String),
    #[error("attribute name '{0}' is reserved by a built-in field or a standard claim")]
    ReservedAttributeName(String),
    #[error("invalid attribute definition: {0}")]
    InvalidDefinition(String),
    #[error("an attribute named '{0}' already exists in this realm")]
    AttributeNameExists(String),
    #[error("stored values conflict with the new validation rules")]
    AttributeConflict {
        attribute: String,
        conflicting_users: i64,
        samples: Vec<ConflictSample>,
    },
    #[error(
        "attribute '{0}' is not declared in this realm; declare it in Realm Settings › User Attributes first"
    )]
    AttributeUndeclared(String),
    #[error("one or more attribute values failed validation")]
    AttributeValidation(Vec<ValueError>),
    #[error("attribute '{attribute}' value must be a string, an array of strings, or null")]
    InvalidValueType { attribute: String },
    #[error("user not found")]
    UserNotFound,
    #[error("user is deleted")]
    UserDeleted,
    #[error("attribute definition not found")]
    DefinitionNotFound,
    #[error("database error: {0}")]
    Database(String),
}

/// The calling face of a read/write. Visibility semantics per surface
/// (DEC-user-attributes-006):
///
/// - Admin / Ext: permission-granted faces — every declared attribute is
///   returned, regardless of thirdPartyVisible.
/// - SelfFace: the user's own face — only selfEditable attributes; unknown
///   and not-self-editable names are indistinguishable (same
///   attribute_undeclared body, no definition-existence oracle).
/// - ThirdParty: the OIDC passive-exposure face — only thirdPartyVisible
///   attributes with values, as flat claims.
///
/// (Self is a Rust keyword, hence SelfFace.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeSurface {
    Admin,
    Ext,
    SelfFace,
    ThirdParty,
}

/// Repository port for user attributes (raw-sqlx Postgres implementation
/// in herald-infra). Definition saves run their stored-value conflict check
/// inside the save transaction after taking the row lock; value writes hold
/// FOR SHARE on the definition rows for the whole merge transaction.
pub trait UserAttributeRepository: Send + Sync {
    /// All valid definitions of the realm, stable creation order.
    fn list_definitions(
        &self,
        realm_id: &str,
    ) -> impl Future<Output = Result<Vec<UserAttributeDefinition>, UserAttributeError>> + Send;

    /// Insert a definition. Name uniqueness AND the stored-value conflict
    /// check (hidden values of a previously deleted same-name definition
    /// included) run inside the transaction.
    fn create_definition(
        &self,
        realm_id: &str,
        input: &DefinitionInput,
    ) -> impl Future<Output = Result<UserAttributeDefinition, UserAttributeError>> + Send;

    /// Update a definition (name immutable, taken from the path). Locks the
    /// row FOR UPDATE first, then conflict-checks, then writes. None = no
    /// definition with that name in this realm.
    fn update_definition(
        &self,
        realm_id: &str,
        name: &str,
        patch: &DefinitionPatch,
    ) -> impl Future<Output = Result<Option<UserAttributeDefinition>, UserAttributeError>> + Send;

    /// Delete a definition row; stored values are untouched (hidden state,
    /// DEC-user-attributes-005). Returns the deleted definition for audit,
    /// or None when it did not exist.
    fn delete_definition(
        &self,
        realm_id: &str,
        name: &str,
    ) -> impl Future<Output = Result<Option<UserAttributeDefinition>, UserAttributeError>> + Send;

    /// One user's stored values, keyed by attribute name.
    fn read_user_values(
        &self,
        realm_id: &str,
        user_id: Uuid,
    ) -> impl Future<Output = Result<HashMap<String, Vec<String>>, UserAttributeError>> + Send;

    /// Single-transaction merge write: FOR SHARE the involved definition
    /// rows (Self face filters to selfEditable, so a not-self-editable name
    /// reads as undeclared), validate via the domain engine, then upsert /
    /// delete per key — all-or-nothing.
    fn merge_write_values(
        &self,
        realm_id: &str,
        user_id: Uuid,
        surface: AttributeSurface,
        writes: &[ValueWrite],
    ) -> impl Future<Output = Result<(), UserAttributeError>> + Send;
}

pub struct UserAttributeService<R, U, A>
where
    R: UserAttributeRepository,
    U: UserRepository,
    A: AuditEventRepository,
{
    repository: std::sync::Arc<R>,
    user_repository: std::sync::Arc<U>,
    audit_repository: std::sync::Arc<A>,
}

impl<R, U, A> UserAttributeService<R, U, A>
where
    R: UserAttributeRepository,
    U: UserRepository,
    A: AuditEventRepository,
{
    pub fn new(
        repository: std::sync::Arc<R>,
        user_repository: std::sync::Arc<U>,
        audit_repository: std::sync::Arc<A>,
    ) -> Self {
        Self {
            repository,
            user_repository,
            audit_repository,
        }
    }

    /// All valid definitions of the realm (creation order).
    pub async fn list_definitions(
        &self,
        realm_id: &str,
    ) -> Result<Vec<UserAttributeDefinition>, UserAttributeError> {
        self.repository.list_definitions(realm_id).await
    }

    /// Create (or re-declare) a definition. Name shape → reserved name →
    /// definition validity → (in-transaction) name uniqueness + stored-value
    /// conflict → insert; audit 'user_attribute_definition.create' best
    /// effort.
    pub async fn save_definition(
        &self,
        realm_id: &str,
        input: DefinitionInput,
        audit: &AuditContext,
    ) -> Result<UserAttributeDefinition, UserAttributeError> {
        validate_attribute_name(&input.name)?;
        validate_definition(
            &input.patch.display_name,
            input.patch.max_length,
            input.patch.enum_options.as_ref(),
            input.patch.regex.as_deref(),
        )?;
        let definition = self.repository.create_definition(realm_id, &input).await?;
        self.record_definition_audit(
            realm_id,
            audit,
            AuditAction::UserAttributeDefinitionCreate,
            &definition,
        )
        .await;
        Ok(definition)
    }

    /// Update a definition (name immutable). Definition validity →
    /// (in-transaction, row locked FOR UPDATE) stored-value conflict →
    /// update; audit 'user_attribute_definition.update' best effort.
    pub async fn update_definition(
        &self,
        realm_id: &str,
        name: &str,
        patch: DefinitionPatch,
        audit: &AuditContext,
    ) -> Result<UserAttributeDefinition, UserAttributeError> {
        validate_definition(
            &patch.display_name,
            patch.max_length,
            patch.enum_options.as_ref(),
            patch.regex.as_deref(),
        )?;
        let definition = self
            .repository
            .update_definition(realm_id, name, &patch)
            .await?
            .ok_or(UserAttributeError::DefinitionNotFound)?;
        self.record_definition_audit(
            realm_id,
            audit,
            AuditAction::UserAttributeDefinitionUpdate,
            &definition,
        )
        .await;
        Ok(definition)
    }

    /// Delete a definition; stored values stay (hidden until re-declared).
    /// Audit 'user_attribute_definition.delete' best effort.
    pub async fn delete_definition(
        &self,
        realm_id: &str,
        name: &str,
        audit: &AuditContext,
    ) -> Result<(), UserAttributeError> {
        let deleted = self
            .repository
            .delete_definition(realm_id, name)
            .await?
            .ok_or(UserAttributeError::DefinitionNotFound)?;
        self.record_definition_audit(
            realm_id,
            audit,
            AuditAction::UserAttributeDefinitionDelete,
            &deleted,
        )
        .await;
        Ok(())
    }

    /// Read a user's attributes for one surface. Admin/Ext enforce the
    /// target-user realm boundary (404 id-oracle, no Deleted read gate —
    /// anonymization already cleared the values); SelfFace/ThirdParty are
    /// session-derived and skip the guard.
    pub async fn read_user_attributes(
        &self,
        realm_id: &str,
        user_id: Uuid,
        surface: AttributeSurface,
    ) -> Result<Vec<UserAttributeEntry>, UserAttributeError> {
        match surface {
            AttributeSurface::Admin | AttributeSurface::Ext => {
                self.require_target_user(realm_id, user_id, false).await?;
            }
            AttributeSurface::SelfFace | AttributeSurface::ThirdParty => {}
        }
        self.entries(realm_id, user_id, surface).await
    }

    /// Merge write for one surface. Guards (Admin/Ext: exists + realm +
    /// not-Deleted) → single-transaction validate+write → audit (names
    /// only, never values) → post-write read.
    pub async fn set_user_attributes(
        &self,
        realm_id: &str,
        user_id: Uuid,
        surface: AttributeSurface,
        writes: Vec<ValueWrite>,
        audit: &AuditContext,
    ) -> Result<Vec<UserAttributeEntry>, UserAttributeError> {
        match surface {
            AttributeSurface::Admin | AttributeSurface::Ext => {
                self.require_target_user(realm_id, user_id, true).await?;
            }
            // The session middleware guarantees a live user; no 404/409 face.
            AttributeSurface::SelfFace => {}
            AttributeSurface::ThirdParty => {
                return Err(UserAttributeError::Database(
                    "third-party surface is read-only".to_string(),
                ));
            }
        }
        // Empty arrays are already the clear intent (same as null) —
        // plan_value_writes (the repository's validation step) is the
        // single owner of that rule.
        if writes.is_empty() {
            return self.entries(realm_id, user_id, surface).await;
        }
        self.repository
            .merge_write_values(realm_id, user_id, surface, &writes)
            .await?;
        let names: Vec<&str> = writes.iter().map(|(name, _)| name.as_str()).collect();
        self.record_value_audit(realm_id, audit, surface, user_id, &names)
            .await;
        self.entries(realm_id, user_id, surface).await
    }

    /// OIDC claim map (ThirdParty face): thirdPartyVisible attributes with
    /// values, single value → string, multi value → array. The same read
    /// feeds id_token and userinfo, so the two faces cannot drift.
    pub async fn third_party_claims(
        &self,
        realm_id: &str,
        user_id: Uuid,
    ) -> Result<BTreeMap<String, serde_json::Value>, UserAttributeError> {
        let entries = self
            .entries(realm_id, user_id, AttributeSurface::ThirdParty)
            .await?;
        let mut claims = BTreeMap::new();
        for entry in entries {
            if entry.values.is_empty() {
                continue;
            }
            let value = if entry.multi_value {
                serde_json::Value::Array(
                    entry
                        .values
                        .iter()
                        .map(|v| serde_json::Value::String(v.clone()))
                        .collect(),
                )
            } else {
                serde_json::Value::String(
                    entry
                        .values
                        .first()
                        .expect("empty entries skipped above")
                        .clone(),
                )
            };
            claims.insert(entry.name, value);
        }
        Ok(claims)
    }

    async fn entries(
        &self,
        realm_id: &str,
        user_id: Uuid,
        surface: AttributeSurface,
    ) -> Result<Vec<UserAttributeEntry>, UserAttributeError> {
        // The definitions and the user's values are independent reads —
        // fetch them concurrently instead of paying two serial DB
        // round-trips on every attribute read (including the OIDC claim
        // path, same pattern as api-oauth's token issuance).
        let (definitions, values) = tokio::try_join!(
            self.repository.list_definitions(realm_id),
            self.repository.read_user_values(realm_id, user_id)
        )?;
        let filtered: Vec<UserAttributeDefinition> = match surface {
            AttributeSurface::SelfFace => definitions
                .into_iter()
                .filter(|d| d.self_editable)
                .collect(),
            AttributeSurface::ThirdParty => definitions
                .into_iter()
                .filter(|d| d.third_party_visible)
                .collect(),
            AttributeSurface::Admin | AttributeSurface::Ext => definitions,
        };
        Ok(filtered
            .into_iter()
            .map(|d| {
                let current = values.get(&d.name).cloned().unwrap_or_default();
                UserAttributeEntry::from_definition(&d, current)
            })
            .collect())
    }

    /// Target-user guard for Admin/Ext faces: unknown and cross-realm ids
    /// are the same 404 (no id-oracle); reject_deleted adds the Deleted
    /// terminal-state 409 for mutations.
    async fn require_target_user(
        &self,
        realm_id: &str,
        user_id: Uuid,
        reject_deleted: bool,
    ) -> Result<(), UserAttributeError> {
        let user = self
            .user_repository
            .get_user_by_id(user_id)
            .await
            .map_err(|e| match e {
                CoreError::NotFound => UserAttributeError::UserNotFound,
                other => UserAttributeError::Database(other.to_string()),
            })?;
        if user.realm_id != realm_id {
            tracing::warn!(
                realm_id = realm_id,
                user_id = %user_id,
                target_realm_id = %user.realm_id,
                "Blocked attribute operation on a user from another realm"
            );
            return Err(UserAttributeError::UserNotFound);
        }
        if reject_deleted && user.status == UserStatus::Deleted {
            return Err(UserAttributeError::UserDeleted);
        }
        Ok(())
    }

    async fn record_definition_audit(
        &self,
        realm_id: &str,
        audit: &AuditContext,
        action: AuditAction,
        definition: &UserAttributeDefinition,
    ) {
        // Switch summary only — definitions carry no user values.
        let details = serde_json::json!({
            "name": definition.name,
            "valueType": definition.value_type.as_str(),
            "required": definition.required,
            "multiValue": definition.multi_value,
            "selfEditable": definition.self_editable,
            "thirdPartyVisible": definition.third_party_visible,
        });
        // Realm-scoped definition lifecycle: target_id follows the Realm
        // audit convention (every other AuditTargetType::Realm event uses
        // the realm id; realm/services.rs), with the attribute name as
        // target_name and in details.
        self.record_audit(
            realm_id,
            audit,
            action,
            AuditCategory::RealmManagement,
            AuditTargetType::Realm,
            realm_id,
            Some(definition.name.clone()),
            details,
        )
        .await;
    }

    async fn record_value_audit(
        &self,
        realm_id: &str,
        audit: &AuditContext,
        surface: AttributeSurface,
        target_user_id: Uuid,
        attribute_names: &[&str],
    ) {
        let action = match surface {
            AttributeSurface::Admin => AuditAction::UserAttributeAdminSet,
            AttributeSurface::Ext => AuditAction::UserAttributeExtSet,
            AttributeSurface::SelfFace | AttributeSurface::ThirdParty => {
                AuditAction::UserAttributeSelfSet
            }
        };
        // Names only — attribute values never enter the audit log (PRD).
        let details = serde_json::json!({
            "attributes": attribute_names,
        });
        self.record_audit(
            realm_id,
            audit,
            action,
            AuditCategory::UserManagement,
            AuditTargetType::User,
            &target_user_id.to_string(),
            None,
            details,
        )
        .await;
    }

    /// Best-effort audit write: a failure warns, it never fails business
    /// (record_user_audit pattern).
    async fn record_audit(
        &self,
        realm_id: &str,
        audit: &AuditContext,
        action: AuditAction,
        category: AuditCategory,
        target_type: AuditTargetType,
        target_id: &str,
        target_name: Option<String>,
        details: serde_json::Value,
    ) {
        let event = NewAuditEvent {
            realm_id: realm_id.to_string(),
            category,
            action,
            actor_id: audit.actor_id.clone(),
            actor_type: audit.actor_type,
            actor_name: audit.actor_name.clone(),
            target_type,
            target_id: target_id.to_string(),
            target_name,
            result: AuditResult::Success,
            details: Some(details),
            ip_address: audit.ip_address.clone(),
            user_agent: audit.user_agent.clone(),
            trace_id: audit.trace_id.clone(),
        };
        if let Err(e) = self.audit_repository.create(event).await {
            tracing::warn!(error = %e, action = ?action, "Failed to record user-attribute audit event");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(
        name: &str,
        value_type: AttributeValueType,
        multi_value: bool,
    ) -> UserAttributeDefinition {
        DefinitionPatch {
            display_name: "Display".to_string(),
            value_type,
            required: false,
            max_length: None,
            enum_options: None,
            regex: None,
            multi_value,
            self_editable: false,
            third_party_visible: false,
        }
        .draft(name)
    }

    fn reasons(errors: &[ValueError]) -> Vec<ValueValidationReason> {
        errors.iter().map(|e| e.reason).collect()
    }

    #[test]
    fn single_value_attribute_rejects_multiple_elements() {
        let d = def("plan", AttributeValueType::String, false);
        let errors = validate_values(&d, &["free".into(), "pro".into()]);
        assert_eq!(
            reasons(&errors),
            vec![ValueValidationReason::MultipleValuesNotAllowed]
        );
    }

    #[test]
    fn empty_string_value_is_rejected() {
        let d = def("plan", AttributeValueType::String, false);
        let errors = validate_values(&d, &["".into()]);
        assert_eq!(reasons(&errors), vec![ValueValidationReason::EmptyValue]);
    }

    #[test]
    fn duplicate_values_are_rejected() {
        let d = def("tags", AttributeValueType::String, true);
        let errors = validate_values(&d, &["a".into(), "a".into()]);
        assert_eq!(
            reasons(&errors),
            vec![ValueValidationReason::DuplicateValue]
        );
    }

    #[test]
    fn multi_value_cap_is_twenty() {
        let d = def("tags", AttributeValueType::String, true);
        let values: Vec<String> = (0..21).map(|i| i.to_string()).collect();
        let errors = validate_values(&d, &values);
        assert_eq!(reasons(&errors), vec![ValueValidationReason::TooManyValues]);
        // exactly 20 is fine
        let values: Vec<String> = (0..20).map(|i| i.to_string()).collect();
        assert!(validate_values(&d, &values).is_empty());
    }

    #[test]
    fn integer_validation_covers_parse_boundaries() {
        let d = def("level", AttributeValueType::Integer, false);
        // valid
        for ok in [
            "0",
            "42",
            "+7",
            "-13",
            "9223372036854775807",
            "-9223372036854775808",
        ] {
            assert!(
                validate_values(&d, &[ok.to_string()]).is_empty(),
                "{ok} should pass"
            );
        }
        // i64 overflow
        let errors = validate_values(&d, &["9223372036854775808".to_string()]);
        assert_eq!(reasons(&errors), vec![ValueValidationReason::NotInteger]);
        // shape violations: decimals, exponents, NaN/inf, whitespace,
        // non-ASCII digits
        for bad in [
            "1.5", ".5", "5.", "1e5", "NaN", "inf", " 42", "42 ", "٤٢", "½",
        ] {
            let errors = validate_values(&d, &[bad.to_string()]);
            assert!(
                reasons(&errors).contains(&ValueValidationReason::NotInteger),
                "{bad:?} should be rejected as not_integer"
            );
        }
    }

    #[test]
    fn decimal_validation_is_a_strict_literal() {
        let d = def("score", AttributeValueType::Decimal, false);
        for ok in ["0", "3.14", "+2.5", "-0.75", "10.0"] {
            assert!(
                validate_values(&d, &[ok.to_string()]).is_empty(),
                "{ok} should pass"
            );
        }
        for bad in [".5", "5.", "1e3", "NaN", "inf", "-.5", "+.", "1.2.3", "٤.٢"] {
            let errors = validate_values(&d, &[bad.to_string()]);
            assert!(
                reasons(&errors).contains(&ValueValidationReason::NotDecimal),
                "{bad:?} should be rejected as not_decimal"
            );
        }
    }

    #[test]
    fn length_uses_the_declared_cap_and_the_default() {
        let mut d = def("note", AttributeValueType::String, false);
        d.max_length = Some(3);
        assert!(validate_values(&d, &["abc".to_string()]).is_empty());
        let errors = validate_values(&d, &["abcd".to_string()]);
        assert_eq!(reasons(&errors), vec![ValueValidationReason::TooLong]);

        // no declaration → default 256 (implicit server-side cap, mirrored
        // nowhere on the client)
        let d = def("note", AttributeValueType::String, false);
        let ok = "x".repeat(256);
        assert!(validate_values(&d, &[ok]).is_empty());
        let bad = "x".repeat(257);
        assert_eq!(
            reasons(&validate_values(&d, &[bad])),
            vec![ValueValidationReason::TooLong]
        );
    }

    #[test]
    fn enum_membership_is_enforced() {
        let mut d = def("plan", AttributeValueType::String, false);
        d.enum_options = Some(vec!["free".to_string(), "pro".to_string()]);
        assert!(validate_values(&d, &["free".to_string()]).is_empty());
        let errors = validate_values(&d, &["enterprise".to_string()]);
        assert_eq!(reasons(&errors), vec![ValueValidationReason::NotInEnum]);
    }

    #[test]
    fn regex_is_fully_anchored() {
        let mut d = def("code", AttributeValueType::String, false);
        d.regex = Some("free|beta".to_string());
        // anchored: "free" must NOT accept "freebie"
        assert!(validate_values(&d, &["free".to_string()]).is_empty());
        assert!(validate_values(&d, &["beta".to_string()]).is_empty());
        let errors = validate_values(&d, &["freebie".to_string()]);
        assert_eq!(reasons(&errors), vec![ValueValidationReason::RegexMismatch]);
    }

    #[test]
    fn all_reasons_are_reported_together() {
        // multi errors aggregate: shape + type
        let mut d = def("bad", AttributeValueType::Integer, true);
        d.enum_options = Some(vec!["1".to_string()]);
        d.regex = Some("1".to_string());
        let errors = validate_values(&d, &["x".to_string(), "x".to_string()]);
        let found = reasons(&errors);
        assert!(found.contains(&ValueValidationReason::DuplicateValue));
        assert!(found.contains(&ValueValidationReason::NotInteger));
    }

    fn write_defs() -> HashMap<String, UserAttributeDefinition> {
        let mut map = HashMap::new();
        let mut required = def("plan", AttributeValueType::String, false);
        required.required = true;
        let tags = def("tags", AttributeValueType::String, true);
        map.insert("plan".to_string(), required);
        map.insert("tags".to_string(), tags);
        map
    }

    #[test]
    fn required_attribute_rejects_clear_intent() {
        let defs = write_defs();
        // null
        let err = plan_value_writes(&defs, &[("plan".into(), None)]).unwrap_err();
        match err {
            UserAttributeError::AttributeValidation(errors) => {
                assert_eq!(reasons(&errors), vec![ValueValidationReason::EmptyValue]);
            }
            other => panic!("unexpected error: {other:?}"),
        }
        // [] is the same clear intent
        let err = plan_value_writes(&defs, &[("plan".into(), Some(vec![]))]).unwrap_err();
        assert!(matches!(err, UserAttributeError::AttributeValidation(_)));
    }

    #[test]
    fn non_required_clear_becomes_a_delete_op() {
        let defs = write_defs();
        let ops = plan_value_writes(&defs, &[("tags".into(), None)]).unwrap();
        assert_eq!(ops, vec![("tags".to_string(), None)]);
    }

    #[test]
    fn undeclared_name_is_rejected_with_the_name() {
        let defs = write_defs();
        let err =
            plan_value_writes(&defs, &[("internal".into(), Some(vec!["x".into()]))]).unwrap_err();
        assert!(matches!(
            err,
            UserAttributeError::AttributeUndeclared(ref n) if n == "internal"
        ));
    }

    #[test]
    fn name_shape_boundaries() {
        assert!(validate_attribute_name("plan").is_ok());
        assert!(validate_attribute_name("ua-demo-plan.v1_beta-2").is_ok());
        // 64 ok / 65 rejected
        assert!(validate_attribute_name(&"a".repeat(64)).is_ok());
        assert!(matches!(
            validate_attribute_name(&"a".repeat(65)),
            Err(UserAttributeError::InvalidAttributeName(_))
        ));
        // charset: space, colon, unicode, slashes rejected
        for bad in ["plan x", "plan:x", "plän", "计划", "plan/x", "plan\\x"] {
            assert!(
                matches!(
                    validate_attribute_name(bad),
                    Err(UserAttributeError::InvalidAttributeName(_))
                ),
                "{bad:?} should be shape-invalid"
            );
        }
        // empty
        assert!(matches!(
            validate_attribute_name(""),
            Err(UserAttributeError::InvalidAttributeName(_))
        ));
    }

    #[test]
    fn reserved_names_are_rejected_case_insensitively() {
        for name in RESERVED_ATTRIBUTE_NAMES {
            assert!(
                matches!(
                    validate_attribute_name(name),
                    Err(UserAttributeError::ReservedAttributeName(_))
                ),
                "{name} must be reserved"
            );
        }
        // case variants are equally dangerous
        for variant in ["Email", "SUB", "iss", "Nbf", "EMAIL_VERIFIED", "Address"] {
            assert!(
                matches!(
                    validate_attribute_name(variant),
                    Err(UserAttributeError::ReservedAttributeName(_))
                ),
                "{variant} must be reserved (case-insensitive)"
            );
        }
        // near-misses that are NOT reserved stay usable
        for ok in ["plan", "email2", "sub_type", "nickname_v2"] {
            assert!(validate_attribute_name(ok).is_ok(), "{ok} must be allowed");
        }
    }

    #[test]
    fn definition_boundaries() {
        // displayName 100 ok / 101 rejected / empty rejected
        assert!(validate_definition(&"x".repeat(100), None, None, None).is_ok());
        assert!(matches!(
            validate_definition(&"x".repeat(101), None, None, None),
            Err(UserAttributeError::InvalidDefinition(_))
        ));
        assert!(matches!(
            validate_definition("", None, None, None),
            Err(UserAttributeError::InvalidDefinition(_))
        ));
        // maxLength 1 / 1024 ok; 0 / 1025 / negative rejected
        for ok in [Some(1), Some(1024)] {
            assert!(validate_definition("d", ok, None, None).is_ok());
        }
        for bad in [Some(0), Some(1025), Some(-1)] {
            assert!(matches!(
                validate_definition("d", bad, None, None),
                Err(UserAttributeError::InvalidDefinition(_))
            ));
        }
        // enum: empty list / empty option / duplicates rejected — an empty
        // list would reject every value ("not an enum" is null, never [])
        assert!(matches!(
            validate_definition("d", None, Some(&vec![]), None),
            Err(UserAttributeError::InvalidDefinition(_))
        ));
        assert!(matches!(
            validate_definition("d", None, Some(&vec!["".into()]), None),
            Err(UserAttributeError::InvalidDefinition(_))
        ));
        assert!(matches!(
            validate_definition("d", None, Some(&vec!["a".into(), "a".into()]), None),
            Err(UserAttributeError::InvalidDefinition(_))
        ));
        assert!(validate_definition("d", None, Some(&vec!["a".into(), "b".into()]), None).is_ok());
        // regex: 256 ok / 257 rejected / bad pattern rejected at save time;
        // a blank pattern anchors to "^(?:)$" (matches only the empty
        // string, which EmptyValue rejects) — permanently unwritable
        assert!(validate_definition("d", None, None, Some(&"a".repeat(256))).is_ok());
        assert!(matches!(
            validate_definition("d", None, None, Some(&"a".repeat(257))),
            Err(UserAttributeError::InvalidDefinition(_))
        ));
        assert!(matches!(
            validate_definition("d", None, None, Some("(unclosed")),
            Err(UserAttributeError::InvalidDefinition(_))
        ));
        assert!(matches!(
            validate_definition("d", None, None, Some("")),
            Err(UserAttributeError::InvalidDefinition(_))
        ));
        assert!(matches!(
            validate_definition("d", None, None, Some("   ")),
            Err(UserAttributeError::InvalidDefinition(_))
        ));
    }

    #[test]
    fn anchored_pattern_wraps_for_full_match() {
        assert_eq!(anchored_pattern("abc"), "^(?:abc)$");
        assert_eq!(anchored_pattern("a|b"), "^(?:a|b)$");
    }
}
