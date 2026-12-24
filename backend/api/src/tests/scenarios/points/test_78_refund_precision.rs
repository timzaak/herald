// Refund precision (integer arithmetic, US-PO-06): amount = (granted*refund + original/2)/original, capped at remaining; ratio vs the ORIGINAL grant (multi-grant sources independent);
// amount_to_revoke <= 0 → skip revocation entirely.

use crate::tests::helpers::points_helpers::*;
use crate::tests::helpers::webhook_helpers::*;
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext;
use herald_core::domain::points::entities::{
    CreditLedgerStatus, CreditSourceType, CreditType, RevocationType,
};
use test_context::test_context;
use uuid::Uuid;

// US-PO-06
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_refund_non_round_ratio(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "user_rp1@example.com").await;
    let event_id = generate_test_event_id();
    let refund_id = format!("refund_{}", Uuid::now_v7());
    let payment_id = format!("payment_{}", Uuid::now_v7());

    create_points_wallet(ctx, user_id, &realm_id).await;

    ctx.with_creem_config(&realm_id, None, None, None).await;

    let bucket_id = get_wallet_bucket_id(ctx, &realm_id, user_id).await;
    let (attempt_id, mapping_id, rule_id) =
        create_payment_attempt_snapshot(ctx, &realm_id, user_id, &payment_id, bucket_id, 10000)
            .await;
    let ledger_id = seed_attributed_topup_ledger(
        ctx, &realm_id, user_id, attempt_id, mapping_id, rule_id, bucket_id, 10000, None,
    )
    .await;

    consume_points_from_ledger(ctx, ledger_id, 3000).await;

    let event = build_refund_created_event_with_user(
        event_id,
        refund_id.clone(),
        payment_id.clone(),
        3333,  // refund amount
        10000, // original amount
        &realm_id,
        user_id,
    );

    let app = ctx.create_unified_test_router();
    let response = send_webhook_with_signature(&app, &realm_id, event, "test_webhook_secret").await;

    assert_webhook_success(&response);

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert_eq!(
        ledger.revoked_amount, 3333,
        "revoked_amount must be 3333 per integer formula (ratio vs original grant)"
    );
    assert_eq!(
        ledger.remaining_amount, 3667,
        "remaining must be 7000 - 3333 = 3667"
    );
    assert_eq!(ledger.used_amount, 3000, "used_amount unchanged");

    let revocations = get_revocation_records(ctx, user_id).await;
    assert_eq!(revocations.len(), 1, "exactly one revocation record");
    assert_eq!(revocations[0].revocation_type, RevocationType::RefundRevoke);
    assert_eq!(revocations[0].revoked_amount, 3333);
    assert_eq!(revocations[0].reference_id, Some(refund_id));
}

// US-PO-06
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_refund_zero_amount_skipped(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "user_rp2@example.com").await;
    let event_id = generate_test_event_id();
    let refund_id = format!("refund_{}", Uuid::now_v7());
    let payment_id = format!("payment_{}", Uuid::now_v7());

    create_points_wallet(ctx, user_id, &realm_id).await;

    ctx.with_creem_config(&realm_id, None, None, None).await;

    let ledger_id = create_credit_ledger_entry_v2(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        payment_id.clone(),
        100,
        None,
    )
    .await;

    let bucket_id = get_wallet_bucket_id(ctx, &realm_id, user_id).await;
    create_payment_attempt_snapshot(ctx, &realm_id, user_id, &payment_id, bucket_id, 100000).await;

    let event = build_refund_created_event_with_user(
        event_id,
        refund_id.clone(),
        payment_id.clone(),
        1,      // refund amount
        100000, // original amount (very large)
        &realm_id,
        user_id,
    );

    let app = ctx.create_unified_test_router();
    let response = send_webhook_with_signature(&app, &realm_id, event, "test_webhook_secret").await;

    assert_webhook_success(&response);

    let revocations = get_revocation_records(ctx, user_id).await;
    assert_eq!(
        revocations.len(),
        0,
        "no revocation record when amount_to_revoke rounds to zero"
    );

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert_eq!(ledger.remaining_amount, 100, "remaining unchanged");
    assert_eq!(ledger.revoked_amount, 0, "nothing revoked");
}

// US-PO-06
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_refund_full_amount_revokes_all_remaining(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "user_rp3@example.com").await;
    let event_id = generate_test_event_id();
    let refund_id = format!("refund_{}", Uuid::now_v7());
    let payment_id = format!("payment_{}", Uuid::now_v7());

    create_points_wallet(ctx, user_id, &realm_id).await;

    ctx.with_creem_config(&realm_id, None, None, None).await;

    let bucket_id = get_wallet_bucket_id(ctx, &realm_id, user_id).await;
    let (attempt_id, mapping_id, rule_id) =
        create_payment_attempt_snapshot(ctx, &realm_id, user_id, &payment_id, bucket_id, 10000)
            .await;
    let ledger_id = seed_attributed_topup_ledger(
        ctx, &realm_id, user_id, attempt_id, mapping_id, rule_id, bucket_id, 10000, None,
    )
    .await;

    consume_points_from_ledger(ctx, ledger_id, 3000).await;

    let event = build_refund_created_event_with_user(
        event_id,
        refund_id.clone(),
        payment_id.clone(),
        10000, // refund amount (full)
        10000, // original amount
        &realm_id,
        user_id,
    );

    let app = ctx.create_unified_test_router();
    let response = send_webhook_with_signature(&app, &realm_id, event, "test_webhook_secret").await;

    assert_webhook_success(&response);

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert_eq!(
        ledger.revoked_amount, 7000,
        "all remaining revoked on full refund"
    );
    assert_eq!(
        ledger.remaining_amount, 0,
        "no remaining after full refund revocation"
    );
    assert_eq!(ledger.used_amount, 3000, "used_amount unchanged");
    assert_eq!(
        ledger.status,
        CreditLedgerStatus::Revoked,
        "ledger status must be Revoked after full remaining revocation"
    );

    let revocations = get_revocation_records(ctx, user_id).await;
    assert_eq!(revocations.len(), 1, "exactly one revocation record");
    assert_eq!(revocations[0].revocation_type, RevocationType::RefundRevoke);
    assert_eq!(revocations[0].revoked_amount, 7000);
    assert_eq!(revocations[0].reference_id, Some(refund_id));
}

// Test 4: Multi-refund half-up residue is swept by the final full refund

// Half-up rounding loses a fraction per PARTIAL refund; the cumulative-full-refund gate must claw back the residue so total revoked equals the full grant exactly.
// Payment 1000 grants 9998. Refunds 334/333/333: (9998*334+500)/1000=3339; (9998*333+500)/1000=3329; cumulative 1000 opens the full-refund gate → sweeps remaining 3330, total exactly 9998.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_refund_rounding_residue_swept_by_final_full_refund(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "user_rp4@example.com").await;
    let payment_id = format!("payment_{}", Uuid::now_v7());

    create_points_wallet(ctx, user_id, &realm_id).await;

    ctx.with_creem_config(&realm_id, None, None, None).await;

    let bucket_id = get_wallet_bucket_id(ctx, &realm_id, user_id).await;
    let (attempt_id, mapping_id, rule_id) =
        create_payment_attempt_snapshot(ctx, &realm_id, user_id, &payment_id, bucket_id, 1000)
            .await;
    let ledger_id = seed_attributed_topup_ledger(
        ctx, &realm_id, user_id, attempt_id, mapping_id, rule_id, bucket_id, 9998, None,
    )
    .await;

    let app = ctx.create_unified_test_router();

    let event = build_refund_created_event_with_user(
        generate_test_event_id(),
        format!("refund_{}", Uuid::now_v7()),
        payment_id.clone(),
        334,
        1000,
        &realm_id,
        user_id,
    );
    let response = send_webhook_with_signature(&app, &realm_id, event, "test_webhook_secret").await;
    assert_webhook_success(&response);

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert_eq!(
        ledger.revoked_amount, 3339,
        "first partial refund revokes half-up 3339, not the true 3339.33"
    );
    assert_eq!(ledger.remaining_amount, 6659);

    let event = build_refund_created_event_with_user(
        generate_test_event_id(),
        format!("refund_{}", Uuid::now_v7()),
        payment_id.clone(),
        333,
        1000,
        &realm_id,
        user_id,
    );
    let response = send_webhook_with_signature(&app, &realm_id, event, "test_webhook_secret").await;
    assert_webhook_success(&response);

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert_eq!(
        ledger.revoked_amount, 6668,
        "second partial refund adds half-up 3329 (3339 + 3329)"
    );
    assert_eq!(ledger.remaining_amount, 3330);

    let event = build_refund_created_event_with_user(
        generate_test_event_id(),
        format!("refund_{}", Uuid::now_v7()),
        payment_id.clone(),
        333,
        1000,
        &realm_id,
        user_id,
    );
    let response = send_webhook_with_signature(&app, &realm_id, event, "test_webhook_secret").await;
    assert_webhook_success(&response);

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert_eq!(
        ledger.revoked_amount, 9998,
        "final full refund sweeps the rounding residue: total revoked equals the full grant"
    );
    assert_eq!(ledger.remaining_amount, 0);
    assert_eq!(
        ledger.status,
        CreditLedgerStatus::Revoked,
        "ledger status must be Revoked after the full-refund sweep"
    );

    let revocations = get_revocation_records(ctx, user_id).await;
    assert_eq!(revocations.len(), 3, "one revocation record per refund");
    for record in &revocations {
        assert_eq!(record.revocation_type, RevocationType::RefundRevoke);
    }
}
