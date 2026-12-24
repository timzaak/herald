// Lint ratchet: fixed to zero in non-test code; tests exempt (no allow-in-tests switch); CI -D warnings blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]
// Inline #[cfg(test)] modules legitimately println! diagnostics.
#![cfg_attr(test, allow(clippy::print_stdout, clippy::print_stderr))]

pub mod application;
pub mod config;
