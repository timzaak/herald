// US-ESI-006 场景 1 仅作返岗语义对照。restore_requires、partial_offboarding、first_provision、self_delete、disabled_app 测试 Realm 账号。
// US-ESI-005 描述入站同步。出站 only_confirmed、lost_create、conflict_requires、credential_failure 无直接对应。
// late_creation、reassignment_during、last_attempt、put_fallback、reenable_repairs 同属未覆盖的出站 SCIM 场景。

use super::identity_center_assignment_scenarios::*;
use herald_worker::ScimOutboundJob;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_partial_json, header, method, path},
};

async fn run(ctx: &SchemaTestContext) {
    let state = &ctx.app_state;
    assert!(
        ScimOutboundJob::new(
            state.pool.clone(),
            state.jwt_secret.clone(),
            state.outbound_scim_config.clone(),
            state.browser_token_service.clone()
        )
        .run_once()
        .await
        .unwrap()
    );
}
async fn configure(ctx: &SchemaTestContext, f: &Fixture, server: &MockServer) -> String {
    let url = format!("{}/scim-outbound", f.base);
    let payload =
        json!({"baseUrl":server.uri(),"enabled":true,"bearerToken":"test-only-scim-secret"});
    let config = call(ctx, &f.admin, "PUT", &url, payload, 200).await;
    assert_eq!(config["hasBearerToken"], true);
    assert!(!config.to_string().contains("test-only-scim-secret"));
    call(
        ctx,
        &f.admin,
        "PUT",
        &url,
        json!({"baseUrl":server.uri(),"enabled":true,"bearerToken":""}),
        200,
    )
    .await;
    url
}
async fn no_match(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/Users"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"Resources":[],"totalResults":0})),
        )
        .mount(server)
        .await;
}
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn only_confirmed_provisioning_grants_access_revocation_precedes_patch(
    ctx: &mut SchemaTestContext,
) {
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    let other = MockServer::start().await;
    let url = configure(ctx, &f, &server).await;
    let changed = json!({"enabled":true,"baseUrl":other.uri()});
    assert_eq!(
        call(ctx, &f.admin, "PUT", &url, changed, 400).await["code"],
        "EIC_SCIM_TOKEN_REQUIRED"
    );
    let assignment = f.assign(ctx).await;
    call(
        ctx,
        &f.admin,
        "PUT",
        &url,
        json!({"enabled":true,"baseUrl":other.uri(),"bearerToken":"new"}),
        400,
    )
    .await;
    assert_eq!(f.portal(ctx).await[0]["accessStatus"], "provisioning");
    let ext = format!("herald:{}:{}:{}", ctx._realm_id, f.app, f.uid);
    let mut remote =
        json!({"id":"remote","active":true,"userName":"employee@example.com","externalId":ext});
    no_match(&server).await;
    Mock::given(method("POST"))
        .and(path("/Users"))
        .and(header("authorization", "Bearer test-only-scim-secret"))
        .and(body_partial_json(json!({"externalId":ext,"active":true})))
        .respond_with(ResponseTemplate::new(201).set_body_json(&remote))
        .expect(1)
        .mount(&server)
        .await;
    run(ctx).await;
    assert_eq!(f.portal(ctx).await[0]["accessStatus"], "ready");
    let user = format!("/api/users/{}", f.uid);
    call(ctx, &f.admin, "DELETE", &user, Value::Null, 409).await;
    call(
        ctx,
        &f.admin,
        "DELETE",
        &format!("{}/assignments/{assignment}", f.base),
        Value::Null,
        204,
    )
    .await;
    assert_eq!(f.portal(ctx).await, json!([]));
    Mock::given(method("GET"))
        .and(path("/Users/remote"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&remote))
        .mount(&server)
        .await;
    call(ctx, &f.admin, "DELETE", &user, Value::Null, 409).await;
    remote["active"] = false.into();
    Mock::given(method("PATCH"))
        .and(path("/Users/remote"))
        .and(body_partial_json(
            json!({"Operations":[{"value":{"active":false}}]}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(remote))
        .expect(1)
        .mount(&server)
        .await;
    run(ctx).await;
    let links = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{url}/links"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(links["items"][0]["remoteActive"], false, "{links}");
    call(ctx, &f.admin, "DELETE", &user, Value::Null, 204).await;
    assert!(other.received_requests().await.unwrap().is_empty());
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn restore_requires_a_current_preview_even_through_legacy_update(
    ctx: &mut SchemaTestContext,
) {
    let f = Fixture::new(ctx).await;
    let assignment = f.assign(ctx).await;
    let user = format!("/api/users/{}", f.uid);
    let restore = format!("{ROOT}/users/{}/restore", f.uid);
    call(
        ctx,
        &f.admin,
        "PUT",
        &user,
        json!({"status":"forbidden"}),
        200,
    )
    .await;
    call(ctx, &f.token, "GET", PORTAL, Value::Null, 401).await;
    call(ctx, &f.admin, "PUT", &user, json!({"status":"normal"}), 409).await;
    let preview = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{restore}-preview"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(preview["requiresConfirmation"], true);
    assert_eq!(preview["retainedApps"][0]["clientAppId"], f.app);
    call(
        ctx,
        &f.admin,
        "DELETE",
        &format!("{}/assignments/{assignment}", f.base),
        Value::Null,
        204,
    )
    .await;
    let old = &preview["previewVersion"];
    call(
        ctx,
        &f.admin,
        "POST",
        &restore,
        json!({"confirmed":true,"previewVersion":old}),
        409,
    )
    .await;
    call(
        ctx,
        &f.admin,
        "PUT",
        &user,
        json!({"status":"normal","confirmRestoreAssignments":true,"previewVersion":old}),
        409,
    )
    .await;
    let current = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{restore}-preview"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(current["retainedApps"], json!([]));
    call(
        ctx,
        &f.admin,
        "POST",
        &restore,
        json!({"confirmed":true,"previewVersion":current["previewVersion"]}),
        200,
    )
    .await;
    call(ctx, &f.token, "GET", PORTAL, Value::Null, 401).await;
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn lost_create_response_recovers_by_external_id_without_another_post(
    ctx: &mut SchemaTestContext,
) {
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    let url = configure(ctx, &f, &server).await;
    f.assign(ctx).await;
    no_match(&server).await;
    Mock::given(method("POST"))
        .and(path("/Users"))
        .respond_with(ResponseTemplate::new(201).set_delay(std::time::Duration::from_secs(12)))
        .expect(1)
        .mount(&server)
        .await;
    run(ctx).await;
    let links = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{url}/links"),
        Value::Null,
        200,
    )
    .await;
    let link = &links["items"][0];
    assert_eq!(link["outcomeUnknown"], true, "{link}");
    assert_eq!(f.portal(ctx).await[0]["accessStatus"], "blocked");
    server.verify().await;
    server.reset().await;
    let row = json!({"externalId":link["externalId"],"id":"existing","userName":"employee@example.com","active":true});
    Mock::given(method("GET"))
        .and(path("/Users"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"Resources":[row],"totalResults":1})),
        )
        .expect(1)
        .mount(&server)
        .await;
    sqlx::query("UPDATE eic_scim_outbound_tasks SET next_run_at=now() WHERE link_id=$1::uuid")
        .bind(link["linkId"].as_str().unwrap())
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    run(ctx).await;
    assert_eq!(f.portal(ctx).await[0]["accessStatus"], "ready");
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn conflict_requires_explicit_binding_and_never_steals_a_remote_id(
    ctx: &mut SchemaTestContext,
) {
    use wiremock::matchers::query_param;
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    let url = configure(ctx, &f, &server).await;
    f.assign(ctx).await;
    let ext = format!("herald:{}:{}:{}", ctx._realm_id, f.app, f.uid);
    Mock::given(method("GET"))
        .and(query_param("filter", format!("externalId eq \"{ext}\"")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"Resources":[]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(query_param(
            "filter",
            "userName eq \"employee@example.com\"",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"Resources":[{"userName":"employee@example.com","id":"claimed","active":true}]}),
        ))
        .mount(&server)
        .await;
    run(ctx).await;
    let links = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{url}/links"),
        Value::Null,
        200,
    )
    .await;
    let link = &links["items"][0];
    assert_eq!(link["linkStatus"], "conflict_pending", "{links}");
    let path = format!("{url}/links/{}", link["linkId"].as_str().unwrap());
    assert_eq!(f.portal(ctx).await[0]["accessStatus"], "blocked");
    let cancelled = call(
        ctx,
        &f.admin,
        "POST",
        &format!("{path}/cancel-conflict"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(cancelled["linkStatus"], "conflict_cancelled");
    sqlx::query("INSERT INTO eic_scim_user_links(realm_id,client_app_id,user_id,external_id,remote_user_id,link_status) SELECT realm_id,$1::uuid,id,'other','claimed','ready' FROM account WHERE realm_id=$2 AND email='owner@example.com'").bind(&f.app).bind(&ctx._realm_id).execute(&ctx.app_state.pool).await.unwrap();
    let rejected = call(
        ctx,
        &f.admin,
        "POST",
        &format!("{path}/confirm-conflict"),
        json!({"expectedRemoteId":"claimed","confirmed":true}),
        409,
    )
    .await;
    assert_eq!(rejected["code"], "EIC_SCIM_REMOTE_ALREADY_LINKED");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn credential_failure_requires_retry_using_rotated_secret(ctx: &mut SchemaTestContext) {
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    let url = configure(ctx, &f, &server).await;
    f.assign(ctx).await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&server)
        .await;
    run(ctx).await;
    let links = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{url}/links"),
        Value::Null,
        200,
    )
    .await;
    let link = &links["items"][0];
    assert_eq!(link["lastErrorCode"], "SCIM_CREDENTIAL_REJECTED");
    assert_eq!(link["canRetry"], true);
    server.reset().await;
    call(
        ctx,
        &f.admin,
        "PUT",
        &url,
        json!({"enabled":true,"baseUrl":server.uri(),"bearerToken":"rotated"}),
        200,
    )
    .await;
    let row = json!({"externalId":link["externalId"],"id":"existing","userName":"employee@example.com","active":true});
    Mock::given(method("GET"))
        .and(header("authorization", "Bearer rotated"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"Resources":[row]})))
        .expect(1)
        .mount(&server)
        .await;
    call(
        ctx,
        &f.admin,
        "POST",
        &format!("{url}/links/{}/retry", link["linkId"].as_str().unwrap()),
        Value::Null,
        200,
    )
    .await;
    run(ctx).await;
    assert_eq!(f.portal(ctx).await[0]["accessStatus"], "ready");
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn late_creation_after_removal_cannot_restore_access_and_is_compensated(
    ctx: &mut SchemaTestContext,
) {
    late_creation(ctx, false).await;
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn reassignment_during_creation_never_deactivates_a_restored_account(
    ctx: &mut SchemaTestContext,
) {
    late_creation(ctx, true).await;
}
async fn late_creation(ctx: &SchemaTestContext, reassign: bool) {
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    let url = configure(ctx, &f, &server).await;
    let assignment = f.assign(ctx).await;
    no_match(&server).await;
    let mut remote = json!({"id":"late","externalId":format!("herald:{}:{}:{}",ctx._realm_id,f.app,f.uid),"userName":"employee@example.com","active":true});
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let signal = started.clone();
    let created = remote.clone();
    Mock::given(method("POST"))
        .respond_with(move |_: &wiremock::Request| {
            signal.notify_one();
            ResponseTemplate::new(201)
                .set_body_json(&created)
                .set_delay(std::time::Duration::from_secs(1))
        })
        .expect(1)
        .mount(&server)
        .await;
    let remove = async {
        tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
            .await
            .unwrap();
        call(
            ctx,
            &f.admin,
            "DELETE",
            &format!("{}/assignments/{assignment}", f.base),
            Value::Null,
            204,
        )
        .await;
        if reassign {
            f.assign(ctx).await;
        } else {
            // The deactivation reads an inactive account before the late POST
            // completes, but its response arrives after compensation is queued.
            let mut stale = remote.clone();
            stale["active"] = false.into();
            Mock::given(method("GET"))
                .and(path("/Users"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"Resources":[stale]}))
                        .set_delay(std::time::Duration::from_secs(2)),
                )
                .with_priority(1)
                .expect(1)
                .mount(&server)
                .await;
            run(ctx).await;
        }
    };
    tokio::join!(run(ctx), remove);
    let links = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{url}/links"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(
        links["items"][0]["taskOperation"],
        if reassign { "provision" } else { "deactivate" }
    );
    assert_ne!(links["items"][0]["linkStatus"], "ready");
    if !reassign {
        assert_eq!(links["items"][0]["outcomeUnknown"], true);
        assert_eq!(links["items"][0]["taskStatus"], "pending");
        assert_eq!(f.portal(ctx).await, json!([]));
    }
    server.verify().await;
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/Users"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"Resources":[remote]})))
        .expect(1)
        .mount(&server)
        .await;
    if reassign {
        run(ctx).await;
        assert_eq!(f.portal(ctx).await[0]["accessStatus"], "ready");
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        return;
    }
    remote["active"] = false.into();
    Mock::given(method("PATCH"))
        .and(path("/Users/late"))
        .and(body_partial_json(
            json!({"Operations":[{"value":{"active":false}}]}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(remote))
        .expect(1)
        .mount(&server)
        .await;
    run(ctx).await;
    let links = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{url}/links"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(links["items"][0]["linkStatus"], "deactivated");
}

async fn mock_account(server: &MockServer, remote: &Value, active: bool) {
    Mock::given(method("GET"))
        .and(path("/Users/employee"))
        .respond_with(ResponseTemplate::new(200).set_body_json(remote))
        .mount(server)
        .await;
    let mut changed = remote.clone();
    changed["active"] = active.into();
    Mock::given(method("PATCH"))
        .and(path("/Users/employee"))
        .and(body_partial_json(
            json!({"Operations":[{"value":{"active":active}}]}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(changed))
        .expect(1)
        .mount(server)
        .await;
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn partial_offboarding_retry_and_rehire_follow_current_sources(ctx: &mut SchemaTestContext) {
    use crate::tests::helpers::auth_helpers::create_admin_session_with_user;
    let mut f = Fixture::new(ctx).await;
    let one = MockServer::start().await;
    let two = MockServer::start().await;
    let group = call(
        ctx,
        &f.admin,
        "POST",
        &format!("{ROOT}/groups"),
        json!({"name":"Sales"}),
        201,
    )
    .await;
    let gid = group["id"].as_str().unwrap();
    let members = format!("{ROOT}/groups/{gid}/members");
    call(
        ctx,
        &f.admin,
        "POST",
        &members,
        json!({"userIds":[f.uid]}),
        200,
    )
    .await;
    let second=call(ctx,&f.admin,"POST","/api/client",json!({"clientId":"sales-app","name":"Sales","assignmentRequired":true,"enabled":true,"redirectUris":[]}),201).await;
    let second = second["id"].as_str().unwrap();
    let mut accounts = Vec::new();
    for (app, server) in [(&*f.app, &one), (second, &two)] {
        let base = format!("{ROOT}/apps/{app}");
        call(
            ctx,
            &f.admin,
            "PUT",
            &format!("{base}/scim-outbound"),
            json!({"baseUrl":server.uri(),"enabled":true,"bearerToken":"test-token"}),
            200,
        )
        .await;
        call(
            ctx,
            &f.admin,
            "POST",
            &format!("{base}/assignments"),
            json!({"groupIds":[gid]}),
            200,
        )
        .await;
        let remote = json!({"id":"employee","userName":"employee@example.com","active":true,"externalId":format!("herald:{}:{app}:{}",ctx._realm_id,f.uid)});
        no_match(server).await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(201).set_body_json(&remote))
            .expect(1)
            .mount(server)
            .await;
        run(ctx).await;
        accounts.push(remote);
        server.verify().await;
        server.reset().await;
    }
    f.assign(ctx).await;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM eic_scim_outbound_tasks")
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
    assert_eq!(count, 2, "overlap must not reprovision either account");
    let user = format!("/api/users/{}", f.uid);
    let lifecycle = format!("{ROOT}/users/{}", f.uid);
    call(
        ctx,
        &f.admin,
        "PUT",
        &user,
        json!({"status":"forbidden"}),
        200,
    )
    .await;
    call(ctx, &f.token, "GET", PORTAL, Value::Null, 401).await;
    mock_account(&one, &accounts[0], false).await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&two)
        .await;
    // Exhaust the failing target's retry budget in a single sweep.
    sqlx::query("UPDATE eic_scim_outbound_tasks SET max_attempts=1 WHERE operation='deactivate' AND client_app_id=$1::uuid").bind(second).execute(&ctx.app_state.pool).await.unwrap();
    let state = &ctx.app_state;
    let job = ScimOutboundJob::new(
        state.pool.clone(),
        state.jwt_secret.clone(),
        state.outbound_scim_config.clone(),
        state.browser_token_service.clone(),
    );
    sqlx::query("UPDATE eic_scim_outbound_tasks SET next_run_at=now()-interval '1 minute' WHERE client_app_id=$1::uuid AND status='pending'").bind(second).execute(&state.pool).await.unwrap();
    assert_eq!(job.run_batch(0).await.unwrap(), 0);
    assert_eq!(
        job.run_batch(50).await.unwrap(),
        2,
        "a rejected first target must not starve the next app"
    );
    let summary = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{lifecycle}/offboarding-summary"),
        Value::Null,
        200,
    )
    .await;
    let rows = summary["apps"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|v| v["downstreamAccountStatus"] == "deactivated" && v["canRetry"] == false)
    );
    let failed = rows
        .iter()
        .find(|v| v["canRetry"] == true)
        .expect("only Sales should require manual retry");
    assert_eq!(failed["clientAppId"], second);
    two.verify().await;
    two.reset().await;
    mock_account(&two, &accounts[1], false).await;
    let link = failed["scimLinkId"].as_str().unwrap();
    call(
        ctx,
        &f.admin,
        "POST",
        &format!("{ROOT}/apps/{second}/scim-outbound/links/{link}/retry"),
        Value::Null,
        200,
    )
    .await;
    run(ctx).await;
    two.verify().await;
    one.verify().await;
    one.reset().await;
    call(
        ctx,
        &f.admin,
        "DELETE",
        &format!("{members}/{}", f.uid),
        Value::Null,
        204,
    )
    .await;
    let client = format!("/api/client/{}", f.app);
    call(ctx, &f.admin, "PUT", &client, json!({"enabled":false}), 200).await;
    let preview = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{lifecycle}/restore-preview"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(preview["retainedApps"].as_array().unwrap().len(), 1);
    assert_eq!(preview["retainedApps"][0]["clientAppId"], f.app);
    call(
        ctx,
        &f.admin,
        "POST",
        &format!("{lifecycle}/restore"),
        json!({"previewVersion":preview["previewVersion"],"confirmed":true}),
        200,
    )
    .await;
    call(ctx, &f.admin, "PUT", &client, json!({"enabled":true}), 200).await;
    f.token = create_admin_session_with_user(ctx, "employee@example.com", 1800)
        .await
        .0;
    assert_eq!(f.portal(ctx).await[0]["accessStatus"], "provisioning");
    accounts[0]["active"] = false.into();
    mock_account(&one, &accounts[0], true).await;
    run(ctx).await;
    let apps = f.portal(ctx).await;
    assert_eq!(apps.as_array().unwrap().len(), 1);
    assert_eq!(apps[0]["accessStatus"], "ready");
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn last_attempt_create_conflict_classifies_the_winner_without_another_post(
    ctx: &mut SchemaTestContext,
) {
    use wiremock::matchers::query_param;
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    let url = configure(ctx, &f, &server).await;
    f.assign(ctx).await;
    sqlx::query("UPDATE eic_scim_outbound_tasks SET max_attempts=1")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    let ext = format!("herald:{}:{}:{}", ctx._realm_id, f.app, f.uid);
    let empty = ResponseTemplate::new(200).set_body_json(json!({"Resources":[]}));
    Mock::given(method("GET"))
        .and(path("/Users"))
        .respond_with(empty.clone())
        .up_to_n_times(2)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(409))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(query_param("filter", format!("externalId eq \"{ext}\"")))
        .respond_with(empty)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(query_param("filter","userName eq \"employee@example.com\"")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"Resources":[{"userName":"employee@example.com","id":"preexisting","active":true}]}))).expect(1).mount(&server).await;
    run(ctx).await;
    let links = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{url}/links"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(links["items"][0]["linkStatus"], "conflict_pending");
    assert_eq!(
        links["items"][0]["conflictSummary"]["remoteId"],
        "preexisting"
    );
    assert_eq!(links["items"][0]["taskStatus"], "paused_conflict");
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn put_fallback_rechecks_assignment_after_reading_latest_remote_resource(
    ctx: &mut SchemaTestContext,
) {
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    configure(ctx, &f, &server).await;
    let assignment = f.assign(ctx).await;
    let row = json!({"userName":"employee@example.com","id":"employee","externalId":format!("herald:{}:{}:{}",ctx._realm_id,f.app,f.uid),"active":false});
    Mock::given(method("GET"))
        .and(path("/Users"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"Resources":[row]})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(405))
        .expect(1)
        .mount(&server)
        .await;
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let signal = started.clone();
    Mock::given(method("GET"))
        .and(path("/Users/employee"))
        .respond_with(move |_: &wiremock::Request| {
            signal.notify_one();
            ResponseTemplate::new(200)
                .set_body_json(&row)
                .set_delay(std::time::Duration::from_secs(1))
        })
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&server)
        .await;
    let remove = async {
        tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
            .await
            .unwrap();
        call(
            ctx,
            &f.admin,
            "DELETE",
            &format!("{}/assignments/{assignment}", f.base),
            Value::Null,
            204,
        )
        .await;
    };
    tokio::join!(run(ctx), remove);
    server.verify().await;
    assert_eq!(f.portal(ctx).await, json!([]));
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn first_provision_waits_for_uncommitted_disable(ctx: &mut SchemaTestContext) {
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    configure(ctx, &f, &server).await;
    let mut tx = ctx.app_state.pool.begin().await.unwrap();
    sqlx::query("UPDATE account SET status=2 WHERE id=$1::uuid")
        .bind(&f.uid)
        .execute(&mut *tx)
        .await
        .unwrap();
    let assignment = f.assign(ctx);
    tokio::pin!(assignment);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(300), &mut assignment)
            .await
            .is_err()
    );
    tx.commit().await.unwrap();
    assignment.await;
    let active: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM eic_scim_user_links WHERE desired_active)")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap();
    assert!(!active);
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn reenable_repairs_superseded_intent_once_and_preserves_unknown(
    ctx: &mut SchemaTestContext,
) {
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    let url = configure(ctx, &f, &server).await;
    f.assign(ctx).await;
    call(
        ctx,
        &f.admin,
        "PUT",
        &url,
        json!({"enabled":false,"baseUrl":server.uri()}),
        200,
    )
    .await;
    sqlx::query("UPDATE eic_scim_outbound_tasks SET status='superseded',outcome_unknown=true")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    for _ in 0..2 {
        call(
            ctx,
            &f.admin,
            "PUT",
            &url,
            json!({"enabled":true,"baseUrl":server.uri()}),
            200,
        )
        .await;
    }
    let tasks: Vec<(String, bool)> = sqlx::query_as(
        "SELECT status,outcome_unknown FROM eic_scim_outbound_tasks ORDER BY intent_version",
    )
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        tasks,
        vec![("superseded".into(), true), ("pending".into(), true)]
    );
    let links = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{url}/links"),
        Value::Null,
        200,
    )
    .await;
    let link = &links["items"][0];
    assert_eq!(link["canRetry"], false);
    call(
        ctx,
        &f.admin,
        "POST",
        &format!("{url}/links/{}/retry", link["linkId"].as_str().unwrap()),
        Value::Null,
        409,
    )
    .await;
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn self_delete_preserves_the_remote_target_for_deactivation(ctx: &mut SchemaTestContext) {
    use herald_core::domain::user::UserRepository;
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    configure(ctx, &f, &server).await;
    f.assign(ctx).await;
    sqlx::query("UPDATE eic_scim_user_links SET remote_user_id='employee'")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    ctx.app_state
        .user_repository
        .anonymize_user_for_deletion(&ctx._realm_id, f.uid.parse().unwrap())
        .await
        .unwrap();
    let target:(String,String)=sqlx::query_as("SELECT l.remote_user_id,t.operation FROM eic_scim_user_links l JOIN eic_scim_outbound_tasks t ON t.link_id=l.id AND t.intent_version=l.intent_version WHERE NOT l.desired_active AND t.status='pending'").fetch_one(&ctx.app_state.pool).await.unwrap();
    assert_eq!(target, ("employee".into(), "deactivate".into()));
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn self_delete_only_compensates_possible_remote_writes(ctx: &mut SchemaTestContext) {
    use herald_core::domain::user::UserRepository;
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    configure(ctx, &f, &server).await;
    f.assign(ctx).await;
    for (i, task, unknown) in [(1, "in_progress", false), (2, "pending", true)] {
        let (_, uid) = crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            &format!("employee{i}@example.com"),
            1800,
        )
        .await;
        call(
            ctx,
            &f.admin,
            "POST",
            &format!("{}/assignments", f.base),
            json!({"userIds":[uid]}),
            200,
        )
        .await;
        sqlx::query("UPDATE eic_scim_outbound_tasks SET status=$2,outcome_unknown=$3 WHERE user_id=$1::uuid")
            .bind(&uid).bind(task).bind(unknown).execute(&ctx.app_state.pool).await.unwrap();
        ctx.app_state
            .user_repository
            .anonymize_user_for_deletion(&ctx._realm_id, uid.parse().unwrap())
            .await
            .unwrap();
    }
    ctx.app_state
        .user_repository
        .anonymize_user_for_deletion(&ctx._realm_id, f.uid.parse().unwrap())
        .await
        .unwrap();
    let rows: Vec<(String, Option<String>, Option<bool>)> = sqlx::query_as(
        "SELECT l.link_status,t.operation,t.outcome_unknown FROM eic_scim_user_links l
         LEFT JOIN eic_scim_outbound_tasks t ON t.link_id=l.id AND t.intent_version=l.intent_version
         ORDER BY (l.user_id=$1::uuid) DESC",
    )
    .bind(&f.uid)
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();
    assert_eq!(rows[0], ("deactivated".into(), None, None));
    assert_eq!(rows.len(), 3);
    for row in &rows[1..] {
        assert_eq!(
            *row,
            ("deactivating".into(), Some("deactivate".into()), Some(true))
        );
    }
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn disabled_app_with_paused_scim_is_retained_but_not_immediately_ready(
    ctx: &mut SchemaTestContext,
) {
    let f = Fixture::new(ctx).await;
    let server = MockServer::start().await;
    let url = configure(ctx, &f, &server).await;
    f.assign(ctx).await;
    call(
        ctx,
        &f.admin,
        "PUT",
        &format!("/api/users/{}", f.uid),
        json!({"status":"forbidden"}),
        200,
    )
    .await;
    call(
        ctx,
        &f.admin,
        "PUT",
        &url,
        json!({"enabled":false,"baseUrl":server.uri()}),
        200,
    )
    .await;
    call(
        ctx,
        &f.admin,
        "PUT",
        &format!("/api/client/{}", f.app),
        json!({"enabled":false}),
        200,
    )
    .await;
    let restore = format!("{ROOT}/users/{}/restore", f.uid);
    let preview = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{restore}-preview"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(preview["retainedApps"][0]["restoreAction"], "app_disabled");
    let result = call(
        ctx,
        &f.admin,
        "POST",
        &restore,
        json!({"previewVersion":preview["previewVersion"],"confirmed":true}),
        200,
    )
    .await;
    assert_eq!(result["immediateReadyAppCount"], 0);
    assert_eq!(result["scimReactivatingAppCount"], 0);
}
