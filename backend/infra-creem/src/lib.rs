// Lint ratchet: fixed to zero in non-test code; test exempt (no allow-in-tests switch).
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]

mod client;
mod models;

#[cfg(test)]
mod client_test;

pub use client::CreemClient;
pub use models::*;
