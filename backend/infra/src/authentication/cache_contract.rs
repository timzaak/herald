use super::memory_backend_tests::{fixture_client_app, fixture_user};
use super::*;

#[tokio::test]
async fn redis() {
    check(BrowserTokenStore::Redis(
        browser_token_tests::browser_token_service().await,
    ))
    .await;
}

#[tokio::test]
async fn memory() {
    check(BrowserTokenStore::Memory(MemoryBrowserTokenService::new())).await;
}

async fn check(store: BrowserTokenStore) {
    let user = fixture_user();
    let client = fixture_client_app(true);
    let issue = || store.create_first_party_token_family(&user, &client, None, None);
    // A transfer must revoke this app across rotations without ending the portal session.
    let other = fixture_client_app(true);
    let portal = store
        .create_first_party_token_family(&user, &other, None, None)
        .await
        .unwrap();
    let first = issue().await.unwrap();
    let weak = store
        .lookup_access_token(&first.access_token)
        .await
        .unwrap()
        .unwrap();
    assert!(!weak.mfa_verified);
    store
        .mark_family_mfa_verified(weak.family_id, Some(chrono::Utc::now()))
        .await
        .unwrap();
    assert!(
        store
            .lookup_access_token(&first.access_token)
            .await
            .unwrap()
            .unwrap()
            .mfa_verified
    );
    let rotated = store.refresh(&first.refresh_token).await.unwrap();
    assert!(
        store
            .lookup_access_token(&rotated.access_token)
            .await
            .unwrap()
            .unwrap()
            .mfa_verified
    );
    store
        .revoke_user_client_families(&user.id.to_string(), client.id)
        .await
        .unwrap();
    assert!(
        store
            .lookup_access_token(&rotated.access_token)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.refresh(&rotated.refresh_token).await.unwrap_err(),
        RefreshError::Invalid
    );
    assert!(
        !store
            .lookup_access_token(&portal.access_token)
            .await
            .unwrap()
            .unwrap()
            .mfa_verified
    );
    let survivor = store.refresh(&portal.refresh_token).await.unwrap();
    store
        .revoke_family(
            store
                .lookup_access_token(&survivor.access_token)
                .await
                .unwrap()
                .unwrap()
                .family_id,
        )
        .await
        .unwrap();

    let tokens = issue().await.unwrap();
    let access = store
        .lookup_access_token(&tokens.access_token)
        .await
        .unwrap()
        .unwrap();
    store.revoke_family(access.family_id).await.unwrap();
    assert!(
        store
            .lookup_access_token(&tokens.access_token)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.refresh(&tokens.refresh_token).await.unwrap_err(),
        RefreshError::Invalid
    );

    // Concurrent use must produce one rotation and one replay. Even the winner's
    // successor must be unusable once replay revokes the whole family.
    let tokens = issue().await.unwrap();
    let rotate = || store.refresh(&tokens.refresh_token);
    let winner = match tokio::join!(rotate(), rotate()) {
        (Ok(tokens), Err(RefreshError::ReuseDetected))
        | (Err(RefreshError::ReuseDetected), Ok(tokens)) => tokens,
        _ => panic!("expected one rotation and one replay"),
    };
    assert!(
        store
            .lookup_access_token(&winner.access_token)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.refresh(&winner.refresh_token).await.unwrap_err(),
        RefreshError::Invalid
    );

    // revoke_user_families_except: the kept family survives because its recorded
    // epoch advances WITH the bump, sibling families die. Both backends must
    // agree — the kept-family advance runs as one atomic step (Redis FCALL / flow_guard).
    let keep = issue().await.unwrap();
    let sibling = issue().await.unwrap();
    let keep_family_id = store
        .lookup_access_token(&keep.access_token)
        .await
        .unwrap()
        .unwrap()
        .family_id;
    store
        .revoke_user_families_except(&user.id.to_string(), keep_family_id)
        .await
        .unwrap();
    // Pre-bump access-token records embed the mint-time epoch; the kept family
    // must survive the bump with them (not only post-rotation tokens).
    assert!(
        store
            .lookup_access_token(&keep.access_token)
            .await
            .unwrap()
            .is_some(),
        "the kept family's pre-bump access tokens must survive the epoch bump"
    );
    let rotated = store.refresh(&keep.refresh_token).await.unwrap();
    assert!(
        store
            .lookup_access_token(&rotated.access_token)
            .await
            .unwrap()
            .is_some(),
        "the kept family must survive its own epoch bump"
    );
    assert!(
        store
            .lookup_access_token(&sibling.access_token)
            .await
            .unwrap()
            .is_none(),
        "sibling families must be revoked"
    );
    assert_eq!(
        store.refresh(&sibling.refresh_token).await.unwrap_err(),
        RefreshError::Invalid
    );

    for external in [false, true] {
        check_mcp(&store, &user, &client, external).await;
    }
}

async fn check_mcp(store: &BrowserTokenStore, user: &User, client: &ClientApp, external: bool) {
    let audience = "https://resource.example/mcp";
    let token = if external {
        store
            .create_external_mcp_token_family(
                user,
                client.id,
                None,
                audience,
                vec!["read".into()],
                7,
                Some(client.mcp_token_generation),
                None,
                None,
            )
            .await
            .unwrap()
            .refresh_token
    } else {
        store
            .create_mcp_token_family(
                user,
                client,
                audience,
                HashSet::from([CredentialScope::McpProfileRead]),
                None,
                None,
            )
            .await
            .unwrap()
            .refresh_token
    };
    assert_eq!(
        store.refresh(&token).await.unwrap_err(),
        RefreshError::Invalid
    );
    let current = store.lookup_refresh_context(&token).await.unwrap().unwrap();
    let family = store
        .lookup_refresh_family(current.family_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(family.external_family, external);
    let binding = RefreshBinding {
        realm_id: user.realm_id.clone(),
        client_app_id: client.id,
        audience: audience.into(),
        mcp_token_generation: if external {
            7
        } else {
            client.mcp_token_generation
        },
    };
    let rotate = async |binding: &RefreshBinding| {
        if external {
            store
                .refresh_external_mcp(&token, &current, &family, binding)
                .await
                .map(|s| s.refresh_token)
        } else {
            store
                .refresh_mcp(&token, &current, &family, binding)
                .await
                .map(|s| s.refresh_token)
        }
    };
    // Mismatched bindings must fail without burning the valid refresh token.
    for wrong in [
        RefreshBinding {
            realm_id: "other".into(),
            ..binding.clone()
        },
        RefreshBinding {
            client_app_id: Uuid::now_v7(),
            ..binding.clone()
        },
        RefreshBinding {
            audience: "other".into(),
            ..binding.clone()
        },
        RefreshBinding {
            mcp_token_generation: binding.mcp_token_generation + 1,
            ..binding.clone()
        },
    ] {
        assert_eq!(rotate(&wrong).await.unwrap_err(), RefreshError::Invalid);
    }
    let next = rotate(&binding).await.unwrap();
    let successor = store.lookup_refresh_context(&next).await.unwrap().unwrap();
    assert_eq!(successor.family_id, current.family_id);
    assert!(!successor.revoked);
    assert_eq!(
        rotate(&binding).await.unwrap_err(),
        RefreshError::ReuseDetected
    );
    assert!(
        store
            .lookup_refresh_context(&next)
            .await
            .unwrap()
            .unwrap()
            .revoked
    );
}
