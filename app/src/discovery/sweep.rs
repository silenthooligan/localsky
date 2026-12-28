// The sweep: asks every address of the given networks, one HTTP request each,
// whether it is a device LocalSky knows. It needs no broadcast, so it also
// works from inside Docker's own network. Started by a person's scan button
// only, never on a timer.

use std::net::Ipv4Addr;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use super::ecowitt::DiscoveredGateway;
use super::opensprinkler::DiscoveredController;

/// An address where nothing listens costs this much, and most are such. A
/// device on Wi-Fi may need a moment to wake up.
const CONNECT: Duration = Duration::from_millis(700);
/// A small device that accepted the connection gets time to answer.
const ANSWER: Duration = Duration::from_secs(2);
/// Connections open at once: one network takes about a second and a half.
const AT_ONCE: usize = 256;

#[derive(Debug, Default)]
pub struct Found {
    pub controllers: Vec<DiscoveredController>,
    pub gateways: Vec<DiscoveredGateway>,
}

enum Device {
    Controller(DiscoveredController),
    Gateway(DiscoveredGateway),
}

async fn ask(client: reqwest::Client, ip: Ipv4Addr, port: u16) -> Option<Device> {
    let base = format!("http://{ip}:{port}");
    // No connection: nothing listens here, and a second question is wasted.
    let answer = client.get(format!("{base}/jo")).send().await.ok()?;
    if answer.status().is_success() {
        let body: Option<serde_json::Value> = answer.json().await.ok();
        if let Some(c) = body.and_then(|v| super::opensprinkler::identify(ip, port, &v)) {
            return Some(Device::Controller(c));
        }
    }
    if port != 80 {
        return None;
    }
    let version = client
        .get(format!("{base}/get_version"))
        .send()
        .await
        .ok()?;
    let version: serde_json::Value = version.error_for_status().ok()?.json().await.ok()?;
    super::ecowitt::identify(ip, &version).map(Device::Gateway)
}

/// Every address of the networks, in their order, on both ports.
fn targets(nets: &[Ipv4Addr]) -> Vec<(Ipv4Addr, u16)> {
    let mut all = Vec::with_capacity(nets.len() * 508);
    for net in nets {
        let o = net.octets();
        for host in 1..=254u8 {
            let ip = Ipv4Addr::new(o[0], o[1], o[2], host);
            all.extend([(ip, 8080), (ip, 80)]);
        }
    }
    all
}

/// Search the networks in order until `budget` is used up. What was found by
/// then is returned; running out of time loses nothing.
pub async fn sweep(nets: &[Ipv4Addr], budget: Duration) -> Found {
    ask_all(targets(nets), budget).await
}

async fn ask_all(targets: Vec<(Ipv4Addr, u16)>, budget: Duration) -> Found {
    let deadline = Instant::now() + budget;
    let client =
        crate::net::client_opts(ANSWER, Some(CONNECT), &crate::sources::derived_user_agent());
    let mut answers = stream::iter(targets)
        .map(|(ip, port)| ask(client.clone(), ip, port))
        .buffer_unordered(AT_ONCE);
    let mut found = Found::default();
    while let Ok(Some(answer)) = tokio::time::timeout_at(deadline, answers.next()).await {
        match answer {
            Some(Device::Controller(c)) => found.controllers.push(c),
            Some(Device::Gateway(g)) => found.gateways.push(g),
            None => {}
        }
    }
    found.controllers = super::opensprinkler::one_per_address(found.controllers);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Json, Router};
    use serde_json::json;

    async fn device(router: Router) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        port
    }

    #[tokio::test]
    async fn running_out_of_time_keeps_what_was_found() {
        let quick =
            device(Router::new().route("/jo", get(|| async { Json(json!({"fwv": 221})) }))).await;
        let slow = device(Router::new().route(
            "/jo",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Json(json!({"fwv": 1}))
            }),
        ))
        .await;
        let home = Ipv4Addr::LOCALHOST;
        let found = ask_all(
            vec![(home, slow), (home, quick)],
            Duration::from_millis(900),
        )
        .await;
        assert_eq!(found.controllers.len(), 1, "{found:?}");
        assert_eq!(found.controllers[0].port, quick);
        assert_eq!(found.controllers[0].firmware.as_deref(), Some("221"));
    }

    #[test]
    fn the_first_network_is_asked_first_and_whole() {
        let all = targets(&[Ipv4Addr::new(192, 168, 1, 0), Ipv4Addr::new(172, 17, 0, 0)]);
        assert_eq!(all.len(), 2 * 254 * 2);
        assert_eq!(all[0], (Ipv4Addr::new(192, 168, 1, 1), 8080));
        assert_eq!(all[507], (Ipv4Addr::new(192, 168, 1, 254), 80));
        assert_eq!(all[508].0, Ipv4Addr::new(172, 17, 0, 1));
    }

    #[tokio::test]
    async fn another_web_server_is_not_a_device() {
        let other = device(Router::new().route("/jo", get(|| async { "<html>" }))).await;
        let found = ask_all(vec![(Ipv4Addr::LOCALHOST, other)], Duration::from_secs(2)).await;
        assert!(found.controllers.is_empty() && found.gateways.is_empty());
    }
}
