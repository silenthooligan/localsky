// ESPHome devices on the home network. Every one announces itself over mDNS as
// `_esphomelib._tcp`, with its name, its version and whether its API is
// encrypted. A device announces its whole self, so a lamp is listed like a
// sprinkler board: which entities it has is only known once it is connected.
//
// Nothing is asked address by address. mDNS does not reach a container on
// Docker's own network; there the device is added with its address.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::Duration;

use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent};
use serde::Serialize;

const SERVICE_TYPE: &str = "_esphomelib._tcp.local.";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiscoveredNode {
    /// The device's name in its ESPHome configuration.
    pub node: String,
    /// What a person calls it, else `node`.
    pub name: String,
    pub ip: Ipv4Addr,
    pub port: u16,
    pub version: Option<String>,
    /// Its API asks for a key.
    pub encrypted: bool,
}

fn identify(service: &ResolvedService) -> Option<DiscoveredNode> {
    let text = |key: &str| {
        let value = service.get_property_val_str(key)?.trim();
        (!value.is_empty()).then(|| value.to_string())
    };
    let node = service.get_hostname().split('.').next()?.to_string();
    Some(DiscoveredNode {
        name: text("friendly_name").unwrap_or_else(|| node.clone()),
        node,
        // The lowest, so two scans name the same one.
        ip: service.get_addresses_v4().into_iter().min()?,
        port: service.get_port(),
        version: text("version"),
        encrypted: text("api_encryption").is_some(),
    })
}

/// The devices that answer within `window`, by name.
pub async fn discover_esphome(window: Duration) -> Vec<DiscoveredNode> {
    let browsing = ServiceDaemon::new().and_then(|daemon| {
        let events = daemon.browse(SERVICE_TYPE)?;
        Ok((daemon, events))
    });
    let (daemon, events) = match browsing {
        Ok(started) => started,
        Err(error) => {
            tracing::warn!(%error, "ESPHome discovery could not start");
            return Vec::new();
        }
    };
    let mut found = BTreeMap::new();
    let _ = tokio::time::timeout(window, async {
        while let Ok(event) = events.recv_async().await {
            if let ServiceEvent::ServiceResolved(service) = event {
                if let Some(node) = identify(&service) {
                    found.insert((node.name.to_lowercase(), node.ip), node);
                }
            }
        }
    })
    .await;
    let _ = daemon.shutdown();
    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdns_sd::ServiceInfo;

    fn announced(text: &[(&str, &str)]) -> Option<DiscoveredNode> {
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            "sprinkler-board",
            "sprinkler-board.local.",
            "192.0.2.60",
            6053,
            text,
        );
        identify(&info.unwrap().as_resolved_service())
    }

    #[test]
    fn a_device_goes_by_the_name_its_owner_gave_it() {
        let node = announced(&[
            ("friendly_name", "Garden valves"),
            ("version", "2026.12.2"),
            ("api_encryption", "Noise_NNpsk0_25519_ChaChaPoly_SHA256"),
        ])
        .unwrap();
        assert_eq!(node.name, "Garden valves");
        assert_eq!(node.node, "sprinkler-board");
        assert_eq!(
            (node.ip.to_string(), node.port),
            ("192.0.2.60".into(), 6053)
        );
        assert_eq!(node.version.as_deref(), Some("2026.12.2"));
        assert!(node.encrypted);
    }

    #[test]
    fn an_older_device_says_less() {
        let node = announced(&[("version", "2022.3.0")]).unwrap();
        assert_eq!(node.name, "sprinkler-board");
        assert!(!node.encrypted, "no key is asked for");
    }
}
