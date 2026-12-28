//! The ESPHome controller against a real ESPHome node.
//!
//! The nodes are ESPHome's own firmware built for a PC from
//! `tests/fixtures/esphome`. The Dockerfile's `esphome-proof` stage builds them
//! and runs this test (workflow "ESPHome node"), so it is ignored elsewhere.
//! `ESPHOME_NODES` names the directory with the programs.
#![cfg(feature = "ssr")]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use localsky::config::schema::EsphomeNativeConfig;
use localsky::controllers::EsphomeNative;
use localsky::failure::FailureCode;
use localsky::model::ValveUnread;
use localsky::ports::irrigation_controller::{ControllerError, IrrigationController};

const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
const OTHER_KEY: &str = "//////////////////////////////////////////8=";
const SPRINKLER: u16 = 6053;
const PLAIN: u16 = 6054;
const COMPONENT: u16 = 6055;

struct Node(Child);

impl Node {
    fn start(name: &str) -> Self {
        let nodes = PathBuf::from(std::env::var("ESPHOME_NODES").expect("ESPHOME_NODES"));
        let child = Command::new(nodes.join(name))
            .env("ESPHOME_PREFDIR", std::env::temp_dir())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the node starts");
        Self(child)
    }

    /// Hold the node where it is, with its relays as they are, or let it go on.
    /// To its clients it is as if the network had gone.
    fn hold(&self, hold: bool) {
        let signal = if hold { "STOP" } else { "CONT" };
        let command = format!("kill -{signal} {}", self.0.id());
        let done = Command::new("sh").arg("-c").arg(command).status().unwrap();
        assert!(done.success());
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn controller(port: u16, key: Option<&str>) -> EsphomeNative {
    let zones = [
        ("front", "switch.front_lawn"),
        ("back", "switch.back_lawn"),
        ("beds", "valve.garden_beds"),
        ("silent", "switch.says_nothing"),
    ];
    with_zones(port, key, &zones)
}

fn with_zones(port: u16, key: Option<&str>, zones: &[(&str, &str)]) -> EsphomeNative {
    let zones = zones.iter();
    let config = EsphomeNativeConfig {
        host: "127.0.0.1".into(),
        port,
        encryption_key: key.map(String::from),
        zone_entity_map: zones
            .map(|(slug, station)| (slug.to_string(), station.to_string()))
            .collect(),
    };
    EsphomeNative::new("esphome", config, &Default::default()).unwrap()
}

async fn seconds(seconds: u64) {
    tokio::time::sleep(Duration::from_secs(seconds)).await;
}

/// Wait for a connection, also after a restart.
async fn ready(controller: &EsphomeNative) {
    for _ in 0..90 {
        match controller.status_fresh().await {
            Ok(status) => {
                println!("connected: ESPHome {}", status.firmware.unwrap_or_default());
                return;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
    let last = controller.status().await.map(|_| ());
    panic!("no connection to the node: {last:?}");
}

/// Whether the node itself says that the zone is on.
async fn on(controller: &EsphomeNative, slug: &str) -> Option<bool> {
    let status = controller.status_fresh().await.unwrap();
    let mut zones = status.zone_states.into_iter();
    let zone = zones.find(|zone| zone.slug == slug).unwrap();
    zone.running_known.then_some(zone.running)
}

fn code<T: std::fmt::Debug>(result: Result<T, ControllerError>) -> FailureCode {
    let error = result.unwrap_err();
    println!("refused: {error}");
    error.diagnostic().code
}

#[tokio::test]
#[ignore = "needs a real ESPHome node: the esphome-proof stage of the Dockerfile"]
async fn a_real_node_waters_and_stops() {
    let node = Node::start("sprinkler");
    let plain = Node::start("plain");
    let c = controller(SPRINKLER, Some(KEY));
    ready(&c).await;

    let listed = c.discover_zones().await.unwrap();
    let mut stations: Vec<_> = listed.iter().map(|z| z.station_id.as_str()).collect();
    println!("zones: {listed:?}");
    stations.sort_unstable();
    assert_eq!(
        stations,
        [
            "switch.back_lawn",
            "switch.front_lawn",
            "switch.says_nothing",
            "valve.garden_beds"
        ],
        "without the node's own setting"
    );

    // On and off, by the node's own word.
    assert_eq!(on(&c, "front").await, Some(false));
    c.run_zone("front", 60).await.unwrap();
    assert_eq!(on(&c, "front").await, Some(true));
    assert_eq!(on(&c, "back").await, Some(false));
    c.stop_zone("front").await.unwrap();
    assert_eq!(on(&c, "front").await, Some(false));
    // A stop of a zone that is off already: the node reports no change, and it
    // is confirmed all the same.
    c.stop_zone("front").await.unwrap();
    println!("a switch turned on and off, and off again");

    c.run_zone("beds", 60).await.unwrap();
    assert_eq!(on(&c, "beds").await, Some(true));
    c.stop_zone("beds").await.unwrap();
    assert_eq!(on(&c, "beds").await, Some(false));
    println!("a valve opened and shut");

    // The zone's own timer.
    c.run_zone("back", 3).await.unwrap();
    assert_eq!(on(&c, "back").await, Some(true));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(on(&c, "back").await, Some(false));
    println!("a run ended by its timer");

    // An entity that never reports.
    assert_eq!(
        code(c.run_zone("silent", 1).await),
        FailureCode::EsphomeUnconfirmed
    );
    let status = c.status_fresh().await.unwrap();
    let never = [("silent".to_string(), ValveUnread::NotReported)];
    assert_eq!(c.unread_valves(&status).await, never);

    // Everything off at once; the silent one is named, the others are off.
    c.run_zone("front", 60).await.unwrap();
    c.run_zone("back", 60).await.unwrap();
    assert_eq!(code(c.stop_all().await), FailureCode::EsphomeUnconfirmed);
    for slug in ["front", "back", "beds"] {
        assert_eq!(on(&c, slug).await, Some(false), "{slug}");
    }
    println!("all zones off");

    // Every way the keys can disagree, in the node's own answers.
    let refused = [
        (SPRINKLER, Some(OTHER_KEY), FailureCode::EsphomeKey),
        (SPRINKLER, None, FailureCode::EsphomeKeyMissing),
        (PLAIN, Some(KEY), FailureCode::EsphomePlaintext),
    ];
    for (port, key, expected) in refused {
        let wrong = controller(port, key);
        assert_eq!(code(wrong.status().await), expected);
    }
    let open = controller(PLAIN, None);
    ready(&open).await;
    open.run_zone("front", 60).await.unwrap();
    open.stop_zone("front").await.unwrap();
    println!("a node without encryption");
    drop(plain);

    // The node restarts while a zone is on.
    c.run_zone("front", 600).await.unwrap();
    drop(node);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(c.status().await.is_err());
    assert_eq!(
        code(c.stop_zone("front").await),
        FailureCode::EsphomeDisconnected
    );
    let node = Node::start("sprinkler");
    ready(&c).await;
    // By its own word, before anything was sent to it.
    assert_eq!(on(&c, "front").await, Some(false));
    c.stop_zone("front").await.unwrap();
    c.run_zone("back", 60).await.unwrap();
    assert_eq!(on(&c, "back").await, Some(true));
    c.stop_zone("back").await.unwrap();
    println!("connected again after the node's restart");

    // The network goes in the middle of a run, and the run's end falls in that
    // time. Nobody but the run's own timer closes the zone here.
    c.run_zone("front", 45).await.unwrap();
    node.hold(true);
    seconds(40).await;
    assert!(c.status().await.is_err(), "it knows");
    seconds(10).await;
    node.hold(false);
    ready(&c).await;
    seconds(5).await;
    assert_eq!(on(&c, "front").await, Some(false));
    println!("closed as soon as the node was back");
}

/// ESPHome's own `sprinkler` component: one valve at a time, an off to any of
/// its valves ends all watering, and a valve opens after a delay.
#[tokio::test]
#[ignore = "needs a real ESPHome node: the esphome-proof stage of the Dockerfile"]
async fn a_real_sprinkler_component_waters_the_zones_it_is_told_to() {
    let _node = Node::start("component");
    let zones = [
        ("front", "switch.front_lawn"),
        ("back", "switch.back_lawn"),
        ("slow", "switch.slow_bed"),
    ];
    let c = with_zones(COMPONENT, Some(KEY), &zones);
    ready(&c).await;
    let listed = c.discover_zones().await.unwrap();
    let mut stations: Vec<_> = listed.iter().map(|z| z.station_id.as_str()).collect();
    stations.sort_unstable();
    // ESPHome does not mark the switch for the whole yard. The guide says that
    // it is not a zone.
    let expected = [
        "switch.back_lawn",
        "switch.front_lawn",
        "switch.slow_bed",
        "switch.whole_yard",
    ];
    assert_eq!(stations, expected);
    // As at LocalSky's start.
    c.stop_all().await.unwrap();

    // A run ends by its timer, the next zone starts, and half a minute later
    // the deadline check stops the first one once more.
    c.run_zone("front", 5).await.unwrap();
    assert_eq!(on(&c, "front").await, Some(true));
    seconds(7).await;
    assert_eq!(on(&c, "front").await, Some(false));
    c.run_zone("back", 300).await.unwrap();
    assert_eq!(on(&c, "back").await, Some(true));
    c.stop_zone("front").await.unwrap();
    seconds(5).await;
    assert_eq!(on(&c, "back").await, Some(true), "ended by the other stop");
    c.stop_zone("back").await.unwrap();
    assert_eq!(on(&c, "back").await, Some(false));
    println!("component: the stop of an ended zone left the next one on");

    // A zone that another one replaced: its timer is still set.
    c.run_zone("front", 12).await.unwrap();
    c.run_zone("back", 300).await.unwrap();
    assert_eq!(on(&c, "front").await, Some(false));
    seconds(15).await;
    assert_eq!(on(&c, "back").await, Some(true), "ended by the other timer");
    c.stop_zone("back").await.unwrap();
    println!("component: the timer of a replaced zone left the other one on");

    // Twenty seconds from the start to the open valve. The switch says "on" at
    // once all the same. Left alone the valve opens; stopped in time it never
    // does.
    assert_eq!(
        code(c.run_zone("slow", 300).await),
        FailureCode::EsphomeUnconfirmed
    );
    seconds(10).await;
    assert_eq!(on(&c, "slow").await, Some(true));
    c.stop_zone("slow").await.unwrap();
    // The component takes no new start until its delays are over.
    seconds(23).await;
    assert_eq!(
        code(c.run_zone("slow", 300).await),
        FailureCode::EsphomeUnconfirmed
    );
    assert_eq!(on(&c, "slow").await, Some(false));
    c.stop_zone("slow").await.unwrap();
    seconds(10).await;
    assert_eq!(on(&c, "slow").await, Some(false));
    println!("component: a start that was still waiting is closed");
}
