// Audit log query scenarios
pub mod audit_scenarios;

// Audit event collection scenarios (verify events are recorded for core operations)
pub mod audit_collection_scenarios;

// Tests for self-implemented permission system
pub mod admin_init_scenarios;
pub mod builtin_protection_scenarios;
pub mod change_email_scenarios;
pub mod client_app_scenarios;
// 占位邮箱（*.placeholder）账号补全真实邮箱的免 reauth 绑定路径场景
pub mod placeholder_email_bind_scenarios;
// Custom-Domain config lifecycle scenarios
pub mod custom_domain_config_scenarios;
// Custom-Domain internal Caddy ask endpoint scenarios.
// The public host→realmId resolve endpoint was removed when realm routing
// reverted to always relying on the {realmId} path segment; only the ask
// (Caddy On-Demand TLS authorization) scenarios remain.
pub mod consent_gate_scenarios;
pub mod custom_domain_internal_endpoints_scenarios;
// Delegated sub-admin escalation guards on the RBAC management endpoints
pub mod delegated_admin_escalation_scenarios;
pub mod login_flow_scenarios;
pub mod permission_security_scenarios;
pub mod realm_access_scenarios;
pub mod realm_admin_creation_scenarios;
pub mod realm_isolation_scenarios;
pub mod realm_passkey_config_scenarios;
pub mod realm_totp_config_scenarios;
pub mod realm_white_label_config_scenarios;
pub mod role_definitions_scenarios;
pub mod role_policies_scenarios;
pub mod signup_scenarios;
pub mod user_list_scenarios;
pub mod user_register_test;
pub mod user_roles_scenarios;

// Billing scenarios
pub mod billing;

// Client API scenarios
pub mod client_api_scenarios;

// Dashboard statistics scenarios
pub mod dashboard_stats_scenarios;

// TOTP scenarios
pub mod realm_totp_key_initialization_scenarios;
pub mod user_passkey_scenarios;
pub mod user_totp_scenarios;

// Public config scenarios
pub mod public_config_scenarios;

// Unified OAuth scenarios
pub mod unified_oauth_scenarios;

// Device code authorization scenarios
pub mod device_code_scenarios;

// OAuth PKCE (Authorization Code + PKCE) scenarios
pub mod oauth_pkce_scenarios;

// OAuth consent (session-holder continuation / grant memory) scenarios
pub mod oauth_consent_scenarios;

// OIDC identity layer scenarios (discovery / JWKS / id_token / userinfo /
// signing-key rotation on top of the PKCE flow).
pub mod oidc_scenarios;

// Unified permission hierarchy scenarios
pub mod unified_permission_hierarchy_scenarios;

// Dashboard & Audit permission enforcement scenarios
pub mod dashboard_audit_permission_scenarios;

// Realm manage permission scenarios (realm.manage CRUD + legacy removal)
pub mod realm_manage_permission_scenarios;

// API Keys view/manage permission split scenarios
pub mod api_keys_permission_scenarios;

// Outbound webhook subscription management + delivery scenarios
// (webhook-event-push: US-WEP-001/002/003).
pub mod user_attribute_definition_scenarios;
pub mod user_attribute_mcp_scenarios;
pub mod user_attribute_oidc_claim_scenarios;
pub mod user_attribute_value_scenarios;
pub mod webhook_delivery_scenarios;
pub mod webhook_subscription_scenarios;

// User permissions endpoint hierarchy-expansion scenarios
// (GET /api/user/permissions returns the expanded effective set)
pub mod user_permissions_expansion_scenarios;

// API Key roles CRUD + permission + cache scenarios
pub mod api_key_roles_scenarios;

// External MCP resource scenarios: whitelist, CIMD, aud-bound JWT,
// external refresh family, management face.
pub mod mcp_external_resource_scenarios;

// MCP server end-to-end scenarios (rmcp client transport against /mcp)
pub mod mcp_scenarios;

// Points system scenarios
pub mod points;

// Email config scenarios
pub mod email_config_scenarios;

// Post-signup welcome email switch + reply-to config scenarios
// (welcome-email: US-WE-002).
pub mod welcome_email_scenarios;

// Credit Bucket scenarios
pub mod credit_bucket;

pub mod legal;

pub mod account_self_delete_scenarios;

// Admin user-management write guards: Deleted(3) terminal-state protection
// (no edit/revival of the anonymized tombstone), cross-realm GET 404
// (id-oracle convention), duplicate-email 409 on admin create.
pub mod admin_user_terminal_state_scenarios;

// Kickoff User (session management / forced logout) scenarios, covering
// docs/user-stories/core/realm-admin.md US-RA-020 and US-RA-021.
pub mod user_sessions_scenarios;

// Realm management scenarios
// (realm_config_update_scenarios and realm_delete_scenarios removed)

// Email-OTP login scenarios.
pub mod client_app_turnstile_scenarios;
pub mod email_otp_send_verify_scenarios;
pub mod password_login_phone_identifier_scenarios;
pub mod phone_binding_scenarios;
pub mod realm_email_otp_config_scenarios;
pub mod realm_phone_login_config_scenarios;
pub mod sms_otp_send_verify_scenarios;

// Google One Tap login scenarios.
pub mod google_one_tap_scenarios;

// Apple native login scenarios.
pub mod apple_native_scenarios;

// LDAP enterprise-directory login scenarios (login flow + admin config).
pub mod ldap_login_scenarios;
pub mod realm_ldap_config_scenarios;

// WeChat identity matching (union_id/open_id) and mini-program login local
// branches.
pub mod wechat_matching_scenarios;

#[cfg(test)]
mod registration_guard {
    /// Guard: every scenarios/*.rs file must be declared as a module in the
    /// mod.rs of its own directory. An unregistered file never compiles or
    /// runs, yet still reads like acceptance coverage and drifts from the
    /// current contract (six such dead files were found and removed).
    ///
    /// The walk is recursive: subdirectories (billing/, points/,
    /// credit_bucket/, legal/) are checked the same way — each .rs file
    /// against its own directory's mod.rs, and each subdirectory itself
    /// against its parent's mod.rs. A non-recursive read_dir left the four
    /// subdirectories as blind spots.
    #[test]
    fn every_scenario_file_is_registered() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tests/scenarios");
        let mut unregistered = Vec::new();
        let mut stack = vec![dir.clone()];
        while let Some(current) = stack.pop() {
            let mod_rs_path = current.join("mod.rs");
            let mod_rs = std::fs::read_to_string(&mod_rs_path)
                .unwrap_or_else(|_| panic!("read {}", mod_rs_path.display()));
            for entry in std::fs::read_dir(&current)
                .unwrap_or_else(|_| panic!("read {}", current.display()))
                .flatten()
            {
                let path = entry.path();
                if path.is_dir() {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_string();
                    // Matches both `mod x;` and `pub mod x;` declarations.
                    if !mod_rs.contains(&format!("mod {name};")) {
                        unregistered.push(format!("{name}/ (directory)"));
                    }
                    stack.push(path);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                    let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    if name != "mod" && !mod_rs.contains(&format!("mod {name};")) {
                        unregistered.push(name.to_string());
                    }
                }
            }
        }
        assert!(
            unregistered.is_empty(),
            "scenario files not registered in their mod.rs (register or delete them): {unregistered:?}"
        );
    }
}
