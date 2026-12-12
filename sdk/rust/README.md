# herald-sdk

Rust SDK for [Herald](https://github.com/timzaak/herald) — a multi-tenant authentication, authorization, billing & points system.

## Features

- **Permission checking** with built-in caching and token-based invalidation
- **Organization authorization** — create/delete organizations, manage memberships, check per-organization permissions, and list user organizations
- **Subscription management** — get subscription details with `entitlement_key`
- **Points system** — check balance, consume points with idempotency support
- **User attributes** — read every declared realm attribute with a user's values, merge-write values
- Async/await native, built on `reqwest`, with an optional per-client HTTP timeout (`with_http_timeout`)

## Usage

```rust
use herald_sdk::{Client, PermissionCheckRequest, Rule};
use std::time::Duration;

#[tokio::main]
async fn main() {
    let client = Client::new(
        "https://your-herald-instance.com".to_string(),
        "your-api-key".to_string(),
        Some(Duration::from_secs(300)), // cache TTL
    );

    // Check permission
    let resp = client.check_permission(PermissionCheckRequest {
        access_token: "user-token".to_string(),
        rules: vec![Rule {
            resource: "document".to_string(),
            action: "read".to_string(),
        }],
    }).await.unwrap();

    println!("allowed: {}", resp.allowed);
    // On a denial, `resp.error` separates an unusable token (`token_not_found`,
    // `invalid_token`) from a denied rule (no `error`).

    // Get subscription
    let sub = client.get_subscription("realm-id", "client-app-id").await.unwrap();
    println!("subscription status: {}", sub.status);

    // Check points balance
    let balance = client.get_balance("realm-id", "user-id").await.unwrap();
    println!("balance: {}", balance.balance);

    // Get a single points transaction by ID
    let tx = client.get_transaction("realm-id", "transaction-id").await.unwrap();
    println!("type: {}, balanceAfter: {}", tx.transaction_type, tx.balance_after);

    // Consume points. `client_app_id` is the client app's UUID `id` (as
    // returned by `create_client_app` / `list_client_apps`), not its `client_id`.
    let result = client.consume_points(
        "realm-id",
        "user-id",
        "client-app-uuid",
        100,
        Some("Purchase item X".to_string()),
        Some("idempotency-key-123".to_string()),
    ).await.unwrap();
    // One transaction per affected Credit Bucket; length 1 for single-pool.
    let primary = &result.transactions[0];
    println!("correlationId: {}", result.correlation_id);
    println!("remaining balance: {}", primary.balance_after);

    // User attributes: reads return every DECLARED attribute of the realm
    // with the user's values (visibility flags never filter this
    // permission-granted surface — your API Key's users.view/user.manage
    // is the gate). Writes are merge semantics: provided keys replace,
    // omitted keys stay untouched, and the call is all-or-nothing.
    let attrs = client.get_user_attributes("realm-id", "user-id").await.unwrap();
    for entry in &attrs.attributes {
        println!("{}: {:?}", entry.name, entry.values);
    }

    use herald_sdk::{SetUserAttributesRequest, UserAttributeValue};
    use std::collections::BTreeMap;
    let mut attributes = BTreeMap::new();
    attributes.insert("plan".to_string(), UserAttributeValue::Single("pro".to_string()));
    attributes.insert(
        "tags".to_string(),
        UserAttributeValue::Multiple(vec!["vip".to_string(), "beta".to_string()]),
    );
    let written = client
        .set_user_attributes("realm-id", "user-id", SetUserAttributesRequest { attributes })
        .await
        .unwrap();
    println!("plan now: {:?}", written.attributes[0].values);
    // A rejected write fails with `Error::ApiError { status: 400, .. }` whose
    // message is the RAW response body — it names the attribute and carries
    // the error code (`attribute_undeclared` for an undeclared name,
    // `attribute_validation_failed` with per-field details for an invalid
    // value). The SDK performs no client-side allow-list: the server is the
    // single gate, and the rejection is loud, never silently dropped.
}
```

## License

Apache-2.0
