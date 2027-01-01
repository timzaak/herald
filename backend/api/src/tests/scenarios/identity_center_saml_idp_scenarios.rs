use super::identity_center_assignment_scenarios::*;
use samael::{
    AuthnRequestBindingExt, CertificateParams, ExpectedRequest, IdentityProvider, KeySpec,
    PrivateKey, ServiceProvider,
};
const ENTITY: &str = "https://sp.example";
const ACS: &str = "https://sp.example/acs";

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn rotation_preserves_pairwise_subject_and_signed_requests_are_single_use(
    ctx: &mut SchemaTestContext,
) {
    let f = Fixture::new(ctx).await;
    f.assign(ctx).await;
    let idp = format!("{ROOT}/saml-idp");
    let config = call(ctx, &f.admin, "GET", &idp, Value::Null, 200).await;
    let r = &ctx._realm_id;
    let sso = config["ssoRedirectUrl"].as_str().unwrap();
    let old = config["activeCertificate"]["id"].as_str().unwrap();
    let signer = IdentityProvider::with_self_signed(
        PrivateKey::generate(KeySpec::Rsa2048).unwrap(),
        &CertificateParams::new("SP", 365),
    )
    .unwrap();
    let payload = json!({"enabled":true,"spEntityId":ENTITY,"acsUrl":ACS,"spSigningCertificatesPem":[signer.certificate().to_pem().unwrap()],"requestEmail":true});
    call(
        ctx,
        &f.admin,
        "PUT",
        &format!("{}/saml-sp", f.base),
        payload.clone(),
        200,
    )
    .await;
    let mut subject = None;
    for stage in 0..6 {
        // A replacement SP gets a distinct subject and grant even when the app is reused.
        let entity = if stage == 4 {
            "https://replacement.example"
        } else {
            ENTITY
        };
        if stage >= 4 {
            let mut cfg = payload.clone();
            cfg["spEntityId"] = entity.into();
            call(
                ctx,
                &f.admin,
                "PUT",
                &format!("{}/saml-sp", f.base),
                cfg,
                200,
            )
            .await;
        } else if stage > 0 {
            let action = ["", "standby", "activate-standby", old][stage];
            let method = if stage == 3 { "DELETE" } else { "POST" };
            let next = call(
                ctx,
                &f.admin,
                method,
                &format!("{idp}/certificates/{action}"),
                json!({"confirmed":true}),
                200,
            )
            .await;
            assert_eq!(next["activeCertificate"]["id"] == old, stage == 1);
        }
        let xml = call(
            ctx,
            "",
            "GET",
            &format!("/api/saml/idp/{r}/metadata"),
            Value::Null,
            200,
        )
        .await;
        let xml = xml.as_str().unwrap();
        assert_eq!(
            xml.matches("X509Certificate>").count(),
            if matches!(stage, 1 | 2) { 4 } else { 2 }
        );
        let sp = ServiceProvider::builder(entity, ACS)
            .build_with_idp(xml.parse().unwrap())
            .unwrap();
        let mut req = sp.make_authn_request(sso).unwrap();
        req.name_id_policy = None;
        req.force_authn = Some(false);
        let sign = |relay: &str| {
            let signed = req
                .signed_redirect(relay, signer.credentials().private_key())
                .unwrap();
            format!(
                "/api/saml/idp/{r}/sso?{}",
                signed.split_once('?').unwrap().1
            )
        };
        let relay = "x".repeat(80);
        let path = sign(&relay);
        if stage == 0 {
            let weak = path.replace("rsa-sha256", "rsa-sha1");
            assert_ne!(weak, path);
            assert_eq!(
                call(ctx, "", "GET", &weak, Value::Null, 400).await["code"],
                "EIC_SAML_SIGNATURE_INVALID"
            );
            sqlx::query("INSERT INTO realm(id,name) VALUES('other','Other')")
                .execute(&ctx.app_state.pool)
                .await
                .unwrap();
            let foreign = path.replace(&format!("/idp/{r}/"), "/idp/other/");
            assert_eq!(
                call(ctx, "", "GET", &foreign, Value::Null, 403).await["code"],
                "EIC_SAML_SP_UNTRUSTED"
            );
            let unsigned = path.split("&SigAlg").next().unwrap();
            assert!(
                call(ctx, "", "GET", unsigned, Value::Null, 302)
                    .await
                    .as_str()
                    .unwrap()
                    .contains("EIC_SAML_REQUEST_UNSIGNED")
            );
            call(
                ctx,
                "",
                "GET",
                &path.replace(&relay, "tampered"),
                Value::Null,
                400,
            )
            .await;
            call(
                ctx,
                "",
                "GET",
                &path.replace(&relay, &"x".repeat(81)),
                Value::Null,
                400,
            )
            .await;
        }
        let loc = call(ctx, "", "GET", &path, Value::Null, 302).await;
        let tx = loc.as_str().unwrap().split_once("tx=").unwrap().1;
        assert!(
            call(ctx, "", "GET", &path, Value::Null, 302)
                .await
                .as_str()
                .unwrap()
                .contains("EIC_SAML_REQUEST_REPLAYED")
        );
        let pending = format!("/api/auth/{r}/saml-idp/transactions/{tx}");
        let probe = call(ctx, &f.token, "GET", &pending, Value::Null, 200).await;
        assert_eq!(
            probe["disclosureConfirmationRequired"],
            matches!(stage, 0 | 4),
            "{probe}"
        );
        let decision = format!("{pending}/decision");
        let approved = json!({"approved":true});
        let result = call(ctx, &f.token, "POST", &decision, approved.clone(), 200).await;
        let form = &result["formPost"];
        assert_eq!(form["relayState"], relay);
        assert_eq!(form["acsUrl"], ACS);
        let verified = sp
            .parse_post_response(
                form["samlResponse"].as_str().unwrap(),
                ExpectedRequest::One(&req.id),
            )
            .unwrap();
        assert!(verified.assertion_was_signed() && verified.response_was_signed());
        assert!(
            verified
                .subject_name_id_format()
                .unwrap()
                .ends_with(":persistent")
        );
        let name = verified.subject_name_id().unwrap();
        assert_ne!(name, f.uid);
        if stage == 4 {
            assert_ne!(subject.as_deref(), Some(name));
        } else {
            assert_eq!(subject.get_or_insert_with(|| name.to_owned()), name);
        }
        call(ctx, &f.token, "POST", &decision, approved, 409).await;
    }
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT private_key_ciphertext IS NULL FROM eic_saml_idp_certificates WHERE id=$1::uuid"
        )
        .bind(old)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    );
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn disclosure_is_bound_to_employee_attributes_and_sp_configuration(
    ctx: &mut SchemaTestContext,
) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use samael::ToXml;
    let mut f = Fixture::new(ctx).await;
    let assignment = f.assign(ctx).await;
    let idp = call(
        ctx,
        &f.admin,
        "GET",
        &format!("{ROOT}/saml-idp"),
        Value::Null,
        200,
    )
    .await;
    let r = &ctx._realm_id;
    let sso = idp["ssoRedirectUrl"].as_str().unwrap();
    let signer = IdentityProvider::with_self_signed(
        PrivateKey::generate(KeySpec::Rsa2048).unwrap(),
        &CertificateParams::new("SP", 365),
    )
    .unwrap();
    let metadata = call(
        ctx,
        "",
        "GET",
        &format!("/api/saml/idp/{r}/metadata"),
        Value::Null,
        200,
    )
    .await;
    let sp = ServiceProvider::builder(ENTITY, ACS)
        .signing_credentials(signer.credentials().clone())
        .build_with_idp(metadata.as_str().unwrap().parse().unwrap())
        .unwrap();
    let xml = sp.metadata().unwrap().to_xml().unwrap();
    let parsed = call(
        ctx,
        &f.admin,
        "POST",
        &format!("{ROOT}/saml-sp/parse-metadata"),
        json!({"metadataXml":xml}),
        200,
    )
    .await;
    assert_eq!(parsed["spEntityId"], ENTITY);
    assert_eq!(parsed["selectedAcsUrl"], ACS);
    let cfg = format!("{}/saml-sp", f.base);
    sqlx::query("UPDATE account SET email_verified=false WHERE id=$1::uuid")
        .bind(&f.uid)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    let mut payload = json!({"enabled":true,"spEntityId":ENTITY,"acsUrl":ACS,"spSigningCertificatesPem":[signer.certificate().to_pem().unwrap()],"sourceMetadataXml":xml,"requestEmail":true});
    call(ctx, &f.admin, "PUT", &cfg, payload.clone(), 200).await;
    let signed = |req: &samael::AuthnRequest| {
        let url = req
            .signed_redirect("state", signer.credentials().private_key())
            .unwrap();
        format!("/api/saml/idp/{r}/sso?{}", url.split_once('?').unwrap().1)
    };
    let request = || {
        let mut req = sp.make_authn_request(sso).unwrap();
        req.name_id_policy = None;
        req.force_authn = Some(false);
        req
    };
    let mut invalid = request();
    invalid.assertion_consumer_service_url = Some("https://wrong.example/acs".into());
    assert_eq!(
        call(ctx, "", "GET", &signed(&invalid), Value::Null, 400).await["code"],
        "EIC_SAML_ACS_MISMATCH"
    );
    invalid = request();
    invalid.issue_instant = samael::Timestamp::from_second(1).unwrap();
    assert_eq!(
        call(ctx, "", "GET", &signed(&invalid), Value::Null, 400).await["code"],
        "EIC_SAML_REQUEST_EXPIRED"
    );
    for case in [
        "passive",
        "force",
        "denied",
        "placeholder",
        "attribute_changed",
        "approved",
        "expanded",
        "passive_policy_change",
        "switched_user",
        "config_changed",
        "revoked",
    ] {
        let mut req = request();
        if case == "placeholder" {
            sqlx::query("UPDATE account SET email='generated@facebook.placeholder',email_verified=true WHERE id=$1::uuid").bind(&f.uid).execute(&ctx.app_state.pool).await.unwrap();
        }
        req.is_passive = Some(case.starts_with("passive"));
        req.force_authn = Some(case == "force");
        let loc = call(ctx, "", "GET", &signed(&req), Value::Null, 302).await;
        let url = url::Url::parse(loc.as_str().unwrap()).unwrap();
        let tx = url.query_pairs().find(|(k, _)| k == "tx").unwrap().1;
        let path = format!("/api/auth/{r}/saml-idp/transactions/{tx}");
        let p = call(ctx, &f.token, "GET", &path, Value::Null, 200).await;
        let decision = format!("{path}/decision");
        let approve = json!({"approved":true});
        match case {
            "passive" => {
                assert_eq!(p["status"], "passive_error");
                let xml = String::from_utf8(
                    STANDARD
                        .decode(p["passiveErrorForm"]["samlResponse"].as_str().unwrap())
                        .unwrap(),
                )
                .unwrap();
                assert!(xml.contains("NoPassive") && xml.contains("SignatureValue"));
            }
            "passive_policy_change" => {
                assert_eq!(p["status"], "ready_to_decide");
                sqlx::query("UPDATE client_app SET require_mfa=true WHERE id=$1::uuid")
                    .bind(&f.app)
                    .execute(&ctx.app_state.pool)
                    .await
                    .unwrap();
                let result = call(ctx, &f.token, "POST", &decision, approve.clone(), 200).await;
                assert_eq!(result["status"], "passive_error");
                let xml = String::from_utf8(
                    STANDARD
                        .decode(result["formPost"]["samlResponse"].as_str().unwrap())
                        .unwrap(),
                )
                .unwrap();
                assert!(xml.contains("NoPassive") && xml.contains("SignatureValue"));
                call(ctx, &f.token, "POST", &decision, approve, 409).await;
                sqlx::query("UPDATE client_app SET require_mfa=false WHERE id=$1::uuid")
                    .bind(&f.app)
                    .execute(&ctx.app_state.pool)
                    .await
                    .unwrap();
            }
            "force" => {
                assert_eq!(p["reauthRequired"], true);
                call(ctx, &f.token, "POST", &decision, approve, 403).await;
            }
            "placeholder" => {
                assert_eq!(p["disclosureAttributes"][1]["willSend"], false);
                call(
                    ctx,
                    &f.token,
                    "POST",
                    &decision,
                    json!({"approved":false}),
                    200,
                )
                .await;
                sqlx::query("UPDATE account SET email='employee@example.com',email_verified=false WHERE id=$1::uuid").bind(&f.uid).execute(&ctx.app_state.pool).await.unwrap();
            }
            "denied" => {
                assert_eq!(p["disclosureAttributes"][1]["willSend"], false);
                let denied = call(
                    ctx,
                    &f.token,
                    "POST",
                    &decision,
                    json!({"approved":false}),
                    200,
                )
                .await;
                assert_eq!(denied["status"], "denied");
                assert!(denied["formPost"].is_null());
            }
            "attribute_changed" => {
                assert_eq!(p["disclosureConfirmationRequired"], true);
                sqlx::query("UPDATE account SET email_verified=true WHERE id=$1::uuid")
                    .bind(&f.uid)
                    .execute(&ctx.app_state.pool)
                    .await
                    .unwrap();
                call(ctx, &f.token, "POST", &decision, approve, 409).await;
                sqlx::query("UPDATE account SET email_verified=false WHERE id=$1::uuid")
                    .bind(&f.uid)
                    .execute(&ctx.app_state.pool)
                    .await
                    .unwrap();
                call(ctx, &f.token, "GET", &path, Value::Null, 409).await;
            }
            "approved" => {
                use herald_core::domain::{
                    authentication::{AuthMethod, BrowserTokenService},
                    client::ports::ClientService,
                    user::UserRepository,
                };
                let state = &ctx.app_state;
                let employee = state
                    .user_repository
                    .get_user_by_id(f.uid.parse().unwrap())
                    .await
                    .unwrap();
                for (client, status) in [("managed-app", 403), (&*ctx._client_id, 200)] {
                    let app = state
                        .service
                        .client_service()
                        .get_client_app_by_client_id(r, client)
                        .await
                        .unwrap();
                    let token = state
                        .browser_token_service
                        .create_token_family_with_auth_method(
                            &employee,
                            &app,
                            None,
                            None,
                            AuthMethod::Password,
                        )
                        .await
                        .unwrap()
                        .access_token;
                    call(ctx, &token, "GET", &path, Value::Null, status).await;
                    if status == 403 {
                        call(ctx, &token, "POST", &decision, approve.clone(), 403).await;
                    } else {
                        f.token = token;
                    }
                }
                let result = call(ctx, &f.token, "POST", &decision, approve, 200).await;
                let xml = STANDARD
                    .decode(result["formPost"]["samlResponse"].as_str().unwrap())
                    .unwrap();
                assert!(
                    !String::from_utf8(xml)
                        .unwrap()
                        .contains("employee@example.com")
                );
                sqlx::query("UPDATE account SET email_verified=true WHERE id=$1::uuid")
                    .bind(&f.uid)
                    .execute(&ctx.app_state.pool)
                    .await
                    .unwrap();
            }
            "expanded" => {
                assert_eq!(p["disclosureConfirmationRequired"], true);
                assert_eq!(p["disclosureAttributes"][1]["willSend"], true);
                call(ctx, &f.token, "POST", &decision, approve, 200).await;
            }
            "switched_user" => {
                let (other, uid) =
                    crate::tests::helpers::auth_helpers::create_admin_session_with_user(
                        ctx,
                        "other@example.com",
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
                call(ctx, &other, "POST", &decision, approve.clone(), 409).await;
                call(ctx, &f.token, "POST", &decision, approve, 409).await;
            }
            "config_changed" => {
                assert_eq!(p["disclosureConfirmationRequired"], false);
                payload["requestDisplayName"] = true.into();
                call(ctx, &f.admin, "PUT", &cfg, payload.clone(), 200).await;
                call(ctx, &f.token, "POST", &decision, approve, 409).await;
            }
            _ => {
                call(
                    ctx,
                    &f.admin,
                    "DELETE",
                    &format!("{}/assignments/{assignment}", f.base),
                    Value::Null,
                    204,
                )
                .await;
                call(ctx, &f.token, "POST", &decision, approve, 403).await;
            }
        }
    }
}
