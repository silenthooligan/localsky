//! The operator's own certificate authorities.
//!
//! `LOCALSKY_EXTRA_CA_CERTS` names a PEM file with one or more certificates,
//! mounted read-only. They are added to the system's trusted roots for every
//! HTTP client this app builds, never put in their place, and certificate
//! verification stays on. A file that cannot be used does not stop the boot,
//! because this app also runs a sprinkler controller: the system's roots keep
//! working, and the problem is logged, reported in the diagnostics bundle and
//! named by the notification test.

use std::sync::OnceLock;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;

use crate::failure::{Failure, FailureCode};

/// The environment variable that names the file.
pub const VARIABLE: &str = "LOCALSKY_EXTRA_CA_CERTS";

/// The certificates of the file, or why it cannot be used. The default is
/// what an unset variable gives: nothing to add.
#[derive(Clone, Default)]
pub struct ExtraCa {
    path: Option<String>,
    certificates: Vec<reqwest::Certificate>,
    problem: Option<Failure>,
}

/// The file as it was at the first use. Reading it once is what a mounted
/// file needs: a new one takes effect with the next restart.
pub fn current() -> &'static ExtraCa {
    static CURRENT: OnceLock<ExtraCa> = OnceLock::new();
    CURRENT.get_or_init(|| {
        let loaded = std::env::var_os(VARIABLE)
            .map(|path| path.to_string_lossy().trim().to_string())
            .filter(|path| !path.is_empty())
            .map(|path| ExtraCa::load(&path))
            .unwrap_or_default();
        loaded.log();
        loaded
    })
}

impl ExtraCa {
    /// Read `path`. Every certificate in it must be usable: one that is not
    /// would otherwise fail each client built later, far from its cause.
    pub fn load(path: &str) -> Self {
        const OPERATION: &str = "load extra certificate authorities";
        let refused = |error_kind| {
            let mut problem = Failure::new(FailureCode::ExtraCaCerts, OPERATION);
            problem.error_kind = Some(error_kind);
            problem
        };
        let (certificates, problem) = match std::fs::read(path) {
            Ok(pem) => match parse(&pem) {
                Ok(certificates) => (certificates, None),
                Err(error_kind) => (Vec::new(), Some(refused(error_kind))),
            },
            Err(error) => {
                let mut problem = Failure::from_io(FailureCode::ExtraCaCerts, OPERATION, &error);
                problem.error_kind = Some(match error.kind() {
                    std::io::ErrorKind::NotFound => "file_missing",
                    _ => "file_unreadable",
                });
                (Vec::new(), Some(problem))
            }
        };
        Self {
            path: Some(path.to_string()),
            certificates,
            problem,
        }
    }

    /// The builder with these authorities trusted beside the system's.
    pub fn apply(&self, builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        builder.tls_certs_merge(self.certificates.iter().cloned())
    }

    /// Set but unusable: what is wrong, as a sentence for the operator, and
    /// the typed failure. Neither carries anything from the file.
    pub fn problem(&self) -> Option<(String, &Failure)> {
        let failure = self.problem.as_ref()?;
        let what = match failure.error_kind {
            Some("file_missing") => "but there is no file at that path inside the container",
            Some("file_unreadable") => "but LocalSky cannot read that file",
            Some("private_key_in_file") => {
                "but that file contains a private key, so LocalSky does not use it"
            }
            Some("no_certificate") => "but that file contains no certificate",
            _ => "but a certificate in that file is damaged",
        };
        Some((
            format!(
                "{VARIABLE} is set to {}, {what}. Correct the file, then restart LocalSky.",
                self.path.as_deref().unwrap_or_default()
            ),
            failure,
        ))
    }

    /// The loaded file and how many certificates it holds; none when the
    /// variable is unset or its file unusable.
    pub fn loaded(&self) -> Option<(&str, usize)> {
        let path = self.path.as_deref()?;
        (!self.certificates.is_empty()).then_some((path, self.certificates.len()))
    }

    /// For the diagnostics bundle; null when the variable is not set.
    pub fn report(&self) -> serde_json::Value {
        match &self.path {
            None => serde_json::Value::Null,
            Some(path) => serde_json::json!({
                "path": path,
                "certificates": self.certificates.len(),
                "failure": self.problem,
            }),
        }
    }

    fn log(&self) {
        if let Some((sentence, failure)) = self.problem() {
            tracing::error!(
                code = failure.code.as_str(),
                error_kind = failure.error_kind,
                "{sentence}"
            );
        } else if let Some(path) = &self.path {
            tracing::info!(
                path = %path,
                certificates = self.certificates.len(),
                "extra certificate authorities loaded"
            );
        }
    }
}

/// The certificates of a PEM file, or why it is refused. A private key has no
/// place in a file of trusted roots, encrypted or not, so its marker refuses
/// the file before anything is decoded.
fn parse(pem: &[u8]) -> Result<Vec<reqwest::Certificate>, &'static str> {
    const PRIVATE_KEY: &[u8] = b"PRIVATE KEY-----";
    if pem.windows(PRIVATE_KEY.len()).any(|w| w == PRIVATE_KEY) {
        return Err("private_key_in_file");
    }
    let mut roots = rustls::RootCertStore::empty();
    let mut certificates = Vec::new();
    for certificate in CertificateDer::pem_slice_iter(pem) {
        let certificate = certificate.map_err(|_| "invalid_certificate")?;
        certificates
            .push(reqwest::Certificate::from_der(&certificate).map_err(|_| "invalid_certificate")?);
        roots.add(certificate).map_err(|_| "invalid_certificate")?;
    }
    if certificates.is_empty() {
        return Err("no_certificate");
    }
    Ok(certificates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{client_trusting, tls_server};
    use std::time::Duration;

    fn fixture(name: &str) -> String {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tls")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    fn written(name: &str, contents: &str) -> String {
        let path =
            std::env::temp_dir().join(format!("localsky-extra-ca-{}-{name}", std::process::id()));
        std::fs::write(&path, contents).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// The whole point: the same server, refused with a named reason without
    /// the file and accepted with it.
    #[tokio::test]
    async fn a_private_authority_is_refused_without_the_file_and_accepted_with_it() {
        let address = tls_server::serve(
            include_str!("../../tests/fixtures/tls/private-server.crt"),
            include_str!("../../tests/fixtures/tls/private-server.key"),
        );
        let timeout = Duration::from_secs(5);

        let error = client_trusting(&ExtraCa::default(), timeout, None, "test")
            .get(&address)
            .send()
            .await
            .expect_err("no root signs this server");
        let failure = crate::net::source_failure::from_reqwest(&error, "test request");
        let tls = failure.causes.first().expect("the TLS error is recorded");
        assert_eq!(tls.code.as_str(), "LS_TLS_CERTIFICATE");
        // A build that runs on macOS itself has Apple's verifier check the
        // certificate. It reports a root nobody trusts without a kind, and it
        // holds a private authority to Apple's own limits, 825 days of
        // validity among them, which these long-lived fixtures do not meet.
        // On a Mac LocalSky runs in a Linux container, so the reason, the
        // next step and the acceptance are asserted where the rustls verifier
        // decides. Up to here the test holds on every platform.
        if cfg!(target_vendor = "apple") {
            return;
        }
        assert_eq!(tls.tls_reason, Some("unknown_issuer"));
        assert!(
            tls.next_step.contains(VARIABLE),
            "the next step names the variable: {}",
            tls.next_step
        );

        let extra = ExtraCa::load(&fixture("private-ca.crt"));
        assert!(extra.problem().is_none());
        assert_eq!(
            extra.loaded(),
            Some((fixture("private-ca.crt").as_str(), 1))
        );
        assert_eq!(extra.report()["certificates"], 1);
        let response = client_trusting(&extra, timeout, None, "test")
            .get(&address)
            .send()
            .await
            .expect("the extra root signs this server");
        assert_eq!(response.status(), 200);
    }

    #[test]
    fn an_unusable_file_is_named_and_leaves_the_client_working() {
        let missing = fixture("not-there.crt");
        let cases = [
            (missing.clone(), "file_missing"),
            (fixture(""), "file_unreadable"),
            (written("empty", "nothing here\n"), "no_certificate"),
            (
                written(
                    "damaged",
                    "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
                ),
                "invalid_certificate",
            ),
        ];
        for (path, kind) in cases {
            let extra = ExtraCa::load(&path);
            let (sentence, failure) = extra.problem().expect(kind);
            assert_eq!(failure.code.as_str(), "LS_CONFIG_EXTRA_CA");
            assert_eq!(failure.error_kind, Some(kind), "{path}");
            assert!(sentence.contains(&path) && sentence.contains(VARIABLE));
            assert!(extra.loaded().is_none());
            assert_eq!(extra.report()["certificates"], 0);
            assert_eq!(extra.report()["path"], path);
            assert!(extra.apply(reqwest::Client::builder()).build().is_ok());
        }
    }

    /// A key beside the certificate refuses the file, and nothing of the
    /// file's contents reaches the sentence, the failure or the report.
    #[test]
    fn a_private_key_in_the_file_is_refused_without_its_contents() {
        for label in ["PRIVATE KEY", "EC PRIVATE KEY", "ENCRYPTED PRIVATE KEY"] {
            let path = written(
                "with-key",
                &format!(
                    "{}-----BEGIN {label}-----\nc2VjcmV0LWtleS1ieXRlcw==\n-----END {label}-----\n",
                    include_str!("../../tests/fixtures/tls/private-ca.crt")
                ),
            );
            let extra = ExtraCa::load(&path);
            let (sentence, failure) = extra.problem().expect("refused");
            assert_eq!(failure.error_kind, Some("private_key_in_file"));
            let said = format!("{sentence} {failure} {}", extra.report());
            assert!(!said.contains("c2VjcmV0"), "{said}");
            assert_eq!(extra.report()["certificates"], 0);
        }
    }

    #[test]
    fn an_unset_variable_adds_nothing() {
        let unset = ExtraCa::default();
        assert!(unset.problem().is_none());
        assert!(unset.loaded().is_none());
        assert!(unset.report().is_null());
    }
}
