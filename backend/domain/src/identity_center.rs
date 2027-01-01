//! Shared by the employee portal and all credential issuance paths.
#[derive(Debug, PartialEq, Eq)]
pub enum Access {
    Ready,
    Disabled,
    Unassigned,
    Pending,
    Blocked,
}
impl Access {
    pub fn error_code(&self) -> Option<&'static str> {
        Some(match self {
            Self::Ready => return None,
            Self::Disabled => "EIC_USER_DISABLED",
            Self::Unassigned => "EIC_ASSIGNMENT_REQUIRED",
            Self::Pending => "EIC_PROVISIONING_PENDING",
            Self::Blocked => "EIC_PROVISIONING_BLOCKED",
        })
    }
}

pub struct Eligibility<'a> {
    pub active: bool,
    pub managed: bool,
    pub assigned: bool,
    pub scim: bool,
    pub desired_active: bool,
    pub link_status: Option<&'a str>,
    pub task_status: Option<&'a str>,
    pub outcome_unknown: bool,
}
pub fn evaluate_app_access_eligibility(e: &Eligibility<'_>) -> Access {
    if !e.active {
        return Access::Disabled;
    }
    if e.managed && !e.assigned {
        return Access::Unassigned;
    }
    if !e.scim {
        return Access::Ready;
    }
    if !e.managed || !e.desired_active || e.outcome_unknown {
        return Access::Blocked;
    }
    match (e.link_status, e.task_status) {
        (Some("ready"), Some("succeeded")) => Access::Ready,
        (Some("provisioning" | "reactivating"), Some("pending" | "in_progress")) => Access::Pending,
        _ => Access::Blocked,
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default)]
pub struct OutboundScimConfig {
    pub allow_loopback_in_non_prod: bool,
    pub sweep_interval_secs: u64,
}
impl Default for OutboundScimConfig {
    fn default() -> Self {
        Self {
            allow_loopback_in_non_prod: false,
            sweep_interval_secs: 5,
        }
    }
}

#[test]
fn identity_center_only_confirmed_current_intent_is_ready() {
    let mut e = Eligibility {
        active: true,
        managed: true,
        assigned: true,
        scim: true,
        desired_active: true,
        link_status: Some("ready"),
        task_status: Some("succeeded"),
        outcome_unknown: false,
    };
    assert_eq!(evaluate_app_access_eligibility(&e), Access::Ready);
    e.outcome_unknown = true;
    assert_eq!(evaluate_app_access_eligibility(&e), Access::Blocked);
    e.outcome_unknown = false;
    e.task_status = Some("in_progress");
    assert_eq!(evaluate_app_access_eligibility(&e), Access::Blocked);
    e.link_status = Some("reactivating");
    assert_eq!(evaluate_app_access_eligibility(&e), Access::Pending);
    e.assigned = false;
    assert_eq!(evaluate_app_access_eligibility(&e), Access::Unassigned);
    e.managed = false;
    assert_eq!(evaluate_app_access_eligibility(&e), Access::Blocked);
    e.scim = false;
    assert_eq!(evaluate_app_access_eligibility(&e), Access::Ready);
    e.active = false;
    assert_eq!(evaluate_app_access_eligibility(&e), Access::Disabled);
}
