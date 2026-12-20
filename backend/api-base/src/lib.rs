// Lint ratchet (2026-12 cleanup): both lints are fixed to zero in this
// crate's non-test code; test code is exempt because clippy has no
// allow-in-tests switch for them. CI's -D warnings now blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]
// Inline #[cfg(test)] modules legitimately println! diagnostics.
#![cfg_attr(test, allow(clippy::print_stdout, clippy::print_stderr))]

pub mod application;
pub mod config;
