//! [`Client::new`] works on a host with no certificate store, such as a
//! `FROM scratch` container: its roots are compiled in. So does the client of
//! its own that a [`Federation`] has.
//!
//! Linux only: elsewhere the platform's store can't be hidden from a process.
#![cfg(all(target_os = "linux", feature = "client", feature = "rustls-tls"))]

use std::process::Command;

use misanthropic::{Client, Federation, federation::IdentityToken};

/// Set in the child, whose system certificate store is hidden.
const CHILD: &str = "MISANTHROPIC_TEST_NO_SYSTEM_CERTS";

#[test]
fn a_client_builds_without_system_certificates() {
    if std::env::var_os(CHILD).is_some() {
        // The control: reqwest's own default does need the store.
        assert!(
            reqwest::Client::builder().build().is_err(),
            "the system certificates are not hidden"
        );
        // `inner` and `loopback`.
        Client::new("x".repeat(108)).unwrap();
        // An `inner` of the caller's own.
        Client::http_builder().build().unwrap();
        // For exchanges at the API, at a gateway, and on this machine.
        let identity = IdentityToken::file("/nonexistent");
        let federation = Federation::new("fdrl_1", "org", identity);
        for base in ["https://gateway.example", "http://127.0.0.1:1"] {
            Client::from_credential(federation.clone().base_url(base).unwrap());
        }
        return;
    }

    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_client_builds_without_system_certificates"])
        .env(CHILD, "1")
        .env("SSL_CERT_FILE", "/nonexistent")
        .env("SSL_CERT_DIR", "/nonexistent")
        .output()
        .unwrap();

    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
}
