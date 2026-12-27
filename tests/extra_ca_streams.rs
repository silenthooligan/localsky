// The adapters that hold a connection open, against servers whose certificate
// comes from the operator's own authority: MQTT source, MQTT controller, Home
// Assistant discovery and WebSocket. In a process of its own because
// LOCALSKY_EXTRA_CA_CERTS is read once. SSL_CERT_FILE stands in for the
// system's roots, which the rustls verifier used here honors on every
// platform.
#![cfg(feature = "ssr")]

#[path = "support/tls_server.rs"]
mod tls_server;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use localsky::controllers::mqtt_command::MqttCommand;
use localsky::integrations::home_assistant::mqtt_publish::HaMqttPublisher;
use localsky::ports::weather_source::WeatherSource;
use localsky::sources::mqtt_subscribe::MqttSubscribe;
use serde_json::json;

async fn accepted(count: &AtomicUsize, clients: usize, who: &str) {
    for _ in 0..200 {
        if count.load(Ordering::SeqCst) >= clients {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the broker never accepted the {who}");
}

#[tokio::test]
async fn every_adapter_reaches_a_server_of_the_mounted_authority() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tls");
    std::env::set_var("SSL_CERT_FILE", fixtures.join("system-ca.crt"));
    std::env::remove_var("SSL_CERT_DIR");
    std::env::set_var(
        localsky::net::extra_ca::VARIABLE,
        fixtures.join("private-ca.crt"),
    );
    let private = (
        include_str!("fixtures/tls/private-server.crt"),
        include_str!("fixtures/tls/private-server.key"),
    );
    let system = (
        include_str!("fixtures/tls/system-server.crt"),
        include_str!("fixtures/tls/system-server.key"),
    );
    let (port, clients) = tls_server::serve_mqtt(private.0, private.1);

    let source = MqttSubscribe::new(
        "garden",
        serde_json::from_value(json!({
            "broker_host": "127.0.0.1", "broker_port": port, "tls": true, "subscriptions": [],
        }))
        .unwrap(),
    );
    let (bus, _events) = tokio::sync::broadcast::channel(16);
    let (_stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(Arc::new(source).run(bus, stopped));
    accepted(&clients, 1, "MQTT source").await;
    running.abort();

    let _controller = MqttCommand::new(
        "valves",
        serde_json::from_value(json!({
            "broker_host": "127.0.0.1", "broker_port": port, "tls": true, "zone_command_map": {},
        }))
        .unwrap(),
        &Default::default(),
    );
    accepted(&clients, 2, "MQTT controller").await;

    let publisher = |port: u16, tls: bool| {
        let config = serde_json::from_value(json!({
            "host": "127.0.0.1", "port": port, "tls": tls,
        }))
        .unwrap();
        async move { HaMqttPublisher::connect(&config, "LocalSky", "localsky-test").await }
    };
    let (_publisher, mut connection) = publisher(port, true).await.unwrap();
    connection.poll().await.expect("Home Assistant discovery");
    accepted(&clients, 3, "Home Assistant discovery").await;

    // Added to the system's roots, not in place of them.
    let (public_port, public_clients) = tls_server::serve_mqtt(system.0, system.1);
    let (_publisher, mut connection) = publisher(public_port, true).await.unwrap();
    connection.poll().await.expect("a broker the system trusts");
    accepted(&public_clients, 1, "client of the system authority").await;

    // Without the switch the same port gets a plain connection and refuses it.
    let (_publisher, mut connection) = publisher(port, false).await.unwrap();
    assert!(connection.poll().await.is_err(), "sent in the clear");
    assert_eq!(clients.load(Ordering::SeqCst), 3);

    for (who, (certificate, key)) in [("mounted", private), ("system", system)] {
        let address = tls_server::serve_websocket(certificate, key);
        let mut socket = localsky::net::websocket(&address)
            .await
            .unwrap_or_else(|e| panic!("a server of the {who} authority was refused: {e:#}"));
        let hello = socket.next().await.expect("a message").expect("readable");
        assert_eq!(hello.into_text().unwrap().as_str(), "hello");
    }
}
