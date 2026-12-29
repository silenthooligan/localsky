// NetworkScan. The wizard's "find my hardware" panel, embedded in the
// Sources step (Tempest + Ecowitt) and the Controllers step
// (OpenSprinkler + ESPHome). One button fires GET /api/wizard/discover
// (passive Tempest + Ecowitt UDP broadcast + OpenSprinkler /24 sweep +
// ESPHome's own announcements); each find
// renders with a one-click Add that writes a prefilled entry into the
// shared wizard draft and persists it.

use leptos::prelude::*;

use crate::components::ui::{Button, Icon};

/// Insert a source entry into the draft (id-keyed upsert).
fn add_source(draft: RwSignal<serde_json::Value>, entry: serde_json::Value) {
    let id = entry
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    draft.update(|d| {
        if let Some(arr) = d
            .get_mut("config")
            .and_then(|c| c.get_mut("sources"))
            .and_then(|v| v.as_array_mut())
        {
            if let Some(slot) = arr
                .iter_mut()
                .find(|s| s.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
            {
                *slot = entry.clone();
            } else {
                arr.push(entry.clone());
            }
        }
    });
    #[cfg(feature = "hydrate")]
    {
        let candidate = draft.get_untracked();
        leptos::task::spawn_local(async move {
            // Fire-and-forget persist; the step's own Next saves again.
            let _ = crate::components::setup::draft::save(&candidate).await;
        });
    }
}

/// Insert a controller entry into the draft (id-keyed upsert).
fn add_controller(draft: RwSignal<serde_json::Value>, entry: serde_json::Value) {
    let id = entry
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    draft.update(|d| {
        if let Some(arr) = d
            .get_mut("config")
            .and_then(|c| c.get_mut("controllers"))
            .and_then(|v| v.as_array_mut())
        {
            if let Some(slot) = arr
                .iter_mut()
                .find(|s| s.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
            {
                *slot = entry.clone();
            } else {
                arr.push(entry.clone());
            }
        }
    });
    #[cfg(feature = "hydrate")]
    {
        let candidate = draft.get_untracked();
        leptos::task::spawn_local(async move {
            // Fire-and-forget persist; the step's own Next saves again.
            let _ = crate::components::setup::draft::save(&candidate).await;
        });
    }
}

/// The controller entry for a device the scan found. Its address, not its
/// `.local` name: many servers cannot look those up.
fn esphome_entry(node: &serde_json::Value, first: bool) -> serde_json::Value {
    let name = node.get("node").and_then(|n| n.as_str()).unwrap_or("");
    serde_json::json!({
        "id": format!("esphome_{}", name.replace('-', "_")),
        "default": first,
        "enabled": true,
        "kind": "esphome_native",
        "config": {
            "host": node.get("ip").cloned().unwrap_or_default(),
            "port": node.get("port").cloned().unwrap_or(6053.into()),
            "encryption_key": "",
            "zone_entity_map": {},
        },
    })
}

fn esphome_row(draft: RwSignal<serde_json::Value>, node: &serde_json::Value) -> AnyView {
    let text = |key: &str| node.get(key).and_then(|v| v.as_str()).unwrap_or("");
    let label = format!("{} at {}", text("name"), text("ip"));
    let encrypted = node.get("encrypted").and_then(|e| e.as_bool()) == Some(true);
    let next = if encrypted {
        "ESPHome device \u{00b7} add it, enter its encryption key, then scan its zones"
    } else {
        "ESPHome device \u{00b7} add it, then scan its zones"
    };
    let node = node.clone();
    view! {
        <div class="scan-row">
            <span class="scan-row__icon"><Icon name="droplet" size=18/></span>
            <span class="scan-row__text">
                <strong>{label}</strong>
                <span>{next}</span>
            </span>
            <Button variant="secondary"
                on_click=Callback::new(move |_| {
                    let first = draft.with_untracked(|d| {
                        d.pointer("/config/controllers")
                            .and_then(|c| c.as_array())
                            .is_none_or(|c| c.is_empty())
                    });
                    add_controller(draft, esphome_entry(&node, first));
                })
            >"Add"</Button>
        </div>
    }
    .into_any()
}

/// What a scan without a find tells the person: where it looked, and what to
/// do now. `searched` is empty when LocalSky, on Docker's own network, could
/// not tell which network is the home's.
fn nothing_found(mode: &str, scan: &serde_json::Value) -> String {
    let nets: Vec<&str> = scan
        .get("searched")
        .and_then(|n| n.as_array())
        .map(|a| a.iter().filter_map(|n| n.as_str()).collect())
        .unwrap_or_default();
    let device = if mode == "sources" {
        "weather gateway"
    } else {
        "OpenSprinkler or ESPHome device"
    };
    if nets.is_empty() {
        return format!(
            "LocalSky could not tell which network is your home's. Open this page by your \
             server's address, for example http://10.0.0.20:8090, and scan again, or add \
             your {device} below with its address."
        );
    }
    let below = if mode == "sources" {
        "If yours is on another network, add it below with its address."
    } else {
        "If yours is on another network, add it below with its address. Cloud controllers are \
         added below with their sign-in."
    };
    format!("No {device} answered on {}. {below}", nets.join(" or "))
}

/// mode: "sources" (Tempest + Ecowitt) | "controllers" (OpenSprinkler +
/// ESPHome).
#[component]
pub fn NetworkScan(mode: &'static str, draft: RwSignal<serde_json::Value>) -> impl IntoView {
    let scanning = RwSignal::new(false);
    let scanned = RwSignal::new(false);
    let result: RwSignal<serde_json::Value> = RwSignal::new(serde_json::Value::Null);

    let on_scan = move |_| {
        if scanning.get_untracked() {
            return;
        }
        scanning.set(true);
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            if let Ok(resp) = gloo_net::http::Request::get("/api/wizard/discover")
                .send()
                .await
            {
                if let Ok(v) = resp.json::<serde_json::Value>().await {
                    result.set(v);
                }
            }
            scanning.set(false);
            scanned.set(true);
        });
        #[cfg(not(feature = "hydrate"))]
        scanning.set(false);
    };

    let findings = move || {
        let v = result.get();
        if v.is_null() {
            return ().into_any();
        }
        let mut rows: Vec<leptos::prelude::AnyView> = Vec::new();

        if mode == "sources" {
            // Tempest: passive (already broadcasting = already found).
            let tempest_detected = v
                .pointer("/tempest/detected")
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            if tempest_detected {
                let hub = v
                    .pointer("/tempest/hub_serial")
                    .and_then(|h| h.as_str())
                    .unwrap_or("hub")
                    .to_string();
                rows.push(view! {
                    <div class="scan-row">
                        <span class="scan-row__icon"><Icon name="wind" size=18/></span>
                        <span class="scan-row__text">
                            <strong>{format!("Tempest station ({hub})")}</strong>
                            <span>"broadcasting on UDP 50222 right now"</span>
                        </span>
                        <Button variant="secondary"
                            on_click=Callback::new(move |_| add_source(draft, serde_json::json!({
                                "id": "tempest_lan",
                                "priority": 100,
                                "enabled": true,
                                "kind": "tempest_udp",
                                "config": {},
                            })))
                        >"Add"</Button>
                    </div>
                }.into_any());
            }
            // Ecowitt gateways.
            if let Some(gws) = v.get("ecowitt").and_then(|e| e.as_array()) {
                for gw in gws {
                    let model = gw
                        .get("model")
                        .and_then(|m| m.as_str())
                        .unwrap_or("Ecowitt")
                        .to_string();
                    let ip = gw
                        .get("ip")
                        .and_then(|i| i.as_str())
                        .unwrap_or("")
                        .to_string();
                    let host = gw
                        .get("suggested_host")
                        .and_then(|h| h.as_str())
                        .unwrap_or(&ip)
                        .to_string();
                    let label = format!("{model} at {ip}");
                    // soil_channels (#[serde(default)] u32) is the live soil-probe
                    // channel count the backend detected via get_livedata_info at
                    // scan time; 0 = weather-only, N>0 = a soil-bearing gateway.
                    let soil_channels = gw
                        .get("soil_channels")
                        .and_then(|s| s.as_u64())
                        .unwrap_or(0);
                    let has_soil = soil_channels > 0;
                    let icon_name = if has_soil { "droplet" } else { "sources" };
                    let subtitle = if has_soil {
                        format!("Weather station + {soil_channels} soil probes")
                    } else {
                        "Read at home, without an online service".to_string()
                    };
                    rows.push(view! {
                        <div class="scan-row">
                            <span class="scan-row__icon"><Icon name=icon_name size=18/></span>
                            <span class="scan-row__text">
                                <strong>{label}</strong>
                                {has_soil.then(|| view! {
                                    <span class="plain-kind">"Weather + soil"</span>
                                })}
                                <span>{subtitle}</span>
                                {has_soil.then(|| view! {
                                    <span>"its soil probes can be matched to your zones"</span>
                                })}
                            </span>
                            <Button variant="secondary"
                                on_click=Callback::new(move |_| add_source(draft, serde_json::json!({
                                    "id": "ecowitt_gw",
                                    "priority": 90,
                                    "enabled": true,
                                    "kind": "ecowitt_gw_poll",
                                    "config": { "host": host.clone() },
                                })))
                            >"Add"</Button>
                        </div>
                    }.into_any());
                }
            }
        }

        if mode == "controllers" {
            if let Some(oss) = v.get("opensprinkler").and_then(|o| o.as_array()) {
                for os in oss {
                    let ip = os
                        .get("ip")
                        .and_then(|i| i.as_str())
                        .unwrap_or("")
                        .to_string();
                    let port = os.get("port").and_then(|p| p.as_u64()).unwrap_or(8080);
                    let fw = os
                        .get("firmware")
                        .and_then(|f| f.as_str())
                        .map(|f| format!("firmware {f}"))
                        .unwrap_or_else(|| "password required".to_string());
                    let label = format!("OpenSprinkler at {ip}:{port}");
                    let ip2 = ip.clone();
                    rows.push(view! {
                        <div class="scan-row">
                            <span class="scan-row__icon"><Icon name="droplet" size=18/></span>
                            <span class="scan-row__text">
                                <strong>{label}</strong>
                                <span>{fw}{" · set the device password, then Test + Scan zones"}</span>
                            </span>
                            <Button variant="secondary"
                                on_click=Callback::new(move |_| add_controller(draft, serde_json::json!({
                                    "id": "opensprinkler",
                                    "default": true,
                                    "enabled": true,
                                    "kind": "opensprinkler_direct",
                                    "config": {
                                        "host": ip2.clone(),
                                        "port": port,
                                        "password_md5": "",
                                        "poll_interval_s": 10,
                                    },
                                })))
                            >"Add"</Button>
                        </div>
                    }.into_any());
                }
            }
            if let Some(nodes) = v.get("esphome").and_then(|n| n.as_array()) {
                rows.extend(nodes.iter().map(|node| esphome_row(draft, node)));
            }
        }

        if rows.is_empty() && scanned.get() {
            rows.push(
                view! {
                    <p class="sensors-section__hint" class:u-m0=true>{nothing_found(mode, &v)}</p>
                }
                .into_any(),
            );
        }
        // A scan that cannot hear a Tempest hub says so, also beside a find.
        if mode == "sources" && scanned.get() && v.get("hears_broadcasts") == Some(&false.into()) {
            rows.push(view! {
                <p class="sensors-section__hint" class:u-m0=true>
                    "Have a Tempest? Its hub broadcasts, and that does not reach LocalSky on Docker's own network. "
                    <a href=crate::docs::doc_url("getting-started#networking-for-local-devices")
                        target="_blank" rel="noopener">"Use host networking"</a>
                    " and scan again."
                </p>
            }.into_any());
        }

        view! { <div class="scan-results">{rows}</div> }.into_any()
    };

    view! {
        <div class="scan-panel">
            // variant="secondary" gives the scan a bordered surface at rest so it
            // reads as a button (its ghost form was transparent and looked like
            // helper text); the search icon already signals "find hardware".
            <Button
                variant="secondary"
                class="scan-panel__btn"
                icon="search"
                disabled=Signal::derive(move || scanning.get())
                on_click=Callback::new(on_scan)
            >
                {move || if scanning.get() { "Scanning the network…" } else { "Scan my network" }}
            </Button>
            {findings}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::{esphome_entry, nothing_found};
    use serde_json::json;

    #[test]
    fn a_found_esphome_device_becomes_a_controller_entry() {
        let node = json!({ "node": "garden-valves", "name": "Garden valves",
            "ip": "192.0.2.60", "port": 6053, "encrypted": true });
        let entry = esphome_entry(&node, true);
        assert_eq!(entry["id"], "esphome_garden_valves");
        assert_eq!(entry["default"], true);
        let typed: crate::config::schema::ControllerEntry =
            serde_json::from_value(entry).expect("the server reads it");
        assert_eq!(typed.controller.kind_str(), "esphome_native");
        // A second one does not take the default away.
        assert_eq!(esphome_entry(&node, false)["default"], false);
    }

    #[test]
    fn an_empty_scan_says_where_it_looked() {
        let said = nothing_found("sources", &json!({ "searched": ["10.0.0.x", "10.0.1.x"] }));
        assert!(
            said.starts_with("No weather gateway answered on 10.0.0.x or 10.0.1.x."),
            "{said}"
        );
    }

    #[test]
    fn a_scan_that_could_not_find_the_home_network_says_how_to_help_it() {
        for scan in [json!({ "searched": [] }), json!({})] {
            let said = nothing_found("controllers", &scan);
            assert!(
                said.contains("Open this page by your server's address"),
                "{said}"
            );
        }
    }
}
