// LOCALSKY_EXTRA_CA_CERTS end to end, in a process of its own because it
// sets environment variables that are read once. SSL_CERT_FILE stands in for
// the system's trusted roots, so the test can tell "added to" from "in place
// of" without reaching the internet.
#![cfg(feature = "ssr")]

#[path = "support/tls_server.rs"]
mod tls_server;

use std::time::Duration;

#[tokio::test]
async fn the_mounted_file_is_added_to_the_system_roots() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tls");
    std::env::set_var("SSL_CERT_FILE", fixtures.join("system-ca.crt"));
    std::env::remove_var("SSL_CERT_DIR");
    std::env::set_var(
        localsky::net::extra_ca::VARIABLE,
        fixtures.join("private-ca.crt"),
    );

    let system = tls_server::serve(
        include_str!("fixtures/tls/system-server.crt"),
        include_str!("fixtures/tls/system-server.key"),
    );
    let private = tls_server::serve(
        include_str!("fixtures/tls/private-server.crt"),
        include_str!("fixtures/tls/private-server.key"),
    );

    let client = localsky::net::client(Duration::from_secs(5));
    for (authority, address) in [("system", system), ("mounted", private)] {
        let response = client.get(&address).send().await;
        assert!(
            response.as_ref().is_ok_and(|r| r.status().is_success()),
            "a server of the {authority} authority was refused: {response:?}"
        );
    }
}
