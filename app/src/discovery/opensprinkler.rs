// OpenSprinkler LAN probe: GET /jo (controller options) on ports 8080 and 80.
// An OpenSprinkler answers with JSON carrying "fwv" (firmware) when
// unauthenticated access is allowed, or {"result":<code>} when a
// password is required; either shape identifies the device. The sweep
// (`sweep.rs`) decides which addresses are asked.

use std::net::Ipv4Addr;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "FoundController"))]
pub struct DiscoveredController {
    /// "opensprinkler".
    pub vendor: String,
    pub ip: String,
    pub port: u16,
    /// Firmware version when the controller answered unauthenticated.
    pub firmware: Option<String>,
    /// True when /jo demanded a password (still an OpenSprinkler).
    pub password_required: bool,
}

/// Read an answer to /jo. None when it is not an OpenSprinkler's.
pub fn identify(ip: Ipv4Addr, port: u16, v: &serde_json::Value) -> Option<DiscoveredController> {
    let found = |firmware: Option<String>, password_required| DiscoveredController {
        vendor: "opensprinkler".into(),
        ip: ip.to_string(),
        port,
        firmware,
        password_required,
    };
    if let Some(fwv) = v.get("fwv") {
        return Some(found(Some(fwv.to_string()), false));
    }
    let only_a_result = v.as_object().is_some_and(|o| o.len() == 1)
        && v.get("result").is_some_and(|r| r.is_number());
    only_a_result.then(|| found(None, true))
}

/// One entry per address, the one on 8080 (OpenSprinkler's default) first.
pub fn one_per_address(found: Vec<DiscoveredController>) -> Vec<DiscoveredController> {
    let mut deduped: Vec<DiscoveredController> = Vec::new();
    for c in found {
        if let Some(existing) = deduped.iter_mut().find(|e| e.ip == c.ip) {
            if existing.port != 8080 && c.port == 8080 {
                *existing = c;
            }
        } else {
            deduped.push(c);
        }
    }
    deduped
}
