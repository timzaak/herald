// Realms sharing one provider account make every realm's sweep fetch foreign
// events; NotFound/Forbidden rejections can never succeed on retry, so reprocess
// must tombstone them (processed=true + Ok) or the sweep re-fails them forever.

#[cfg(test)]
mod tests {
    use crate::WebhookEventProcessorImpl;
    use crate::tests::helpers::async_payment_helpers::create_test_user;
    use crate::tests::helpers::billing_seed_helpers::{
        create_stripe_one_time_mapping_with_role, create_stripe_succeeded_attempt,
    };
    use crate::tests::helpers::webhook_helpers::{
        build_creem_checkout_completed_with_herald_metadata,
        build_stripe_checkout_completed_with_herald_metadata, generate_test_event_id,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use herald_core::domain::billing::compensation::WebhookEventProcessor;
    use sqlx::PgPool;
    use test_context::test_context;
    use uuid::Uuid;

    async fn payment_event_processed(
        pool: &PgPool,
        realm_id: &str,
        external_event_id: &str,
        provider: &str,
    ) -> bool {
        sqlx::query_as::<_, (bool,)>(
            "SELECT processed FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = $2 AND payment_provider = $3",
        )
        .bind(realm_id)
        .bind(external_event_id)
        .bind(provider)
        .fetch_one(pool)
        .await
        .expect("payment_event row should exist")
        .0
    }

    async fn create_second_realm(pool: &PgPool) -> String {
        let realm_id = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO realm (id, name, created_at, updated_at) VALUES ($1, $2, NOW(), NOW())",
        )
        .bind(&realm_id)
        .bind(format!("tomb-realm-{}", &realm_id[..8]))
        .execute(pool)
        .await
        .expect("Failed to create second realm");
        realm_id
    }

    /// 跨 realm / 已清理 attempt 的补偿事件必须墓碑收敛（Ok + processed=true），
    /// 否则共享 provider 账号下每轮 sweep 都重扫同一永不成功的事件。
    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_stripe_reprocess_tombstones_events_foreign_to_realm(ctx: &mut SchemaTestContext) {
        let realm_a = ctx._realm_id.clone();
        let realm_b = create_second_realm(&ctx.app_state.pool).await;
        let processor = WebhookEventProcessorImpl::new((*ctx.app_state).clone());

        // Case 1 — NotFound: attempt id exists in no realm.
        let event_id_1 = generate_test_event_id();
        let mut event_1 = build_stripe_checkout_completed_with_herald_metadata(
            &event_id_1,
            "tomb-stripe",
            &realm_a,
            Uuid::nil(),
            Uuid::nil(),
        );
        event_1["data"]["object"]["metadata"]["attemptId"] =
            serde_json::json!(Uuid::now_v7().to_string());

        let outcome = processor
            .reprocess_event(&realm_a, "stripe", "checkout.session.completed", &event_1)
            .await;
        assert!(
            outcome.is_ok(),
            "unknown-attempt event must tombstone (Ok), got: {outcome:?}"
        );
        assert!(
            payment_event_processed(&ctx.app_state.pool, &realm_a, &event_id_1, "stripe").await,
            "tombstoned event must be processed=true so the next sweep skips it"
        );
        let again = processor
            .reprocess_event(&realm_a, "stripe", "checkout.session.completed", &event_1)
            .await;
        assert!(
            again.is_ok(),
            "second sweep of a tombstoned event must stay Ok: {again:?}"
        );
        assert!(
            payment_event_processed(&ctx.app_state.pool, &realm_a, &event_id_1, "stripe").await,
            "second sweep must leave the tombstone in place (processed=true)"
        );

        // Case 2 — Forbidden: attempt belongs to realm_a; foreign realm_b sweep must tombstone it too.
        let user_id = create_test_user(ctx, &realm_a, "tomb-stripe@test.com").await;
        let mapping_id = create_stripe_one_time_mapping_with_role(
            ctx,
            &realm_a,
            "tomb-stripe",
            Some(10000),
            &[],
        )
        .await;
        let attempt_id = create_stripe_succeeded_attempt(
            ctx,
            &realm_a,
            user_id,
            mapping_id,
            &format!("ch_tomb_{}", Uuid::now_v7()),
            1000,
        )
        .await;

        let event_id_2 = generate_test_event_id();
        let mut event_2 = build_stripe_checkout_completed_with_herald_metadata(
            &event_id_2,
            "tomb-stripe",
            &realm_a,
            user_id,
            Uuid::nil(),
        );
        event_2["data"]["object"]["metadata"]["attemptId"] =
            serde_json::json!(attempt_id.to_string());

        let outcome = processor
            .reprocess_event(&realm_b, "stripe", "checkout.session.completed", &event_2)
            .await;
        assert!(
            outcome.is_ok(),
            "foreign-realm event must tombstone (Ok), got: {outcome:?}"
        );
        assert!(
            payment_event_processed(&ctx.app_state.pool, &realm_b, &event_id_2, "stripe").await,
            "the swept (foreign) realm's row must be processed=true — this is the retry loop-breaker"
        );
    }

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_creem_reprocess_tombstones_events_foreign_to_realm(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let processor = WebhookEventProcessorImpl::new((*ctx.app_state).clone());

        let event_id = generate_test_event_id();
        let mut event = build_creem_checkout_completed_with_herald_metadata(
            &event_id,
            "tomb-creem",
            &realm_id,
            Uuid::nil(),
            Uuid::nil(),
        );
        event["object"]["metadata"]["herald_billing_kind"] = serde_json::json!("one_time");
        event["object"]["metadata"]["attemptId"] = serde_json::json!(Uuid::now_v7().to_string());
        // amount/currency from event.object keeps the handler off the realm-scoped payment_attempts fallback (also misses here).
        event["object"]["amount"] = serde_json::json!(1000);
        event["object"]["currency"] = serde_json::json!("usd");

        let outcome = processor
            .reprocess_event(&realm_id, "creem", "checkout.completed", &event)
            .await;
        assert!(
            outcome.is_ok(),
            "unknown-attempt event must tombstone (Ok), got: {outcome:?}"
        );
        assert!(
            payment_event_processed(&ctx.app_state.pool, &realm_id, &event_id, "creem").await,
            "tombstoned event must be processed=true so the next sweep skips it"
        );
        let again = processor
            .reprocess_event(&realm_id, "creem", "checkout.completed", &event)
            .await;
        assert!(
            again.is_ok(),
            "second sweep of a tombstoned event must stay Ok: {again:?}"
        );
        assert!(
            payment_event_processed(&ctx.app_state.pool, &realm_id, &event_id, "creem").await,
            "second sweep must leave the tombstone in place (processed=true)"
        );
    }

    /// 吊销类事件（refund 缺 paymentId 解析失败）必须被墓碑谓词豁免：保持
    /// processed=false 交由 retry job 重试 —— 墓碑化会让已退款买家永久保留积分。
    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_creem_reprocess_refund_missing_payment_id_stays_pending(
        ctx: &mut SchemaTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let processor = WebhookEventProcessorImpl::new((*ctx.app_state).clone());

        // Synthetic shape WebhookCompensationJob builds from REST transaction data: no paymentId, no metadata.
        let object_id = format!("tx_f02_{}", Uuid::now_v7().simple());
        let event = serde_json::json!({
            "id": format!("{object_id}:refund.created"),
            "eventType": "refund.created",
            "object": {
                "id": object_id,
                "type": "payment",
                "status": "paid",
                "amount": 5000,
                "currency": "USD",
                "order": { "orderId": format!("ord_f02_{}", Uuid::now_v7().simple()) },
                "subscription": { "subscriptionId": "sub_f02", "id": "sub_f02" },
                "customer": { "customerId": "cust_f02" }
            }
        });

        let outcome = processor
            .reprocess_event(&realm_id, "creem", "refund.created", &event)
            .await;
        assert!(
            outcome.is_err(),
            "a refund without paymentId must fail loud (stay pending), not tombstone: {outcome:?}"
        );
        let processed = sqlx::query_as::<_, (bool,)>(
            "SELECT processed FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = $2 AND payment_provider = 'creem'",
        )
        .bind(&realm_id)
        .bind(format!("{object_id}:refund.created"))
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("the refund payment_event row must exist");
        assert!(
            !processed.0,
            "the refund row must stay processed=false (pending) — tombstoning it would swallow the clawback"
        );

        let again = processor
            .reprocess_event(&realm_id, "creem", "refund.created", &event)
            .await;
        assert!(
            again.is_err(),
            "the pending refund must keep failing loud on re-sweep: {again:?}"
        );
    }
}
