// Lint ratchet: fixed to zero in non-test code; test exempt (no allow-in-tests switch).
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]

//! Self-contained WeChat Pay v3 client built on the pure-Rust crypto stack —
//! no openssl, no third-party WeChat SDK (DEC-wechat-support-004). Fulfilment,
//! idempotency and credential storage stay in the unified billing pipeline;
//! this crate only speaks the v3 protocol.

pub mod client;
pub mod error;
pub mod models;
pub mod platform_certs;
pub mod signing;

pub use client::{EncryptedResource, WechatPayClient};
pub use error::WechatPayError;
pub use models::{
    CreateOrderResult, CreateOrderScene, DecryptedResource, JsapiParams, PlatformCert,
    ResourceAmount, WechatPayConfig, generate_out_trade_no,
};
pub use platform_certs::PlatformCertCache;
