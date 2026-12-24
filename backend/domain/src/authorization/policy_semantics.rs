//! Single source of the `resource.action` policy-matching semantics shared by
//! the flat RBAC check path (infra `CachedPermissionChecker`) and the
//! organization authorization layer (tier evaluation and in-org self-hold
//! comparison). Both consumers must read these items so the two surfaces can
//! never drift apart.

/// Actions a `manage` grant conveys on the same resource. Single source of the manage→view/create
/// implication: both the policy-check and listing paths read this constant so they cannot drift.
pub const MANAGE_IMPLIES: &[&str] = &["view", "create"];

/// Whether a granted action covers the requested one: `manage` implies `view`/`create` on the same
/// resource, nothing else implies anything (permissions PRD §4.1).
pub fn action_matches_hierarchy(granted_action: &str, requested_action: &str) -> bool {
    if granted_action == requested_action {
        return true;
    }

    match granted_action {
        "manage" => MANAGE_IMPLIES.contains(&requested_action),
        "view" => false,
        _ => false,
    }
}

/// Single source of the grantor self-hold exemption boundary — every permission-granting surface reads
/// this; resources NOT here are custom (gated on `permissions.manage`). Keep in sync with `rbac_init` seed.
pub fn is_builtin_platform_resource(resource: &str) -> bool {
    matches!(
        resource,
        "realm"
            | "dashboard"
            | "audit"
            | "users"
            | "clients"
            | "roles"
            | "permissions"
            | "policies"
            | "settings"
            | "api_keys"
            | "billing"
            | "points"
            | "orgs"
            | "webhooks"
    )
}

// WHY: the hierarchy and builtin list are published contracts — drift (e.g. `create` implying
// `view`, or a platform resource added/dropped) silently changes flat checks, effective-permission
// listings, org tier evaluation, and the delegated-admin self-hold exemption all at once.
#[cfg(test)]
mod hierarchy_tests {
    use super::{MANAGE_IMPLIES, action_matches_hierarchy, is_builtin_platform_resource};

    #[test]
    fn builtin_platform_resources_are_pinned() {
        for resource in [
            "realm",
            "dashboard",
            "audit",
            "users",
            "clients",
            "roles",
            "permissions",
            "policies",
            "settings",
            "api_keys",
            "billing",
            "points",
            "orgs",
            "webhooks",
        ] {
            assert!(
                is_builtin_platform_resource(resource),
                "seeded platform resource must require grantor self-hold: {resource}"
            );
        }
        for resource in ["reports", "inventory", "documents", "user", "policie"] {
            assert!(
                !is_builtin_platform_resource(resource),
                "custom resource must not be pinned as platform: {resource}"
            );
        }
    }

    #[test]
    fn exact_match_always_grants() {
        for action in ["manage", "view", "create", "delete", "publish"] {
            assert!(action_matches_hierarchy(action, action));
        }
    }

    #[test]
    fn manage_conveys_view_and_create() {
        assert!(action_matches_hierarchy("manage", "view"));
        assert!(action_matches_hierarchy("manage", "create"));
    }

    #[test]
    fn downward_only_no_action_implies_manage() {
        assert!(!action_matches_hierarchy("view", "manage"));
        assert!(!action_matches_hierarchy("create", "manage"));
        assert!(!action_matches_hierarchy("create", "view"));
    }

    #[test]
    fn view_conveys_nothing_beyond_itself() {
        assert!(!action_matches_hierarchy("view", "create"));
        assert!(!action_matches_hierarchy("view", "delete"));
    }

    #[test]
    fn unknown_actions_convey_nothing() {
        assert!(!action_matches_hierarchy("delete", "view"));
        assert!(!action_matches_hierarchy("admin", "manage"));
    }

    #[test]
    fn manage_implies_pinned_to_view_and_create() {
        assert_eq!(MANAGE_IMPLIES, &["view", "create"]);
    }
}
