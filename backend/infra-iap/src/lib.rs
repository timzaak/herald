// Lint ratchet: fixed to zero in non-test code; test exempt (no allow-in-tests switch).
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]

pub mod apple;
pub mod error;
pub mod google;

#[cfg(test)]
pub(crate) mod test_util;

pub use apple::models::Environment as AppleEnvironment;
pub use apple::server_api_client::AppleServerApiClient;
pub use apple::verifier::{APPLE_ROOT_CA_G3, AppleVerifier};
pub use error::IapError;
pub use google::developer_api_client::GoogleDeveloperClient;
pub use google::models::{ProductPurchase, SubscriptionPurchaseV2, VoidedPurchasesList};
pub use google::service_account::{GOOGLE_TOKEN_URI, GoogleServiceAccountAuth, PLAY_DEV_SCOPE};
