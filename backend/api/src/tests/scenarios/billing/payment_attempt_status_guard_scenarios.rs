// US-PA-001 — expected-status-before-update guard prevents inconsistent concurrent transitions.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::async_payment_helpers::{
        create_one_time_mapping, create_pending_payment_attempt, create_points_wallet,
        create_test_user, get_payment_attempt_status,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as StatusGuardTestContext;

    /// Direct SQL update that bypasses the status guard, for placing the starting state.
    async fn force_set_attempt_status(
        ctx: &StatusGuardTestContext,
        attempt_id: Uuid,
        status: &str,
    ) {
        sqlx::query("UPDATE payment_attempts SET status = $1, updated_at = NOW() WHERE id = $2")
            .bind(status)
            .bind(attempt_id)
            .execute(&ctx.app_state.pool)
            .await
            .expect("Failed to force-set attempt status");
    }

    /// Mirrors the production update_payment_attempt_with_status_guard logic via SQL; returns (rows_affected, new_status).
    async fn guarded_update_status(
        ctx: &StatusGuardTestContext,
        attempt_id: Uuid,
        realm_id: &str,
        expected_status: &str,
        target_status: &str,
    ) -> (u64, String) {
        let result = sqlx::query(
            "UPDATE payment_attempts
             SET status = $1, updated_at = NOW()
             WHERE id = $2
               AND realm_id = $3
               AND status = $4
               AND (
                 -- Valid transitions from Pending
                 ($4 = 'Pending' AND $1 IN ('Succeeded', 'Failed', 'Cancelled', 'Expired', 'RequiresAction'))
                 -- Valid transitions from RequiresAction
                 OR ($4 = 'RequiresAction' AND $1 IN ('Succeeded', 'Failed', 'Cancelled', 'Expired'))
                 -- Terminal states cannot transition out (idempotent same-state only)
                 OR ($4 = $1)
               )",
        )
        .bind(target_status)
        .bind(attempt_id)
        .bind(realm_id)
        .bind(expected_status)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to execute guarded update");

        let new_status: String =
            sqlx::query_scalar("SELECT status FROM payment_attempts WHERE id = $1")
                .bind(attempt_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .expect("Attempt should exist after guarded update");

        (result.rows_affected(), new_status)
    }

    /// US-PA-001 — 并发下最多一个 Pending→Succeeded 成功，防止双重履约。
    #[test_context(StatusGuardTestContext)]
    #[tokio::test]
    async fn test_concurrent_status_transition_rejected(ctx: &mut StatusGuardTestContext) {
        let realm_id = ctx._realm_id.clone();
        let entitlement_key = "sg-concurrent";

        let mapping_id = create_one_time_mapping(ctx, &realm_id, entitlement_key, 500).await;
        let user_id = create_test_user(ctx, &realm_id, "sg-concurrent@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        let status_before = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Attempt should exist");
        assert_eq!(
            status_before, "Pending",
            "Pre-condition: attempt should be Pending"
        );

        let pool = ctx.app_state.pool.clone();
        let realm_id_clone = realm_id.clone();

        let handle1 = tokio::spawn(async move {
            let result = sqlx::query(
                "UPDATE payment_attempts
                 SET status = 'Succeeded', completed_at = NOW(), updated_at = NOW()
                 WHERE id = $1
                   AND realm_id = $2
                   AND status = 'Pending'",
            )
            .bind(attempt_id)
            .bind(&realm_id_clone)
            .execute(&pool)
            .await
            .expect("Guarded update 1 failed");
            result.rows_affected()
        });

        let pool2 = ctx.app_state.pool.clone();
        let realm_id_clone2 = realm_id.clone();

        let handle2 = tokio::spawn(async move {
            let result = sqlx::query(
                "UPDATE payment_attempts
                 SET status = 'Succeeded', completed_at = NOW(), updated_at = NOW()
                 WHERE id = $1
                   AND realm_id = $2
                   AND status = 'Pending'",
            )
            .bind(attempt_id)
            .bind(&realm_id_clone2)
            .execute(&pool2)
            .await
            .expect("Guarded update 2 failed");
            result.rows_affected()
        });

        let rows1 = handle1.await.expect("Task 1 panicked");
        let rows2 = handle2.await.expect("Task 2 panicked");

        let total_affected = rows1 + rows2;
        assert_eq!(
            total_affected, 1,
            "Exactly one concurrent transition should succeed, got {} from task1 and {} from task2",
            rows1, rows2
        );

        let status_after = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Attempt should exist");
        assert_eq!(
            status_after, "Succeeded",
            "Final status should be Succeeded after the winning transition"
        );
    }

    /// US-PA-001 — webhook 重投要求同状态重转换按无操作成功处理，不得报错。
    #[test_context(StatusGuardTestContext)]
    #[tokio::test]
    async fn test_idempotent_same_status_transition(ctx: &mut StatusGuardTestContext) {
        let realm_id = ctx._realm_id.clone();
        let entitlement_key = "sg-idempotent";

        let mapping_id = create_one_time_mapping(ctx, &realm_id, entitlement_key, 500).await;
        let user_id = create_test_user(ctx, &realm_id, "sg-idempotent@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        force_set_attempt_status(ctx, attempt_id, "Succeeded").await;

        let status_before = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Attempt should exist");
        assert_eq!(
            status_before, "Succeeded",
            "Pre-condition: attempt should be Succeeded"
        );

        let (rows_affected, new_status) =
            guarded_update_status(ctx, attempt_id, &realm_id, "Succeeded", "Succeeded").await;

        assert_eq!(
            rows_affected, 1,
            "Idempotent same-status transition should affect 1 row"
        );
        assert_eq!(
            new_status, "Succeeded",
            "Status should remain Succeeded after idempotent transition"
        );
    }

    /// US-PA-001 — 终态不可逆：取消/成功 webhook 乱序时先到的终态赢。
    #[test_context(StatusGuardTestContext)]
    #[tokio::test]
    async fn test_invalid_status_transition(ctx: &mut StatusGuardTestContext) {
        let realm_id = ctx._realm_id.clone();
        let entitlement_key = "sg-invalid";

        let mapping_id = create_one_time_mapping(ctx, &realm_id, entitlement_key, 500).await;
        let user_id = create_test_user(ctx, &realm_id, "sg-invalid@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        force_set_attempt_status(ctx, attempt_id, "Cancelled").await;

        let status_before = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Attempt should exist");
        assert_eq!(
            status_before, "Cancelled",
            "Pre-condition: attempt should be Cancelled"
        );

        let (rows_affected, new_status) =
            guarded_update_status(ctx, attempt_id, &realm_id, "Cancelled", "Succeeded").await;

        assert_eq!(
            rows_affected, 0,
            "Invalid transition Cancelled -> Succeeded should affect 0 rows"
        );
        assert_eq!(
            new_status, "Cancelled",
            "Status should remain Cancelled after rejected transition"
        );
    }
}
