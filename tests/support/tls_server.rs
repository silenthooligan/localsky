// A TLS server on 127.0.0.1 that answers 200 to every request, for the
// tests of the extra certificate authorities. It uses the certificates of
// tests/fixtures/tls, which were made for these tests only: each authority's
// own key was thrown away, and the server certificates name nothing but
// localhost and 127.0.0.1.

use std::io::{Read, Write};
use std::sync::Arc;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

/// Start the server and return its https address. The thread ends with the
/// test process.
pub fn serve(certificate_pem: &str, key_pem: &str) -> String {
    let chain = CertificateDer::pem_slice_iter(certificate_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .expect("fixture certificate");
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).expect("fixture key");
    let config = Arc::new(
        rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .expect("fixture TLS configuration"),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let Ok(connection) = rustls::ServerConnection::new(config.clone()) else {
                continue;
            };
            let mut tls = rustls::StreamOwned::new(connection, socket);
            let mut request = [0u8; 4096];
            // A client that refuses the certificate ends the handshake here.
            if tls.read(&mut request).is_ok() {
                let _ = tls.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                );
                let _ = tls.flush();
            }
        }
    });
    format!("https://127.0.0.1:{port}")
}
