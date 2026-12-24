// US-IV-009

#[cfg(test)]
mod tests {
    use crate::tests::schema_test_context::SchemaTestContext;
    use chrono::{Duration, Utc};
    use herald_core::domain::billing::invoice::{
        ActorType, InvoiceEventType, InvoiceRepository, InvoiceSource, InvoiceStatus,
        InvoiceStatusTransition, NewInvoice, NewLineItem,
    };
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as InvoiceTestContext;

    async fn ensure_test_account(ctx: &InvoiceTestContext, realm_id: &str) -> Uuid {
        let account_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(account_id)
        .bind(realm_id)
        .bind(format!("overdue-test-{}@example.com", account_id))
        .bind("$2a$12$dummy_hash")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        account_id
    }

    fn build_new_invoice(
        realm_id: &str,
        account_id: Uuid,
        due_date: chrono::NaiveDate,
    ) -> NewInvoice {
        NewInvoice {
            realm_id: realm_id.to_string(),
            source: InvoiceSource::AdminManual,
            account_id,
            applicant_user_id: None,
            subscription_id: None,
            payment_attempt_id: None,
            currency: "USD".to_string(),
            line_items: vec![NewLineItem {
                name: "Service Fee".to_string(),
                description: None,
                quantity: "1".to_string(),
                unit_price: 10000,
            }],
            actor_user_id: None,
            billing_name: "Overdue Test Client".to_string(),
            billing_address: "123 Test St".to_string(),
            billing_email: None,
            billing_phone: None,
            billing_tax_id: String::new(),
            seller_name: "Test Seller".to_string(),
            seller_address: "456 Seller Ave".to_string(),
            seller_email: None,
            seller_phone: None,
            seller_tax_id: String::new(),
            discount_mode: None,
            discount_value: None,
            tax_mode: None,
            tax_value: None,
            shipping_mode: None,
            shipping_value: None,
            due_date,
            payment_terms: None,
            notes: None,
        }
    }

    // US-IV-009 — past-due issued invoice → overdue.
    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_overdue_job_marks_past_due_issued_invoices(ctx: &mut InvoiceTestContext) {
        let realm_id = ctx._realm_id.clone();
        let account_id = ensure_test_account(ctx, &realm_id).await;
        let repo = ctx.app_state.invoice_repository.clone();

        let past_date = (Utc::now() - Duration::days(5)).date_naive();
        let input = build_new_invoice(&realm_id, account_id, past_date);
        let created = repo.create_invoice(input).await.unwrap();

        repo.transition_status(InvoiceStatusTransition {
            realm_id: realm_id.clone(),
            invoice_id: created.id,
            target_status: InvoiceStatus::Issued,
            expected_current_status: InvoiceStatus::Draft,
            actor_user_id: None,
            actor_type: ActorType::User,
            void_reason: None,
            issue_date: None,
            paid_at: None,
        })
        .await
        .unwrap();

        let job = herald_worker::InvoiceOverdueJob::new(repo.clone());
        let result = job.run().await.unwrap();

        assert!(
            result.candidates >= 1,
            "Expected at least 1 overdue candidate, got {}",
            result.candidates,
        );
        assert!(
            result.marked >= 1,
            "Expected at least 1 invoice marked overdue, got {}",
            result.marked,
        );

        let detail = repo
            .find_with_items(&realm_id, created.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            detail.invoice.status,
            InvoiceStatus::Overdue,
            "Invoice should be overdue after job runs"
        );
    }

    // US-IV-009 — job must not touch paid/void/draft/future-dated invoices.

    struct SkipCase {
        label: &'static str,
        initial_status: InvoiceStatus,
        due_date_offset_days: i64,
        void_reason: Option<&'static str>,
    }

    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_overdue_job_skips_non_eligible_invoices(ctx: &mut InvoiceTestContext) {
        let cases = [
            SkipCase {
                label: "paid",
                initial_status: InvoiceStatus::Paid,
                due_date_offset_days: -5,
                void_reason: None,
            },
            SkipCase {
                label: "void",
                initial_status: InvoiceStatus::Void,
                due_date_offset_days: -5,
                void_reason: Some("Cancelled"),
            },
            SkipCase {
                label: "draft",
                initial_status: InvoiceStatus::Draft,
                due_date_offset_days: -5,
                void_reason: None,
            },
            SkipCase {
                label: "future due_date",
                initial_status: InvoiceStatus::Issued,
                due_date_offset_days: 30,
                void_reason: None,
            },
        ];

        let realm_id = ctx._realm_id.clone();
        let repo = ctx.app_state.invoice_repository.clone();

        for case in &cases {
            let account_id = ensure_test_account(ctx, &realm_id).await;
            let due_date = (Utc::now() + Duration::days(case.due_date_offset_days)).date_naive();
            let input = build_new_invoice(&realm_id, account_id, due_date);
            let created = repo.create_invoice(input).await.unwrap();

            if case.initial_status != InvoiceStatus::Draft {
                repo.transition_status(InvoiceStatusTransition {
                    realm_id: realm_id.clone(),
                    invoice_id: created.id,
                    target_status: InvoiceStatus::Issued,
                    expected_current_status: InvoiceStatus::Draft,
                    actor_user_id: None,
                    actor_type: ActorType::User,
                    void_reason: None,
                    issue_date: None,
                    paid_at: None,
                })
                .await
                .unwrap();

                if case.initial_status == InvoiceStatus::Paid {
                    repo.transition_status(InvoiceStatusTransition {
                        realm_id: realm_id.clone(),
                        invoice_id: created.id,
                        target_status: InvoiceStatus::Paid,
                        expected_current_status: InvoiceStatus::Issued,
                        actor_user_id: None,
                        actor_type: ActorType::User,
                        void_reason: None,
                        issue_date: None,
                        paid_at: None,
                    })
                    .await
                    .unwrap();
                } else if case.initial_status == InvoiceStatus::Void {
                    repo.transition_status(InvoiceStatusTransition {
                        realm_id: realm_id.clone(),
                        invoice_id: created.id,
                        target_status: InvoiceStatus::Void,
                        expected_current_status: InvoiceStatus::Issued,
                        actor_user_id: None,
                        actor_type: ActorType::User,
                        void_reason: case.void_reason.map(|s| s.to_string()),
                        issue_date: None,
                        paid_at: None,
                    })
                    .await
                    .unwrap();
                }
            }

            let job = herald_worker::InvoiceOverdueJob::new(repo.clone());
            let _result = job.run().await.unwrap();

            let detail = repo
                .find_with_items(&realm_id, created.id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                detail.invoice.status, case.initial_status,
                "{} invoice should not be changed by overdue job",
                case.label,
            );
        }
    }

    // US-IV-009 — history entry records event_type=overdue with actor_type=system.
    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_overdue_job_records_history(ctx: &mut InvoiceTestContext) {
        let realm_id = ctx._realm_id.clone();
        let account_id = ensure_test_account(ctx, &realm_id).await;
        let repo = ctx.app_state.invoice_repository.clone();

        let past_date = (Utc::now() - Duration::days(3)).date_naive();
        let input = build_new_invoice(&realm_id, account_id, past_date);
        let created = repo.create_invoice(input).await.unwrap();

        repo.transition_status(InvoiceStatusTransition {
            realm_id: realm_id.clone(),
            invoice_id: created.id,
            target_status: InvoiceStatus::Issued,
            expected_current_status: InvoiceStatus::Draft,
            actor_user_id: None,
            actor_type: ActorType::User,
            void_reason: None,
            issue_date: None,
            paid_at: None,
        })
        .await
        .unwrap();

        let job = herald_worker::InvoiceOverdueJob::new(repo.clone());
        let _result = job.run().await.unwrap();

        let detail = repo
            .find_with_items(&realm_id, created.id)
            .await
            .unwrap()
            .unwrap();

        let overdue_event = detail
            .history
            .iter()
            .find(|h| h.event_type == InvoiceEventType::Overdue);
        assert!(
            overdue_event.is_some(),
            "Expected an 'overdue' event in history"
        );

        let event = overdue_event.unwrap();
        assert_eq!(
            event.actor_type,
            ActorType::System,
            "Overdue event should have actor_type = System"
        );
        assert!(
            event.actor_user_id.is_none(),
            "System overdue event should have no actor_user_id"
        );

        let changes = &event.changes;
        assert_eq!(changes["from"], "issued");
        assert_eq!(changes["to"], "overdue");
    }

    // US-IV-009 — batch run marks exactly the past-due set; future-dated skipped.
    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_overdue_job_batch_processing(ctx: &mut InvoiceTestContext) {
        let realm_id = ctx._realm_id.clone();
        let account_id = ensure_test_account(ctx, &realm_id).await;
        let repo = ctx.app_state.invoice_repository.clone();

        let past_date = (Utc::now() - Duration::days(5)).date_naive();
        let future_date = (Utc::now() + Duration::days(30)).date_naive();

        let mut past_due_ids: Vec<Uuid> = Vec::new();

        for _ in 0..3 {
            let input = build_new_invoice(&realm_id, account_id, past_date);
            let created = repo.create_invoice(input).await.unwrap();

            repo.transition_status(InvoiceStatusTransition {
                realm_id: realm_id.clone(),
                invoice_id: created.id,
                target_status: InvoiceStatus::Issued,
                expected_current_status: InvoiceStatus::Draft,
                actor_user_id: None,
                actor_type: ActorType::User,
                void_reason: None,
                issue_date: None,
                paid_at: None,
            })
            .await
            .unwrap();

            past_due_ids.push(created.id);
        }

        let input = build_new_invoice(&realm_id, account_id, future_date);
        let future_inv = repo.create_invoice(input).await.unwrap();

        repo.transition_status(InvoiceStatusTransition {
            realm_id: realm_id.clone(),
            invoice_id: future_inv.id,
            target_status: InvoiceStatus::Issued,
            expected_current_status: InvoiceStatus::Draft,
            actor_user_id: None,
            actor_type: ActorType::User,
            void_reason: None,
            issue_date: None,
            paid_at: None,
        })
        .await
        .unwrap();

        let future_due_id = future_inv.id;

        let job = herald_worker::InvoiceOverdueJob::new(repo.clone());
        let result = job.run().await.unwrap();

        assert!(
            result.candidates >= 3,
            "Expected at least 3 candidates, got {}",
            result.candidates,
        );
        assert!(
            result.marked >= 3,
            "Expected at least 3 marked, got {}",
            result.marked,
        );
        assert_eq!(result.errors, 0, "Expected 0 errors in batch processing");

        for id in &past_due_ids {
            let detail = repo.find_with_items(&realm_id, *id).await.unwrap().unwrap();
            assert_eq!(
                detail.invoice.status,
                InvoiceStatus::Overdue,
                "Past-due invoice {} should be overdue",
                id
            );
        }

        let future_detail = repo
            .find_with_items(&realm_id, future_due_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            future_detail.invoice.status,
            InvoiceStatus::Issued,
            "Future-dated invoice should remain issued"
        );
    }

    // US-IV-009 — idempotent: the second run must not double-transition or duplicate history.
    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_overdue_job_idempotent(ctx: &mut InvoiceTestContext) {
        let realm_id = ctx._realm_id.clone();
        let account_id = ensure_test_account(ctx, &realm_id).await;
        let repo = ctx.app_state.invoice_repository.clone();

        let past_date = (Utc::now() - Duration::days(7)).date_naive();
        let input = build_new_invoice(&realm_id, account_id, past_date);
        let created = repo.create_invoice(input).await.unwrap();

        repo.transition_status(InvoiceStatusTransition {
            realm_id: realm_id.clone(),
            invoice_id: created.id,
            target_status: InvoiceStatus::Issued,
            expected_current_status: InvoiceStatus::Draft,
            actor_user_id: None,
            actor_type: ActorType::User,
            void_reason: None,
            issue_date: None,
            paid_at: None,
        })
        .await
        .unwrap();

        let job = herald_worker::InvoiceOverdueJob::new(repo.clone());
        let result1 = job.run().await.unwrap();
        assert!(
            result1.marked >= 1,
            "First run should mark at least 1 invoice"
        );

        let detail1 = repo
            .find_with_items(&realm_id, created.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail1.invoice.status, InvoiceStatus::Overdue);

        let overdue_events_after_run1 = detail1
            .history
            .iter()
            .filter(|h| h.event_type == InvoiceEventType::Overdue)
            .count();

        let result2 = job.run().await.unwrap();
        assert_eq!(result2.errors, 0, "Second run should not produce errors");

        let detail2 = repo
            .find_with_items(&realm_id, created.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            detail2.invoice.status,
            InvoiceStatus::Overdue,
            "Invoice should still be overdue after second run"
        );

        let overdue_events_after_run2 = detail2
            .history
            .iter()
            .filter(|h| h.event_type == InvoiceEventType::Overdue)
            .count();
        assert_eq!(
            overdue_events_after_run1, overdue_events_after_run2,
            "Second run should not add duplicate overdue history entries"
        );
    }

    // Paid/Void 是发票终态：sweep 列候选与逐行写入之间的 check-then-act 窗口里，
    // 已并发变为 paid 的发票绝不能被改写成 overdue（stale 期望必须 Conflict）。
    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_overdue_write_rejected_after_paid_terminal_state(ctx: &mut InvoiceTestContext) {
        let realm_id = ctx._realm_id.clone();
        let account_id = ensure_test_account(ctx, &realm_id).await;
        let repo = ctx.app_state.invoice_repository.clone();

        let past_date = (Utc::now() - Duration::days(5)).date_naive();
        let input = build_new_invoice(&realm_id, account_id, past_date);
        let created = repo.create_invoice(input).await.unwrap();
        repo.transition_status(InvoiceStatusTransition {
            realm_id: realm_id.clone(),
            invoice_id: created.id,
            target_status: InvoiceStatus::Issued,
            expected_current_status: InvoiceStatus::Draft,
            actor_user_id: None,
            actor_type: ActorType::User,
            void_reason: None,
            issue_date: None,
            paid_at: None,
        })
        .await
        .unwrap();

        // The candidate gets paid between the sweep listing and its write.
        repo.transition_status(InvoiceStatusTransition {
            realm_id: realm_id.clone(),
            invoice_id: created.id,
            target_status: InvoiceStatus::Paid,
            expected_current_status: InvoiceStatus::Issued,
            actor_user_id: None,
            actor_type: ActorType::User,
            void_reason: None,
            issue_date: None,
            paid_at: None,
        })
        .await
        .unwrap();

        // The sweep's write carries the stale expectation (listed as issued)
        // and must be refused, not overwrite the terminal paid state.
        let stale = repo
            .transition_status(InvoiceStatusTransition {
                realm_id: realm_id.clone(),
                invoice_id: created.id,
                target_status: InvoiceStatus::Overdue,
                expected_current_status: InvoiceStatus::Issued,
                actor_user_id: None,
                actor_type: ActorType::System,
                void_reason: None,
                issue_date: None,
                paid_at: None,
            })
            .await;
        assert!(
            matches!(
                stale,
                Err(herald_core::domain::common::entities::app_errors::CoreError::Conflict(_))
            ),
            "overdue write against a paid invoice must Conflict, got {stale:?}"
        );

        // Terminal state holds: the invoice is still paid, and a later void
        // with the stale issued expectation is refused too.
        let detail = repo
            .find_with_items(&realm_id, created.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.invoice.status, InvoiceStatus::Paid);

        let void_attempt = repo
            .transition_status(InvoiceStatusTransition {
                realm_id: realm_id.clone(),
                invoice_id: created.id,
                target_status: InvoiceStatus::Void,
                expected_current_status: InvoiceStatus::Issued,
                actor_user_id: None,
                actor_type: ActorType::User,
                void_reason: Some("late void".to_string()),
                issue_date: None,
                paid_at: None,
            })
            .await;
        assert!(
            matches!(
                void_attempt,
                Err(herald_core::domain::common::entities::app_errors::CoreError::Conflict(_))
            ),
            "void write against a paid invoice must Conflict, got {void_attempt:?}"
        );
    }
}
