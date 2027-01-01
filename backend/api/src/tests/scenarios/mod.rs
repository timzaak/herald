pub mod admin_init_scenarios;
pub mod api_keys_permission_scenarios;
pub mod audit_collection_scenarios;
pub mod audit_scenarios;
pub mod billing;
pub mod builtin_protection_scenarios;
pub mod change_email_scenarios;
pub mod client_api_scenarios;
pub mod client_app_scenarios;
pub mod consent_gate_scenarios;
pub mod custom_domain_config_scenarios;
pub mod custom_domain_internal_endpoints_scenarios;
pub mod dashboard_audit_permission_scenarios;
pub mod dashboard_stats_scenarios;
pub mod delegated_admin_escalation_scenarios;
pub mod device_code_scenarios;
pub mod enterprise_identity_admin_scenarios;
pub mod locale_update_scenarios;
pub mod login_flow_scenarios;
pub mod oauth_consent_scenarios;
pub mod oauth_pkce_scenarios;
pub mod oidc_scenarios;
pub mod org_ldap_scenarios;
pub mod permission_security_scenarios;
pub mod placeholder_email_bind_scenarios;
pub mod public_config_scenarios;
pub mod realm_access_scenarios;
pub mod realm_admin_creation_scenarios;
pub mod realm_deletion_scenarios;
pub mod realm_isolation_scenarios;
pub mod realm_manage_permission_scenarios;
pub mod realm_passkey_config_scenarios;
pub mod realm_totp_config_scenarios;
pub mod realm_totp_key_cutover_scenarios;
pub mod realm_totp_key_initialization_scenarios;
pub mod realm_white_label_config_scenarios;
pub mod role_definitions_scenarios;
pub mod role_policies_scenarios;
pub mod saml_sso_scenarios;
pub mod scim_provisioning_scenarios;
pub mod signup_scenarios;
pub mod unified_oauth_scenarios;
pub mod unified_permission_hierarchy_scenarios;
pub mod user_list_scenarios;
pub mod user_passkey_scenarios;
pub mod user_register_test;
pub mod user_roles_scenarios;
pub mod user_totp_scenarios;
// US-WEP-001/002/003
pub mod api_key_roles_scenarios;
pub mod email_config_scenarios;
pub mod email_template_admin_scenarios;
pub mod mcp_external_resource_scenarios;
pub mod mcp_scenarios;
pub mod points;
pub mod user_attribute_definition_scenarios;
pub mod user_attribute_mcp_scenarios;
pub mod user_attribute_oidc_claim_scenarios;
pub mod user_attribute_value_scenarios;
pub mod user_permissions_expansion_scenarios;
pub mod webhook_delivery_scenarios;
pub mod webhook_subscription_scenarios;
// US-WE-002
pub mod account_self_delete_scenarios;
pub mod admin_user_terminal_state_scenarios;
pub mod credit_bucket;
pub mod legal;
pub mod welcome_email_scenarios;
// US-RA-020, US-RA-021
pub mod apple_native_scenarios;
pub mod client_app_phone_policy_sso_scenarios;
pub mod client_app_turnstile_scenarios;
pub mod email_otp_send_verify_scenarios;
pub mod google_one_tap_scenarios;
pub mod ldap_login_scenarios;
pub mod password_login_phone_identifier_scenarios;
pub mod phone_binding_scenarios;
pub mod realm_email_otp_config_scenarios;
pub mod realm_ldap_config_scenarios;
pub mod realm_phone_login_config_scenarios;
pub mod sms_otp_send_verify_scenarios;
pub mod sms_routing_i18n_scenarios;
pub mod support_phone_security_scenarios;
pub mod user_sessions_scenarios;
pub mod wechat_matching_scenarios;

#[cfg(test)]
mod registration_guard {
    /// Guard: every scenarios/*.rs file (recursively) must be declared as a
    /// module in its own directory's mod.rs — an unregistered file never
    /// compiles or runs, yet reads like acceptance coverage.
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
mod identity_center_assignment_scenarios;
mod identity_center_saml_idp_scenarios;
mod identity_center_scim_lifecycle_scenarios;
