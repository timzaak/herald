pub mod entitlement_mapping_crud_scenarios;

pub mod wechat_entitlement_mapping_create_scenarios;

// US-PW-001
pub mod paywall_m1_config_dimension_scenarios;

// US-PW-002, US-PW-003
pub mod paywall_w1_m2_grant_scenarios;

// US-PW-004
pub mod paywall_m3_anti_repeat_scenarios;

// US-PW-005
pub mod paywall_m4_revoke_sweep_scenarios;

// US-BL-SYNC-001
pub mod provider_product_sync_scenarios;

pub mod webhook_entitlement_scenarios;

// US-PA-003, US-PU-006
pub mod creem_webhook_one_time_scenarios;

// US-PU-006, US-PA-001, US-PA-003
pub mod one_time_fulfillment_scenarios;

pub mod entitlement_subscription_scenarios;

// US-PA-003, US-PU-006
pub mod stripe_webhook_mode_scenarios;

pub mod subscription_points_entitlement_scenarios;

pub mod invoice_admin_scenarios;

pub mod invoice_pdf_scenarios;

pub mod invoice_provider_policy_scenarios;

pub mod invoice_external_sync_scenarios;

pub mod invoice_user_scenarios;

pub mod invoice_overdue_scenarios;

// US-EM-001, US-PU-006, US-PU-007, US-PA-001
pub mod one_time_api_scenarios;

pub mod stripe_webhook_patch_scenarios;

pub mod creem_webhook_patch_scenarios;

// US-BL-CREEM-RETRY
pub mod creem_unprocessed_retry_scenarios;

// US-WC-001, US-WC-002
pub mod webhook_compensation_scenarios;

pub mod webhook_compensation_tombstone_scenarios;

// US-AP-001, US-AP-002
pub mod async_payment_points_strategy_scenarios;

// US-AP-002, US-AP-003, US-AP-004
pub mod async_payment_revocation_scenarios;

pub mod refund_incremental_scenarios;

pub mod payment_attempt_status_guard_scenarios;

pub mod webhook_grant_idempotency_scenarios;

pub mod webhook_signature_rejection_scenarios;

// US-IF-010, US-IF-008
pub mod credit_note_manual_scenarios;

// US-IF-007, US-IF-008
pub mod credit_note_stripe_webhook_scenarios;

// US-IF-008, US-IF-009
pub mod invoice_refund_query_scenarios;

pub mod feature_availability_invoice_eligibility_scenarios;

pub mod feature_availability_points_visibility_scenarios;

pub mod invoice_apply_eligibility_scenarios;

// US-PM-001, US-PM-002
pub mod creem_subscription_renewal_scenarios;

// US-PM-001, US-PM-003
pub mod stripe_subscription_renewal_scenarios;

// US-PM-003
pub mod external_invoice_attribution_scenarios;

// US-IAP-003
pub mod iap_receipt_scenarios;

// US-IAP-004
pub mod apple_webhook_scenarios;

// US-WP-002, US-WP-003, US-WP-004
pub mod wechat_webhook_scenarios;

// US-IAP-002
pub mod iap_entitlement_mapping_create_scenarios;

// US-IAP-006
pub mod iap_reconciliation_scenarios;

// US-PM-004, US-PM-005, US-PM-006, US-PM-002, US-PM-009
pub mod pay_model_fulfillment_scenarios;

// US-PA-001, US-EM-008
pub mod multiple_currency_scenarios;

// US-BS-001, US-BS-002
pub mod billing_statistics_scenarios;

// US-RA-009
pub mod billing_points_permission_scenarios;
