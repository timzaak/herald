#![allow(dead_code)]

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use hex;
use hmac::{Hmac, KeyInit, Mac};
use serde_json::json;
use sha2::Sha256;
use tower::ServiceExt;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

pub fn build_creem_checkout_completed_with_herald_metadata(
    event_id: &str,
    entitlement_key: &str,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Uuid,
) -> serde_json::Value {
    json!({
        "id": event_id,
        "eventType": "checkout.completed",
        "object": {
            "id": format!("checkout_{}", event_id),
            "status": "completed",
            "product": {
                "id": format!("prod_creem_{}", entitlement_key),
            },
            "metadata": {
                "herald_entitlement_key": entitlement_key,
                "herald_realm_id": realm_id,
                "herald_user_id": user_id.to_string(),
                "herald_client_app_id": client_app_id.to_string(),
                "clientAppId": client_app_id.to_string(),
            }
        }
    })
}

pub fn build_creem_checkout_completed_without_entitlement_key(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Uuid,
) -> serde_json::Value {
    json!({
        "id": event_id,
        "eventType": "checkout.completed",
        "object": {
            "id": format!("checkout_{}", event_id),
            "status": "completed",
            "product": {
                "id": format!("prod_creem_fallback_{}", event_id),
            },
            "metadata": {
                "herald_realm_id": realm_id,
                "herald_user_id": user_id.to_string(),
                "herald_client_app_id": client_app_id.to_string(),
                "clientAppId": client_app_id.to_string(),
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub fn build_creem_subscription_paid_with_herald_metadata(
    event_id: &str,
    entitlement_key: &str,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Option<Uuid>,
    external_subscription_id: &str,
    external_product_id: &str,
    is_renewal: bool,
) -> serde_json::Value {
    // `normalize_creem_period` requires BOTH period bounds (start < end) or
    // the grant is skipped with `reason="period_uniquely_unresolvable"`.
    let period_start = chrono::Utc::now();
    let period_end = period_start + chrono::Duration::days(30);
    let mut metadata = json!({
        "herald_entitlement_key": entitlement_key,
        "herald_realm_id": realm_id,
        "herald_user_id": user_id.to_string(),
    });
    if let Some(caid) = client_app_id {
        metadata["herald_client_app_id"] = json!(caid.to_string());
        metadata["clientAppId"] = json!(caid.to_string());
    }

    json!({
        "id": event_id,
        "eventType": "subscription.paid",
        "data": {
            "object": {
                "subscriptionId": external_subscription_id,
                "productId": external_product_id,
                "userId": user_id.to_string(),
                "isRenewal": is_renewal,
                "currentPeriodStart": period_start.to_rfc3339(),
                "currentPeriodEnd": period_end.to_rfc3339(),
                "status": "active",
                "cancelAtPeriodEnd": false,
                "metadata": metadata,
            }
        },
        "herald_entitlement_key": entitlement_key,
    })
}

/// `last_transaction_id = None` exercises the `current_period_start` fallback;
/// `amount` is in smallest currency units, `0` exercises the zero-yuan skip.
#[allow(clippy::too_many_arguments)]
pub fn build_creem_subscription_paid_renewal_with_invoice(
    event_id: &str,
    entitlement_key: &str,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Option<Uuid>,
    external_subscription_id: &str,
    external_product_id: &str,
    last_transaction_id: Option<&str>,
    amount: Option<i64>,
    currency: Option<&str>,
) -> serde_json::Value {
    // Both period bounds required — see
    // `build_creem_subscription_paid_with_herald_metadata`.
    let period_start = chrono::Utc::now();
    let period_end = period_start + chrono::Duration::days(30);
    let mut metadata = json!({
        "herald_entitlement_key": entitlement_key,
        "herald_realm_id": realm_id,
        "herald_user_id": user_id.to_string(),
    });
    if let Some(caid) = client_app_id {
        metadata["herald_client_app_id"] = json!(caid.to_string());
        metadata["clientAppId"] = json!(caid.to_string());
    }

    let mut object = json!({
        "subscriptionId": external_subscription_id,
        "productId": external_product_id,
        "userId": user_id.to_string(),
        "isRenewal": true,
        "currentPeriodStart": period_start.to_rfc3339(),
        "currentPeriodEnd": period_end.to_rfc3339(),
        "status": "active",
        "cancelAtPeriodEnd": false,
        "metadata": metadata,
    });
    if let Some(tx) = last_transaction_id {
        object["last_transaction_id"] = json!(tx);
    }
    if let Some(amt) = amount {
        object["amount"] = json!(amt);
    }
    if let Some(cur) = currency {
        object["currency"] = json!(cur);
    }

    json!({
        "id": event_id,
        "eventType": "subscription.paid",
        "data": {
            "object": object,
        },
        "herald_entitlement_key": entitlement_key,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn build_creem_subscription_paid_without_entitlement_key(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Option<Uuid>,
    external_subscription_id: &str,
    external_product_id: &str,
    is_renewal: bool,
) -> serde_json::Value {
    // Both period bounds required — see
    // `build_creem_subscription_paid_with_herald_metadata`.
    let period_start = chrono::Utc::now();
    let period_end = period_start + chrono::Duration::days(30);
    let mut metadata = json!({
        "herald_realm_id": realm_id,
        "herald_user_id": user_id.to_string(),
    });
    if let Some(caid) = client_app_id {
        metadata["herald_client_app_id"] = json!(caid.to_string());
        metadata["clientAppId"] = json!(caid.to_string());
    }

    json!({
        "id": event_id,
        "eventType": "subscription.paid",
        "data": {
            "object": {
                "subscriptionId": external_subscription_id,
                "productId": external_product_id,
                "userId": user_id.to_string(),
                "isRenewal": is_renewal,
                "currentPeriodStart": period_start.to_rfc3339(),
                "currentPeriodEnd": period_end.to_rfc3339(),
                "status": "active",
                "cancelAtPeriodEnd": false,
                "metadata": metadata,
            }
        },
    })
}

#[allow(clippy::too_many_arguments)]
pub fn build_creem_subscription_canceled_with_entitlement(
    event_id: &str,
    entitlement_key: &str,
    realm_id: &str,
    user_id: Uuid,
    external_subscription_id: &str,
    external_product_id: &str,
    cancel_at_period_end: bool,
) -> serde_json::Value {
    let period_end = chrono::Utc::now() + chrono::Duration::days(30);
    json!({
        "id": event_id,
        "eventType": "subscription.canceled",
        "data": {
            "object": {
                "subscriptionId": external_subscription_id,
                "productId": external_product_id,
                "userId": user_id.to_string(),
                "cancelAtPeriodEnd": cancel_at_period_end,
                "currentPeriodEnd": period_end.to_rfc3339(),
                "status": if cancel_at_period_end { "active" } else { "canceled" },
            }
        },
        "herald_entitlement_key": entitlement_key,
        "metadata": {
            "herald_entitlement_key": entitlement_key,
            "herald_realm_id": realm_id,
            "herald_user_id": user_id.to_string(),
        },
    })
}

pub fn build_creem_checkout_missing_realm_id(
    event_id: &str,
    entitlement_key: &str,
    user_id: Uuid,
    client_app_id: Uuid,
) -> serde_json::Value {
    json!({
        "id": event_id,
        "eventType": "checkout.completed",
        "object": {
            "id": format!("checkout_{}", event_id),
            "status": "completed",
            "product": {
                "id": format!("prod_creem_{}", entitlement_key),
            },
            "metadata": {
                "herald_entitlement_key": entitlement_key,
                "herald_user_id": user_id.to_string(),
                "herald_client_app_id": client_app_id.to_string(),
                "clientAppId": client_app_id.to_string(),
            }
        }
    })
}

pub fn build_creem_checkout_empty_entitlement_key(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Uuid,
) -> serde_json::Value {
    json!({
        "id": event_id,
        "eventType": "checkout.completed",
        "object": {
            "id": format!("checkout_{}", event_id),
            "status": "completed",
            "product": {
                "id": format!("prod_creem_empty_{}", event_id),
            },
            "metadata": {
                "herald_entitlement_key": "",
                "herald_realm_id": realm_id,
                "herald_user_id": user_id.to_string(),
                "herald_client_app_id": client_app_id.to_string(),
                "clientAppId": client_app_id.to_string(),
            }
        }
    })
}

pub fn build_creem_checkout_invalid_entitlement_key(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Uuid,
    invalid_key: &str,
) -> serde_json::Value {
    json!({
        "id": event_id,
        "eventType": "checkout.completed",
        "object": {
            "id": format!("checkout_{}", event_id),
            "status": "completed",
            "product": {
                "id": format!("prod_creem_invalid_{}", event_id),
            },
            "metadata": {
                "herald_entitlement_key": invalid_key,
                "herald_realm_id": realm_id,
                "herald_user_id": user_id.to_string(),
                "herald_client_app_id": client_app_id.to_string(),
                "clientAppId": client_app_id.to_string(),
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub fn build_stripe_checkout_completed_with_herald_metadata(
    event_id: &str,
    entitlement_key: &str,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Uuid,
) -> serde_json::Value {
    json!({
        "id": event_id,
        "object": "event",
        "type": "checkout.session.completed",
        "api_version": "2020-08-27",
        "created": chrono::Utc::now().timestamp(),
        "data": {
            "object": {
                "id": format!("cs_test_{}", Uuid::now_v7()),
                "object": "checkout.session",
                "status": "complete",
                "payment_status": "paid",
                "customer": format!("cus_test_{}", Uuid::now_v7()),
                "subscription": format!("sub_test_{}", event_id),
                "payment_intent": format!("pi_test_{}", Uuid::now_v7()),
                "metadata": {
                    "herald_entitlement_key": entitlement_key,
                    "herald_realm_id": realm_id,
                    "herald_user_id": user_id.to_string(),
                    "herald_client_app_id": client_app_id.to_string(),
                    "clientAppId": client_app_id.to_string(),
                    "userId": user_id.to_string(),
                },
                "display_items": [{
                    "price": {
                        "product": format!("prod_stripe_{}", entitlement_key)
                    }
                }]
            }
        }
    })
}

pub fn build_stripe_checkout_completed_without_entitlement_key(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Uuid,
) -> serde_json::Value {
    json!({
        "id": event_id,
        "object": "event",
        "type": "checkout.session.completed",
        "api_version": "2020-08-27",
        "created": chrono::Utc::now().timestamp(),
        "data": {
            "object": {
                "id": format!("cs_test_{}", Uuid::now_v7()),
                "object": "checkout.session",
                "status": "complete",
                "payment_status": "paid",
                "customer": format!("cus_test_{}", Uuid::now_v7()),
                "subscription": format!("sub_test_{}", event_id),
                "payment_intent": format!("pi_test_{}", Uuid::now_v7()),
                "metadata": {
                    "herald_realm_id": realm_id,
                    "herald_user_id": user_id.to_string(),
                    "herald_client_app_id": client_app_id.to_string(),
                    "clientAppId": client_app_id.to_string(),
                    "userId": user_id.to_string(),
                },
                "display_items": [{
                    "price": {
                        "product": format!("prod_stripe_fallback_{}", event_id)
                    }
                }]
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub fn build_stripe_subscription_updated_with_entitlement(
    event_id: &str,
    stripe_subscription_id: &str,
    realm_id: &str,
    user_id: Uuid,
    previous_entitlement_key: &str,
    current_entitlement_key: &str,
    external_product_id: &str,
) -> serde_json::Value {
    let period_end = (chrono::Utc::now() + chrono::Duration::days(30)).timestamp();
    json!({
        "id": event_id,
        "object": "event",
        "type": "customer.subscription.updated",
        "api_version": "2020-08-27",
        "created": chrono::Utc::now().timestamp(),
        "data": {
            "object": {
                "id": stripe_subscription_id,
                "object": "subscription",
                "status": "active",
                "current_period_end": period_end,
                "items": {
                    "data": [{
                        "price": {
                            "product": external_product_id,
                            "metadata": {
                                "herald_entitlement_key": current_entitlement_key,
                            }
                        }
                    }]
                },
                "metadata": {
                    "herald_realm_id": realm_id,
                    "herald_user_id": user_id.to_string(),
                    "userId": user_id.to_string(),
                }
            },
            "previous_attributes": {
                "items": {
                    "data": [{
                        "price": {
                            "product": external_product_id,
                            "metadata": {
                                "herald_entitlement_key": previous_entitlement_key,
                            }
                        }
                    }]
                }
            }
        }
    })
}

pub fn build_stripe_subscription_deleted_with_entitlement(
    event_id: &str,
    stripe_subscription_id: &str,
    realm_id: &str,
    user_id: Uuid,
    entitlement_key: &str,
) -> serde_json::Value {
    let period_end = (chrono::Utc::now() + chrono::Duration::days(30)).timestamp();
    json!({
        "id": event_id,
        "object": "event",
        "type": "customer.subscription.deleted",
        "api_version": "2020-08-27",
        "created": chrono::Utc::now().timestamp(),
        "data": {
            "object": {
                "id": stripe_subscription_id,
                "object": "subscription",
                "status": "canceled",
                "cancel_at_period_end": false,
                "current_period_end": period_end,
                "metadata": {
                    "herald_realm_id": realm_id,
                    "herald_user_id": user_id.to_string(),
                    "herald_entitlement_key": entitlement_key,
                    "userId": user_id.to_string(),
                }
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub fn build_stripe_invoice_with_herald_metadata(
    event_id: &str,
    stripe_subscription_id: &str,
    realm_id: &str,
    user_id: Uuid,
    entitlement_key: &str,
    amount_paid: i64,
) -> serde_json::Value {
    let period_start = chrono::Utc::now().timestamp();
    let period_end = (chrono::Utc::now() + chrono::Duration::days(30)).timestamp();
    json!({
        "id": event_id,
        "object": "event",
        "type": "invoice.payment_succeeded",
        "api_version": "2020-08-27",
        "created": chrono::Utc::now().timestamp(),
        "data": {
            "object": {
                "id": format!("in_test_{}", Uuid::now_v7()),
                "object": "invoice",
                "status": "paid",
                "subscription": stripe_subscription_id,
                "amount_paid": amount_paid,
                "currency": "usd",
                "current_period_start": period_start,
                "current_period_end": period_end,
                // The renewal grant resolves the billing period from
                // `lines.data[].period`, NOT the invoice top-level
                // current_period_* fields (which Stripe invoices do not carry).
                "lines": {
                    "data": [{
                        "id": format!("il_test_{}", Uuid::now_v7()),
                        "object": "line_item",
                        "type": "subscription",
                        "subscription": stripe_subscription_id,
                        "period": {
                            "start": period_start,
                            "end": period_end,
                        }
                    }]
                },
                "metadata": {
                    "herald_realm_id": realm_id,
                    "herald_user_id": user_id.to_string(),
                    "herald_entitlement_key": entitlement_key,
                    "userId": user_id.to_string(),
                }
            }
        }
    })
}

/// Exposes the fields the renewal branch and invoice re-upsert read (`total`
/// in smallest currency units, hosted url/pdf, invoice id, payment_intent,
/// line period); `total = 0` exercises the zero-yuan skip path.
pub fn build_stripe_invoice_payment_succeeded_renewal(
    event_id: &str,
    stripe_subscription_id: &str,
    stripe_invoice_id: &str,
    realm_id: &str,
    user_id: Uuid,
    entitlement_key: &str,
    total: i64,
    hosted_invoice_url: Option<&str>,
    invoice_pdf: Option<&str>,
) -> serde_json::Value {
    let period_start = chrono::Utc::now().timestamp();
    let period_end = (chrono::Utc::now() + chrono::Duration::days(30)).timestamp();
    let mut object = json!({
        "id": stripe_invoice_id,
        "object": "invoice",
        "status": "paid",
        "subscription": stripe_subscription_id,
        "total": total,
        "currency": "usd",
        "payment_intent": format!("pi_renewal_{}", Uuid::now_v7()),
        // Renewal grant resolves the period from each line's `period`.
        "lines": {
            "data": [{
                "id": format!("il_renewal_{}", Uuid::now_v7()),
                "object": "line_item",
                "type": "subscription",
                "subscription": stripe_subscription_id,
                "period": {
                    "start": period_start,
                    "end": period_end,
                }
            }]
        },
        "metadata": {
            "herald_realm_id": realm_id,
            "herald_user_id": user_id.to_string(),
            "herald_entitlement_key": entitlement_key,
            "userId": user_id.to_string(),
        }
    });

    if let Some(url) = hosted_invoice_url {
        object["hosted_invoice_url"] = json!(url);
    }
    if let Some(url) = invoice_pdf {
        object["invoice_pdf"] = json!(url);
    }

    json!({
        "id": event_id,
        "object": "event",
        "type": "invoice.payment_succeeded",
        "api_version": "2020-08-27",
        "created": chrono::Utc::now().timestamp(),
        "data": {
            "object": object
        }
    })
}

pub fn build_stripe_checkout_missing_realm_id(
    event_id: &str,
    entitlement_key: &str,
    user_id: Uuid,
    client_app_id: Uuid,
) -> serde_json::Value {
    json!({
        "id": event_id,
        "object": "event",
        "type": "checkout.session.completed",
        "api_version": "2020-08-27",
        "created": chrono::Utc::now().timestamp(),
        "data": {
            "object": {
                "id": format!("cs_test_{}", Uuid::now_v7()),
                "object": "checkout.session",
                "status": "complete",
                "payment_status": "paid",
                "customer": format!("cus_test_{}", Uuid::now_v7()),
                "subscription": format!("sub_test_{}", event_id),
                "payment_intent": format!("pi_test_{}", Uuid::now_v7()),
                "metadata": {
                    "herald_entitlement_key": entitlement_key,
                    "herald_user_id": user_id.to_string(),
                    "herald_client_app_id": client_app_id.to_string(),
                    "clientAppId": client_app_id.to_string(),
                    "userId": user_id.to_string(),
                },
                "display_items": [{
                    "price": {
                        "product": format!("prod_stripe_{}", entitlement_key)
                    }
                }]
            }
        }
    })
}

pub async fn send_webhook_with_signature(
    app: &axum::Router,
    realm_id: &str,
    payload: serde_json::Value,
    webhook_secret: &str,
) -> axum::response::Response {
    let payload_str = serde_json::to_string(&payload).unwrap();

    // Generate signature
    let mut mac = HmacSha256::new_from_slice(webhook_secret.as_bytes()).unwrap();
    mac.update(payload_str.as_bytes());
    let signature = hex::encode(mac.finalize().into_bytes());

    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/third/pay/{}/creem/webhooks", realm_id))
                .header("creem-signature", signature)
                .header("Content-Type", "application/json")
                .body(Body::from(payload_str))
                .unwrap(),
        )
        .await
        .unwrap()
}

pub async fn send_webhook_with_invalid_signature(
    app: &axum::Router,
    realm_id: &str,
    payload: serde_json::Value,
) -> axum::response::Response {
    let payload_str = serde_json::to_string(&payload).unwrap();
    let invalid_signature = "aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899aabb";

    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/third/pay/{}/creem/webhooks", realm_id))
                .header("creem-signature", invalid_signature)
                .header("Content-Type", "application/json")
                .body(Body::from(payload_str))
                .unwrap(),
        )
        .await
        .unwrap()
}

pub fn assert_webhook_success(response: &axum::response::Response) {
    let status = response.status();
    assert!(
        status == StatusCode::OK || status == StatusCode::ACCEPTED,
        "Expected webhook success (200 or 202), got {}",
        status
    );
}

pub fn assert_webhook_error(response: &axum::response::Response, expected_status: StatusCode) {
    assert_eq!(
        response.status(),
        expected_status,
        "Expected webhook error {}, got {}",
        expected_status,
        response.status()
    );
}

pub fn generate_test_event_id() -> String {
    format!("evt_test_{}", Uuid::now_v7())
}

// Legacy pre-product_reduce builders (plan_id schema); new tests must use the
// herald_* metadata builders above.
pub fn build_subscription_paid_event(
    event_id: String,
    user_id: Uuid,
    plan_id: Uuid,
    is_renewal: bool,
    realm_id: &str,
) -> serde_json::Value {
    build_subscription_paid_event_with_client(
        event_id, user_id, plan_id, is_renewal, realm_id, None,
    )
}

pub fn build_subscription_paid_event_with_client(
    event_id: String,
    user_id: Uuid,
    plan_id: Uuid,
    is_renewal: bool,
    realm_id: &str,
    client_app_id: Option<Uuid>,
) -> serde_json::Value {
    build_subscription_paid_event_with_client_and_status(
        event_id,
        user_id,
        plan_id,
        is_renewal,
        realm_id,
        client_app_id,
        "active",
    )
}

pub fn build_subscription_paid_event_with_client_and_status(
    event_id: String,
    user_id: Uuid,
    plan_id: Uuid,
    is_renewal: bool,
    realm_id: &str,
    client_app_id: Option<Uuid>,
    status: &str,
) -> serde_json::Value {
    build_subscription_paid_event_full(
        event_id,
        user_id,
        plan_id,
        is_renewal,
        realm_id,
        client_app_id,
        status,
        "monthly",
    )
}

pub fn build_subscription_paid_event_full(
    event_id: String,
    user_id: Uuid,
    plan_id: Uuid,
    is_renewal: bool,
    realm_id: &str,
    client_app_id: Option<Uuid>,
    status: &str,
    billing_period: &str,
) -> serde_json::Value {
    let now = chrono::Utc::now();
    let (period_start, period_end) = match billing_period {
        "yearly" => (now, now + chrono::Duration::days(365)),
        "quarterly" => (now, now + chrono::Duration::days(90)),
        _ => (now, now + chrono::Duration::days(30)),
    };

    let amount = match billing_period {
        "yearly" => 25000,
        "quarterly" => 7500,
        _ => 2500,
    };

    let mut metadata = json!({
        "realmId": realm_id
    });

    if let Some(client_id) = client_app_id {
        metadata["clientAppId"] = json!(client_id.to_string());
    }

    json!({
        "id": event_id,
        "eventType": "subscription.paid",
        "data": {
            "object": {
                "subscriptionId": format!("sub_{}", event_id),
                "productId": format!("prod_test_{}", billing_period),
                "userId": user_id.to_string(),
                "planId": plan_id.to_string(),
                "entitlementKey": plan_id.to_string(),
                "isRenewal": is_renewal,
                "currentPeriodStart": period_start.to_rfc3339(),
                "currentPeriodEnd": period_end.to_rfc3339(),
                "amount": amount,
                "currency": "USD",
                "status": status,
                "cancelAtPeriodEnd": false,
                "billingPeriod": billing_period,
                "metadata": metadata
            }
        },
        "metadata": metadata
    })
}

pub fn build_subscription_canceled_event(
    event_id: String,
    user_id: Uuid,
    cancel_at_period_end: bool,
    realm_id: &str,
) -> serde_json::Value {
    let period_end = (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339();

    json!({
        "id": event_id,
        "eventType": "subscription.canceled",
        "data": {
            "object": {
                "subscriptionId": format!("sub_{}", event_id),
                "productId": "prod_test_monthly",
                "userId": user_id.to_string(),
                "cancelAtPeriodEnd": cancel_at_period_end,
                "currentPeriodEnd": period_end
            }
        },
        "metadata": {
            "realmId": realm_id
        }
    })
}

/// Shared `prod_test_monthly` product id: only safe for single-plan realms —
/// multi-plan scenarios must use `build_subscription_updated_event_with_product`.
pub fn build_subscription_updated_event(
    event_id: String,
    user_id: Uuid,
    previous_plan_id: Uuid,
    current_plan_id: Uuid,
    realm_id: &str,
) -> serde_json::Value {
    build_subscription_updated_event_with_product(
        event_id,
        user_id,
        previous_plan_id,
        current_plan_id,
        realm_id,
        "prod_test_monthly",
    )
}

/// The price-aware resolver (US-EM-008) keys off `(provider, product, price)`;
/// passing the new plan's product id lands on its plan-specific mapping.
pub fn build_subscription_updated_event_with_product(
    event_id: String,
    user_id: Uuid,
    previous_plan_id: Uuid,
    current_plan_id: Uuid,
    realm_id: &str,
    product_id: &str,
) -> serde_json::Value {
    let period_end = (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339();

    json!({
        "id": event_id,
        "eventType": "subscription.update",
        "data": {
            "object": {
                "subscriptionId": format!("sub_{}", event_id),
                "productId": product_id,
                "userId": user_id.to_string(),
                "planId": current_plan_id.to_string(),
                "entitlementKey": current_plan_id.to_string(),
                "currentPeriodEnd": period_end
            },
            "previousAttributes": {
                "planId": previous_plan_id.to_string(),
                "entitlementKey": previous_plan_id.to_string()
            }
        },
        "metadata": {
            "realmId": realm_id
        }
    })
}

pub fn build_refund_created_event(
    event_id: String,
    refund_id: String,
    payment_id: String,
    amount: i64,
    original_amount: i64,
    realm_id: &str,
) -> serde_json::Value {
    build_refund_created_event_with_user(
        event_id,
        refund_id,
        payment_id,
        amount,
        original_amount,
        realm_id,
        Uuid::now_v7(),
    )
}

pub fn build_refund_created_event_with_user(
    event_id: String,
    refund_id: String,
    payment_id: String,
    amount: i64,
    original_amount: i64,
    realm_id: &str,
    user_id: Uuid,
) -> serde_json::Value {
    build_refund_created_event_with_user_and_type(
        event_id,
        refund_id,
        payment_id,
        amount,
        original_amount,
        realm_id,
        user_id,
        "topup",
    )
}

pub fn build_refund_created_event_with_user_and_type(
    event_id: String,
    refund_id: String,
    payment_id: String,
    amount: i64,
    original_amount: i64,
    realm_id: &str,
    user_id: Uuid,
    refund_type: &str,
) -> serde_json::Value {
    json!({
        "id": event_id,
        "eventType": "refund.created",
        "data": {
            "object": {
                "id": refund_id,
                "paymentId": payment_id,
                "amount": amount,
                "originalAmount": original_amount,
                "currency": "USD",
                "reason": "customer_request",
                "metadata": {
                    "userId": user_id.to_string(),
                    "refundType": refund_type
                }
            }
        },
        "metadata": {
            "realmId": realm_id
        }
    })
}

pub async fn setup_test_plan_config(
    ctx: &crate::tests::schema_test_context::SchemaTestContext,
    realm_id: &str,
    plan_id: Uuid,
) {
    setup_test_plan_config_with_points(ctx, realm_id, plan_id, 1000).await;
}

/// Two bare mapping rows (plan-specific + generic `prod_test_monthly`); no
/// distribution rule is seeded — callers assert invoice/role rows, not points.
pub async fn setup_test_plan_config_with_points(
    ctx: &crate::tests::schema_test_context::SchemaTestContext,
    realm_id: &str,
    plan_id: Uuid,
    _points_per_period: i64,
) {
    let external_product_id = format!("prod_test_{}", plan_id);
    let entitlement_key = plan_id.to_string();

    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key,
             billing_type, billing_period, enabled)
         VALUES ($1, $2, 'creem', $3, $4, 'recurring', 'monthly', true)
         ON CONFLICT DO NOTHING",
    )
    .bind(plan_id)
    .bind(realm_id)
    .bind(&external_product_id)
    .bind(&entitlement_key)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create test entitlement mapping");

    let generic_mapping_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key,
             billing_type, billing_period, enabled)
         VALUES ($1, $2, 'creem', 'prod_test_monthly', $3, 'recurring', 'monthly', true)
         ON CONFLICT DO NOTHING",
    )
    .bind(generic_mapping_id)
    .bind(realm_id)
    .bind(&entitlement_key)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create generic test entitlement mapping");
}

/// Self-contained here (not dependent on billing_helpers) so parallel test
/// groups run independently. Bare mapping row; `_points_per_period` /
/// `_grant_on_subscribe` retained for call-site stability.
#[allow(clippy::too_many_arguments)]
pub async fn setup_test_entitlement_mapping_for_webhook(
    ctx: &crate::tests::schema_test_context::SchemaTestContext,
    realm_id: &str,
    provider: &str,
    external_product_id: &str,
    entitlement_key: &str,
    _points_per_period: i64,
    _grant_on_subscribe: bool,
    enabled: bool,
) -> Uuid {
    let mapping_id = Uuid::now_v7();

    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key, enabled)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(mapping_id)
    .bind(realm_id)
    .bind(provider)
    .bind(external_product_id)
    .bind(entitlement_key)
    .bind(enabled)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create test entitlement mapping for webhook");

    mapping_id
}

/// Shared `charge.refunded` skeleton; `payment_intent` / `refundType` emitted
/// only when `Some`.
#[allow(clippy::too_many_arguments)]
fn build_stripe_charge_refunded_event_core(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    charge_id: &str,
    amount: i64,
    amount_refunded: i64,
    refund_id: &str,
    refund_amount: i64,
    payment_intent: Option<&str>,
    refund_type: Option<&str>,
) -> serde_json::Value {
    let mut event = json!({
        "id": event_id,
        "object": "event",
        "type": "charge.refunded",
        "api_version": "2020-08-27",
        "created": chrono::Utc::now().timestamp(),
        "data": {
            "object": {
                "id": charge_id,
                "object": "charge",
                "amount": amount,
                "amount_refunded": amount_refunded,
                "refunds": {
                    "object": "list",
                    "data": [
                        {
                            "id": refund_id,
                            "object": "refund",
                            "amount": refund_amount,
                            "status": "succeeded",
                            "created": chrono::Utc::now().timestamp(),
                        }
                    ]
                },
                "metadata": {
                    "herald_realm_id": realm_id,
                    "herald_user_id": user_id.to_string(),
                    "userId": user_id.to_string(),
                },
                "created": chrono::Utc::now().timestamp(),
            }
        }
    });
    if payment_intent.is_some() {
        event["data"]["object"]["payment_intent"] = json!(payment_intent);
    }
    if refund_type.is_some() {
        event["data"]["object"]["metadata"]["refundType"] = json!(refund_type);
    }
    event
}

/// Dashboard-initiated refund: no `refundType` marker. A fulfilled one-time
/// attempt's provider_reference is the PaymentIntent id (pi_*), never the
/// charge id (ch_*), so this pins payment_intent resolution.
#[allow(clippy::too_many_arguments)]
pub fn build_stripe_charge_refunded_dashboard_event(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    charge_id: &str,
    payment_intent: Option<&str>,
    amount: i64,
    amount_refunded: i64,
    refund_id: &str,
    refund_amount: i64,
) -> serde_json::Value {
    build_stripe_charge_refunded_event_core(
        event_id,
        realm_id,
        user_id,
        charge_id,
        amount,
        amount_refunded,
        refund_id,
        refund_amount,
        payment_intent,
        None,
    )
}

/// `amount_refunded` is Stripe's running total across all refunds of the
/// charge; `refunds.data[0]` is the single refund that triggered this event.
/// `amount` is the original charge total.
#[allow(clippy::too_many_arguments)]
pub fn build_stripe_charge_refunded_topup_event(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    charge_id: &str,
    amount: i64,
    amount_refunded: i64,
    refund_id: &str,
    refund_amount: i64,
) -> serde_json::Value {
    build_stripe_charge_refunded_event_core(
        event_id,
        realm_id,
        user_id,
        charge_id,
        amount,
        amount_refunded,
        refund_id,
        refund_amount,
        None,
        Some("topup"),
    )
}

/// Stripe's webhook signature format: `t={timestamp},v1={signature}`.
pub fn build_stripe_webhook_signature(payload: &str, secret: &str) -> String {
    let timestamp = chrono::Utc::now().timestamp();
    let signed_payload = format!("{}.{}", timestamp, payload);

    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(signed_payload.as_bytes());
    let signature = hex::encode(mac.finalize().into_bytes());

    format!("t={},v1={}", timestamp, signature)
}

pub async fn send_stripe_webhook_with_signature(
    app: &axum::Router,
    realm_id: &str,
    payload: serde_json::Value,
    webhook_secret: &str,
) -> axum::response::Response {
    let payload_str = serde_json::to_string(&payload).unwrap();
    let signature = build_stripe_webhook_signature(&payload_str, webhook_secret);
    let uri = &format!("/api/third/pay/{}/stripe/webhooks", realm_id);

    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("stripe-signature", signature)
                .header("Content-Type", "application/json")
                .body(Body::from(payload_str))
                .unwrap(),
        )
        .await
        .unwrap()
}

pub async fn send_stripe_webhook_without_signature(
    app: &axum::Router,
    realm_id: &str,
    payload: serde_json::Value,
) -> axum::response::Response {
    let payload_str = serde_json::to_string(&payload).unwrap();
    let uri = &format!("/api/third/pay/{}/stripe/webhooks", realm_id);

    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("Content-Type", "application/json")
                .body(Body::from(payload_str))
                .unwrap(),
        )
        .await
        .unwrap()
}
