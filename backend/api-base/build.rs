// A build script's job is to fail the build loudly on unrecoverable errors.
#![allow(clippy::panic)]

// Fetches the disposable-email blocklist from a pinned upstream commit, sha256-verified so builds stay
// byte-identical (not stored in the repo; used via include_str! in http/auth/util.rs). Bump = update the two
// constants; HERALD_DISPOSABLE_LIST_URL may serve a mirror (still hash-verified).
// Source: https://github.com/disposable-email-domains/disposable-email-domains (CC0 1.0).

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use sha2::{Digest, Sha256};

const UPSTREAM_COMMIT_SHA: &str = "aa6cbc8922833cbf384e3204fba01bb2ad6d8177";
const EXPECTED_SHA256: &str = "5052d5eebd1b8907738dbbf3f1f4cd961593c14f44435674bc6d8a34986009a7";

fn shared_cache_path() -> Option<PathBuf> {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .ok()?;
    Some(
        PathBuf::from(home)
            .join(".cargo")
            .join("herald-build-cache")
            .join(format!(
                "disposable_email_blocklist-{}.conf",
                &EXPECTED_SHA256[..16]
            )),
    )
}

fn matches_expected_sha256(bytes: &[u8]) -> bool {
    hex::encode(Sha256::digest(bytes)) == EXPECTED_SHA256
}

fn main() {
    // Refetch only when the pin (this file) or mirror override changes; source edits must not trigger network I/O.
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HERALD_DISPOSABLE_LIST_URL");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let dest = out_dir.join("disposable_email_blocklist.conf");

    if let Ok(cached) = fs::read(&dest)
        && matches_expected_sha256(&cached)
    {
        return; // pinned copy already fetched by an earlier build
    }

    // Shared cache serves downloads from ANY earlier build fingerprint.
    if let Some(shared) = shared_cache_path()
        && let Ok(cached) = fs::read(&shared)
        && matches_expected_sha256(&cached)
    {
        fs::write(&dest, cached).expect("failed to write the blocklist into OUT_DIR");
        return;
    }

    // An exported-but-empty override (CI rendering an unset variable) must fall back to the pinned URL, not fail the fetch.
    let url = std::env::var("HERALD_DISPOSABLE_LIST_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            format!(
                "https://raw.githubusercontent.com/disposable-email-domains/disposable-email-domains/{UPSTREAM_COMMIT_SHA}/disposable_email_blocklist.conf"
            )
        });

    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .build();
    let body = agent
        .get(&url)
        .call()
        .unwrap_or_else(|error| {
            panic!(
                "failed to download the disposable-email blocklist from {url}: {error}; \
                 set HERALD_DISPOSABLE_LIST_URL to a reachable mirror or check the network"
            )
        })
        .into_string()
        .unwrap_or_else(|error| {
            panic!("failed to read the disposable-email blocklist response: {error}")
        });

    let actual = hex::encode(Sha256::digest(body.as_bytes()));
    assert_eq!(
        actual, EXPECTED_SHA256,
        "downloaded disposable-email blocklist does not match the pinned content \
         (expected sha256 {EXPECTED_SHA256}, got {actual})"
    );

    // Seed the shared cache best-effort so later build fingerprints never re-download.
    if let Some(shared) = shared_cache_path()
        && let Some(parent) = shared.parent()
        && fs::create_dir_all(parent).is_ok()
    {
        let _ = fs::write(&shared, &body);
    }
    fs::write(&dest, body).expect("failed to write the blocklist into OUT_DIR");
}
