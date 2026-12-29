// TLS servers on 127.0.0.1 for the tests of the extra certificate
// authorities: one that answers HTTP requests by their path, an MQTT broker
// that accepts every client, and a WebSocket server that says hello. They use
// the certificates of tests/fixtures/tls, which were made for these tests
// only: each authority's own key was thrown away, and the server certificates
// name nothing but localhost and 127.0.0.1.

// Each test binary that includes this file uses its own part of it.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

type Tls = rustls::StreamOwned<rustls::ServerConnection, TcpStream>;

/// Hand each connection to `answer` on a thread of its own and return the
/// port. The threads end with the test process. A client that refuses the
/// certificate ends the handshake inside the first read of `answer`.
fn listen(
    certificate_pem: &str,
    key_pem: &str,
    answer: impl Fn(Tls) + Send + Sync + 'static,
) -> u16 {
    let chain = CertificateDer::pem_slice_iter(certificate_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .expect("fixture certificate");
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).expect("fixture key");
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs speaks TLS 1.2 and 1.3")
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .expect("fixture TLS configuration"),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let Ok(connection) = rustls::ServerConnection::new(config.clone()) else {
                continue;
            };
            let answer = answer.clone();
            std::thread::spawn(move || answer(rustls::StreamOwned::new(connection, socket)));
        }
    });
    port
}

/// An HTTPS server; returns its address. `/gone`, `/missing` and `/moved`
/// (to `/`) answer what they say, every other path answers 200.
pub fn serve(certificate_pem: &str, key_pem: &str) -> String {
    let port = listen(certificate_pem, key_pem, |mut tls| {
        let mut request = [0u8; 4096];
        if let Ok(read) = tls.read(&mut request) {
            let request = String::from_utf8_lossy(&request[..read]);
            let status = match request.split(' ').nth(1) {
                Some("/gone") => "410 Gone",
                Some("/missing") => "404 Not Found",
                Some("/moved") => "302 Found\r\nlocation: /",
                _ => "200 OK",
            };
            let answer =
                format!("HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok");
            let _ = tls.write_all(answer.as_bytes());
            let _ = tls.flush();
        }
    });
    format!("https://127.0.0.1:{port}")
}

/// An MQTT broker; returns its port and how many clients it has accepted.
pub fn serve_mqtt(certificate_pem: &str, key_pem: &str) -> (u16, Arc<AtomicUsize>) {
    let accepted = Arc::new(AtomicUsize::new(0));
    let count = accepted.clone();
    let port = listen(certificate_pem, key_pem, move |mut tls| {
        let mut packet = [0u8; 4096];
        // CONNECT is packet type 1; CONNACK with code 0 accepts it.
        if !matches!(tls.read(&mut packet), Ok(n) if n > 0 && packet[0] >> 4 == 1) {
            return;
        }
        if tls.write_all(&[0x20, 0x02, 0x00, 0x00]).is_err() || tls.flush().is_err() {
            return;
        }
        count.fetch_add(1, Ordering::SeqCst);
        // Hold the connection until the client leaves.
        while matches!(tls.read(&mut packet), Ok(n) if n > 0) {}
    });
    (port, accepted)
}

/// A WebSocket server; returns its address.
pub fn serve_websocket(certificate_pem: &str, key_pem: &str) -> String {
    use tokio_tungstenite::tungstenite::{accept, Message};
    let port = listen(certificate_pem, key_pem, |tls| {
        if let Ok(mut socket) = accept(tls) {
            let _ = socket.send(Message::text("hello"));
            let _ = socket.read();
        }
    });
    format!("wss://127.0.0.1:{port}/")
}
