// Boot-time LLM auto-detection. Probe a list of well-known local
// endpoints and return the first one that responds. Lets users drop
// LocalSky onto a workstation with Ollama / llama.cpp / LM Studio
// already running and get advisor coverage without writing any
// configuration.
//
// Probe order (default):
//   1. Ollama          http://localhost:11434/api/tags
//   2. llama.cpp       http://localhost:8080/v1/models
//   3. LM Studio       http://localhost:1234/v1/models
//
// Returns a Box<dyn LlmProvider> ready to dispatch. Caller is expected
// to pass the model name; auto-detect doesn't pick one.

use std::sync::Arc;
use std::time::Duration;

use tracing::{debug, info, warn};

use crate::llm::providers::{ollama::OllamaProvider, openai_compat::OpenaiCompatProvider};
use crate::ports::llm_provider::LlmProvider;

#[derive(Debug, Clone)]
pub struct ProbeTarget {
    pub kind: ProbeKind,
    pub base_url: String,
}

#[derive(Debug, Clone, Copy)]
pub enum ProbeKind {
    Ollama,
    OpenaiCompat,
}

pub fn default_probe_targets() -> Vec<ProbeTarget> {
    vec![
        ProbeTarget {
            kind: ProbeKind::Ollama,
            base_url: "http://localhost:11434".into(),
        },
        ProbeTarget {
            kind: ProbeKind::OpenaiCompat,
            base_url: "http://localhost:8080".into(),
        },
        ProbeTarget {
            kind: ProbeKind::OpenaiCompat,
            base_url: "http://localhost:1234".into(),
        },
    ]
}

/// Probe each target and return a provider for the first reachable one.
/// `model` is the model name to use with whichever provider wins. The
/// detected provider gets `id = "auto:<kind>:<base_url>"` so logs are
/// traceable to the actual endpoint.
pub async fn detect(targets: Vec<ProbeTarget>, model: String) -> Option<Arc<dyn LlmProvider>> {
    for target in targets {
        let probe_path = match target.kind {
            ProbeKind::Ollama => "/api/tags",
            ProbeKind::OpenaiCompat => "/v1/models",
        };
        let url = format!("{}{}", target.base_url.trim_end_matches('/'), probe_path);
        // The id and the log name the server, never a login in its address.
        let shown = crate::net::address::public(&url);
        let base = crate::net::address::public(&target.base_url);
        debug!("auto-detect probing {shown}");
        // SSRF-hardened, IP-pinned probe via the LLM-scoped fetch policy: the
        // probe_order is operator-supplied and reachable from the wizard's
        // test_llm endpoint, so each candidate still gets the forbidden-target
        // (metadata/link-local/multicast) + anti-rebinding + no-redirect
        // treatment, but LOOPBACK IS ALLOWED: the built-in defaults above are
        // localhost by design (a native or --network=host install runs Ollama
        // next to LocalSky), and the strict device policy made the shipped
        // "Auto" default unable to detect anything anywhere. In a bridged
        // container localhost is the container itself, so operators there
        // point probe_order at the LAN/host address instead; both now work.
        let (client, safe_url) =
            match crate::net::build_llm_probe_client(&url, Duration::from_secs(3)).await {
                Ok(pair) => pair,
                Err(e) => {
                    debug!("auto-detect: {shown} not a permitted target: {e}");
                    continue;
                }
            };
        match client.get(safe_url).send().await {
            Ok(r) if r.status().is_success() => {
                info!("auto-detect: {shown} responded; using {:?}", target.kind);
                let provider: Arc<dyn LlmProvider> = match target.kind {
                    ProbeKind::Ollama => Arc::new(OllamaProvider::new(
                        format!("auto:ollama:{base}"),
                        target.base_url,
                        model.clone(),
                    )),
                    ProbeKind::OpenaiCompat => Arc::new(OpenaiCompatProvider::new(
                        format!("auto:openai_compat:{base}"),
                        target.base_url,
                        model.clone(),
                        None,
                    )),
                };
                return Some(provider);
            }
            Ok(r) => debug!("auto-detect: {shown} returned {}", r.status()),
            Err(e) => debug!("auto-detect: {shown} unreachable: {}", e.without_url()),
        }
    }
    warn!("auto-detect: no local LLM provider responded");
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_probe_targets_has_three() {
        let targets = default_probe_targets();
        assert_eq!(targets.len(), 3);
        assert!(targets.iter().any(|t| t.base_url.contains("11434"))); // Ollama
        assert!(targets.iter().any(|t| t.base_url.contains("8080"))); // llama.cpp
        assert!(targets.iter().any(|t| t.base_url.contains("1234"))); // LM Studio
    }

    #[tokio::test]
    async fn detect_with_unreachable_targets_returns_none() {
        // All targets are bogus ports on localhost; the loopback client BUILDS
        // (the LLM policy allows it) and the GET then fails to connect.
        let targets = vec![ProbeTarget {
            kind: ProbeKind::Ollama,
            base_url: "http://127.0.0.1:1".into(),
        }];
        let p = detect(targets, "model".into()).await;
        assert!(p.is_none());
    }

    #[tokio::test]
    async fn detect_finds_a_live_loopback_endpoint() {
        // Regression for the shipped-default dead end: a listener on loopback
        // (an Ollama/LM Studio stand-in) must be detectable. The old strict
        // safe_fetch policy rejected every loopback candidate before sending a
        // byte, so "Auto" could never succeed on the very host it advertises.
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            // Serve a couple of requests; the probe needs exactly one.
            for _ in 0..4 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let body = b"{}";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.write_all(body).await;
            }
        });
        let targets = vec![ProbeTarget {
            kind: ProbeKind::OpenaiCompat,
            base_url: format!("http://me:password@127.0.0.1:{}", addr.port()),
        }];
        let p = detect(targets, "model".into()).await;
        let p = p.expect("a live loopback endpoint must be detected");
        assert_eq!(
            p.id(),
            format!("auto:openai_compat:http://127.0.0.1:{}", addr.port()),
            "the provider id carries the endpoint, without the login"
        );
    }
}
