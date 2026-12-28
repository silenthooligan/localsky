//! The adapter against a node that speaks the protocol inside the test. The
//! same rules run against a real one in `tests/esphome_node.rs`.

use std::collections::BTreeMap;
use std::sync::Mutex as StdMutex;

use tokio::sync::Notify;
use tokio::time::sleep;

use super::connection::{Domain, Key, ENTITIES_MAX};
use super::wire::{id, Fields, Link, Payload};
use super::*;
use crate::controllers::dispatch::valve_may_have_opened;

/// A network in memory. These tests run on a paused clock, which jumps to the
/// next timer as soon as every task waits. A real socket needs a moment that no
/// task sees, and on macOS that was enough to jump past a time limit.
pub(super) mod network {
    use std::collections::BTreeMap;
    use std::io::{Error, ErrorKind, Result};
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::Mutex;

    use tokio::io::{duplex, DuplexStream};
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

    pub type Stream = DuplexStream;

    /// Who listens, by port, for all tests of the process.
    static PORTS: Mutex<BTreeMap<u16, UnboundedSender<Stream>>> = Mutex::new(BTreeMap::new());
    /// No port is given out twice: a controller may still ask for a node that
    /// is gone, and must not find another test's.
    static NEXT: AtomicU16 = AtomicU16::new(1);

    pub async fn connect(address: SocketAddr) -> Result<Stream> {
        let refused = || Error::from(ErrorKind::ConnectionRefused);
        let ports = PORTS.lock().unwrap();
        let listener = ports.get(&address.port()).ok_or_else(refused)?;
        let (ours, theirs) = duplex(64 * 1024);
        listener.send(theirs).map_err(|_| refused())?;
        Ok(ours)
    }

    /// The port is closed when this is dropped.
    pub struct Listener {
        pub port: u16,
        incoming: UnboundedReceiver<Stream>,
    }

    impl Listener {
        /// Port 0 is any free one.
        pub fn bind(port: u16) -> Self {
            let port = match port {
                0 => NEXT.fetch_add(1, Ordering::Relaxed),
                port => port,
            };
            let (sender, incoming) = unbounded_channel();
            let before = PORTS.lock().unwrap().insert(port, sender);
            assert!(before.is_none(), "{port} is taken");
            Self { port, incoming }
        }

        pub async fn accept(&mut self) -> Option<Stream> {
            self.incoming.recv().await
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            PORTS.lock().unwrap().remove(&self.port);
        }
    }
}

pub(crate) const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

const FRONT: u32 = 0x1111_1111;
const BACK: u32 = 0x2222_2222;
const BEDS: u32 = 0x3333_3333;
const RESTART: u32 = 0x4444_4444;

/// What the node's relays do and what it was told.
#[derive(Default)]
struct Relays {
    on: BTreeMap<u32, bool>,
    /// Every command, with when it came.
    commands: Vec<(Instant, u32, bool)>,
    /// Commands arrive and change nothing.
    stuck: bool,
    /// Nothing is answered.
    mute: bool,
    /// The next message of this kind is answered with what ends LocalSky's task.
    fatal: Option<u16>,
    /// How long the node takes over each message.
    lag: Duration,
    /// The network is gone and the relays stay as they are.
    away: bool,
    /// The front lawn goes by another name since the node's last update.
    renamed: bool,
    /// This many switches more.
    more: usize,
    component: Option<Component>,
    connections: Vec<Instant>,
    pongs: usize,
}

/// ESPHome's `sprinkler` component, as its source of 2026.12.2 has it.
struct Component {
    /// From a start to the open valve.
    delay: Duration,
    /// The valve that opens, and when.
    opens: Option<(Instant, u32)>,
    /// The last command. Its switch repeats it until the node's next round.
    told: Option<(Instant, u32, bool)>,
}

impl Relays {
    /// Carry out a command.
    fn switch(&mut self, key: u32, on: bool) {
        let now = Instant::now();
        let Some(component) = &mut self.component else {
            self.on.insert(key, on);
            return;
        };
        component.told = Some((now, key, on));
        component.opens = on.then_some((now + component.delay, key));
        // An "off" to any valve ends all watering, and a start ends the others.
        self.on.values_mut().for_each(|open| *open = false);
    }

    fn catch_up(&mut self) {
        let opens = self.component.as_mut().map(|c| &mut c.opens);
        if let Some((_, key)) = opens.and_then(|o| o.take_if(|(at, _)| *at <= Instant::now())) {
            self.on.insert(key, true);
        }
    }

    /// What the node says about all its relays.
    fn states(&mut self) -> Vec<(u16, Payload)> {
        self.catch_up();
        let round = Duration::from_millis(16);
        let told = self.component.as_ref().and_then(|c| c.told);
        let told = told.filter(|(at, ..)| at.elapsed() < round);
        let said = |key: u32, on: bool| match told {
            Some((_, last, told)) if last == key => told,
            _ => on,
        };
        let relays = self.on.iter();
        relays
            .map(|(&key, &on)| state(key, said(key, on)))
            .collect()
    }
}

pub(crate) struct Node {
    port: u16,
    relays: Arc<StdMutex<Relays>>,
    hang_up: Arc<Notify>,
    accept: JoinHandle<()>,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.accept.abort();
        self.hang_up.notify_waiters();
    }
}

impl Node {
    pub(crate) async fn start(key: Option<&str>) -> Self {
        Self::at(0, key).await
    }

    async fn at(port: u16, key: Option<&str>) -> Self {
        let mut listener = network::Listener::bind(port);
        let port = listener.port;
        let relays = Arc::new(StdMutex::new(Relays {
            on: [FRONT, BACK, BEDS, RESTART].map(|key| (key, false)).into(),
            ..Relays::default()
        }));
        let hang_up = Arc::new(Notify::new());
        let key = key.map(|key| crate::station_id::esphome_key(key).unwrap());
        let (theirs, stop) = (relays.clone(), hang_up.clone());
        let accept = tokio::spawn(async move {
            while let Some(stream) = listener.accept().await {
                theirs.lock().unwrap().connections.push(Instant::now());
                if theirs.lock().unwrap().away {
                    continue;
                }
                let (relays, stop) = (theirs.clone(), stop.clone());
                tokio::spawn(async move {
                    let hung_up = stop.notified();
                    let served = async {
                        let mut link = Link::accept(stream, key.as_ref()).await?;
                        serve(&mut link, &relays).await
                    };
                    tokio::select! {
                        _ = served => {}
                        () = hung_up => {}
                    }
                });
            }
        });
        Self {
            port,
            relays,
            hang_up,
            accept,
        }
    }

    /// Pull its plug: the port is closed when this returns.
    async fn stop(mut self) {
        self.accept.abort();
        let _ = (&mut self.accept).await;
    }

    /// The network goes, or comes back.
    fn away(&self, away: bool) {
        self.set(|relays| relays.away = away);
        self.hang_up.notify_waiters();
    }

    fn component(&self, delay: Duration) {
        self.set(|relays| {
            relays.component = Some(Component {
                delay,
                opens: None,
                told: None,
            })
        });
    }

    pub(crate) fn controller(&self, key: Option<&str>) -> EsphomeNative {
        controller(self.port, key)
    }

    fn set(&self, change: impl FnOnce(&mut Relays)) {
        change(&mut self.relays.lock().unwrap());
    }

    fn commands(&self) -> Vec<(u32, bool)> {
        let relays = self.relays.lock().unwrap();
        let told = relays.commands.iter();
        told.map(|(_, key, on)| (*key, *on)).collect()
    }

    /// The seconds between a command and the one before it.
    fn gap(&self, index: usize) -> u64 {
        let relays = self.relays.lock().unwrap();
        let at = |index: usize| relays.commands[index].0;
        (at(index) - at(index - 1)).as_secs()
    }

    fn is_on(&self, key: u32) -> bool {
        let mut relays = self.relays.lock().unwrap();
        relays.catch_up();
        relays.on[&key]
    }
}

fn built(config: EsphomeNativeConfig) -> ControllerResult<EsphomeNative> {
    EsphomeNative::new("esphome_test", config, &Tasks::new())
}

fn controller(port: u16, key: Option<&str>) -> EsphomeNative {
    built(three_zones(port, key)).unwrap()
}

fn three_zones(port: u16, key: Option<&str>) -> EsphomeNativeConfig {
    EsphomeNativeConfig {
        host: "127.0.0.1".into(),
        port,
        encryption_key: key.map(String::from),
        zone_entity_map: [
            ("front", "switch.front_lawn"),
            ("back", "switch.back_lawn"),
            ("beds", "valve.beds"),
        ]
        .map(|(slug, station)| (slug.to_string(), station.to_string()))
        .into(),
    }
}

fn switch(key: u32, name: &str, category: u64) -> (u16, Payload) {
    let entity = Payload::default()
        .fixed32(2, key)
        .text(3, name)
        .uint(8, category);
    (id::LIST_SWITCH, entity)
}

fn state(key: u32, on: bool) -> (u16, Payload) {
    let state = Payload::default().fixed32(1, key);
    match key {
        BEDS => (
            id::VALVE_STATE,
            state.float(2, if on { 1.0 } else { 0.0 }).uint(3, 0),
        ),
        _ => (id::SWITCH_STATE, state.flag(2, on)),
    }
}

async fn serve(link: &mut Link, relays: &StdMutex<Relays>) -> super::wire::WireResult<()> {
    loop {
        let message = link.receive().await?;
        let lag = relays.lock().unwrap().lag;
        if !lag.is_zero() && message.id != id::PING_RESPONSE {
            sleep(lag).await;
        }
        let fields = Fields::read(&message.payload)?;
        let mut answer = Vec::new();
        match message.id {
            id::HELLO_REQUEST => answer.push((id::HELLO_RESPONSE, Payload::default().uint(1, 1))),
            id::DEVICE_INFO_REQUEST => answer.push((
                id::DEVICE_INFO_RESPONSE,
                Payload::default().text(2, "sprinkler").text(4, "2026.12.2"),
            )),
            id::LIST_ENTITIES_REQUEST => {
                let (renamed, more) = {
                    let relays = relays.lock().unwrap();
                    (relays.renamed, relays.more)
                };
                let front = if renamed { "Street" } else { "Front Lawn" };
                answer.push(switch(FRONT, front, 0));
                answer.push(switch(BACK, "Back Lawn", 0));
                answer.push(switch(RESTART, "Restart", 1));
                answer.extend((0..more).map(|n| switch(n as u32, &format!("Light {n}"), 0)));
                let valve = Payload::default().fixed32(2, BEDS).text(3, "Beds");
                answer.push((id::LIST_VALVE, valve));
                answer.push((id::LIST_DONE, Payload::default()));
            }
            id::SUBSCRIBE_STATES => {
                answer.extend(relays.lock().unwrap().states());
                // A node may ask at any time whether its client is there.
                answer.push((id::PING_REQUEST, Payload::default()));
            }
            id::PING_REQUEST => answer.push((id::PING_RESPONSE, Payload::default())),
            id::PING_RESPONSE => relays.lock().unwrap().pongs += 1,
            id::SWITCH_COMMAND | id::VALVE_COMMAND => {
                let key = fields.fixed32(1);
                let on = match message.id {
                    id::SWITCH_COMMAND => fields.flag(2),
                    _ => fields.flag(2) && fields.float(3) > 0.0,
                };
                let mut relays = relays.lock().unwrap();
                relays.commands.push((Instant::now(), key, on));
                // Like ESPHome: a state that does not change is not reported.
                let changes = relays.component.is_some() || relays.on[&key] != on;
                if !relays.stuck && changes {
                    relays.switch(key, on);
                    answer.push(state(key, on));
                }
            }
            _ => {}
        }
        if relays.lock().unwrap().mute {
            continue;
        }
        let fatal = |on: &mut u16| *on == message.id;
        if relays.lock().unwrap().fatal.take_if(fatal).is_some() {
            answer.push((id::TEST_PANIC, Payload::default()));
        }
        link.send(&answer).await?;
    }
}

/// A controller that has connected.
async fn connected(node: &Node) -> EsphomeNative {
    let controller = node.controller(Some(KEY));
    controller.status().await.expect("connected");
    controller
}

fn code(error: &ControllerError) -> FailureCode {
    error.diagnostic().code
}

async fn zone(controller: &EsphomeNative, slug: &str) -> ZoneRuntimeStatus {
    let status = controller.status_fresh().await.unwrap();
    let mut zones = status.zone_states.into_iter();
    zones.find(|zone| zone.slug == slug).unwrap()
}

#[tokio::test(start_paused = true)]
async fn it_connects_with_the_key_and_lists_what_can_be_a_zone() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    let status = controller.status_fresh().await.unwrap();
    assert_eq!(status.firmware.as_deref(), Some("2026.12.2"));
    assert!(status.zone_states.iter().all(|z| z.running_known));
    let zones = controller.discover_zones().await.unwrap();
    let zones: Vec<_> = zones.into_iter().map(|z| (z.station_id, z.name)).collect();
    // The restart switch is a setting of the node.
    let expected = [
        ("switch.front_lawn", "Front Lawn"),
        ("switch.back_lawn", "Back Lawn"),
        ("valve.beds", "Beds"),
    ];
    let expected = expected.map(|(s, n)| (s.to_string(), n.to_string()));
    assert_eq!(zones, expected);
    assert!(node.relays.lock().unwrap().pongs > 0, "it answers pings");
}

#[tokio::test(start_paused = true)]
async fn every_way_the_keys_can_disagree_is_told_apart() {
    let other = "//////////////////////////////////////////8=";
    for (node_has, entered, expected) in [
        (Some(KEY), Some(other), FailureCode::EsphomeKey),
        (Some(KEY), None, FailureCode::EsphomeKeyMissing),
        (None, Some(KEY), FailureCode::EsphomePlaintext),
    ] {
        let node = Node::start(node_has).await;
        let controller = node.controller(entered);
        let error = controller.status().await.unwrap_err();
        assert_eq!(code(&error), expected);
        assert!(matches!(error, ControllerError::AuthFailed(_)));
        let refused = controller.run_zone("front", 60).await.unwrap_err();
        assert_eq!(code(&refused), expected, "a run says it too");
        assert!(node.commands().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_node_without_encryption_works_without_a_key() {
    let node = Node::start(None).await;
    let controller = node.controller(None);
    controller.status().await.unwrap();
    controller.run_zone("beds", 60).await.unwrap();
    assert!(node.is_on(BEDS));
    controller.stop_zone("beds").await.unwrap();
    assert!(!node.is_on(BEDS));
}

#[tokio::test(start_paused = true)]
async fn a_run_ends_by_its_own_timer() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    let run = controller.run_zone("front", 300).await.unwrap();
    assert_eq!(run.planned_duration_s, 300);
    assert!(zone(&controller, "front").await.running);
    assert!(!zone(&controller, "back").await.running);
    sleep(Duration::from_secs(310)).await;
    assert_eq!(node.commands(), [(FRONT, true), (FRONT, false)]);
    assert_eq!(node.gap(1), 300);
    assert!(!zone(&controller, "front").await.running);
}

#[tokio::test(start_paused = true)]
async fn a_stopped_runs_timer_does_not_close_the_next_run() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    sleep(Duration::from_secs(30)).await;
    controller.stop_zone("front").await.unwrap();
    controller.run_zone("front", 600).await.unwrap();
    sleep(Duration::from_secs(120)).await;
    assert!(node.is_on(FRONT), "the first run's timer closed the second");
    sleep(Duration::from_secs(600)).await;
    assert!(!node.is_on(FRONT));
    assert_eq!(node.commands().len(), 4);
}

#[tokio::test(start_paused = true)]
async fn a_new_run_replaces_only_its_own_zones_timer() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    controller.run_zone("back", 60).await.unwrap();
    sleep(Duration::from_secs(30)).await;
    controller.run_zone("front", 600).await.unwrap();
    sleep(Duration::from_secs(60)).await;
    assert!(node.is_on(FRONT));
    assert!(!node.is_on(BACK));
}

#[tokio::test(start_paused = true)]
async fn timers_end_with_the_controller() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    drop(controller);
    sleep(Duration::from_secs(120)).await;
    assert_eq!(node.commands(), [(FRONT, true)]);
}

/// A page that is closed while the node is slow to answer.
#[tokio::test(start_paused = true)]
async fn a_caller_that_goes_away_leaves_the_timer_behind() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    node.set(|relays| relays.stuck = true);
    let run = controller.run_zone("front", 60);
    assert!(tokio::time::timeout(Duration::from_secs(2), run)
        .await
        .is_err());
    assert_eq!(node.commands(), [(FRONT, true)]);
    sleep(Duration::from_secs(120)).await;
    assert_eq!(node.commands(), [(FRONT, true), (FRONT, false)]);
}

#[tokio::test(start_paused = true)]
async fn without_a_connection_nothing_is_sent_not_even_later() {
    let node = Node::start(Some(KEY)).await;
    let port = node.port;
    node.stop().await;
    let controller = controller(port, Some(KEY));
    let error = controller.run_zone("front", 60).await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeDisconnected);
    let error = controller.stop_all().await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeDisconnected);
    assert_eq!(
        code(&controller.status().await.unwrap_err()),
        FailureCode::Connection
    );
    let node = Node::at(port, Some(KEY)).await;
    sleep(Duration::from_secs(90)).await;
    controller.status().await.expect("connected by itself");
    assert!(node.commands().is_empty(), "{:?}", node.commands());
}

/// At startup the zones are closed as soon as the device is there.
#[tokio::test(start_paused = true)]
async fn startup_waits_for_the_connection_before_it_closes_the_zones() {
    let node = Node::start(Some(KEY)).await;
    let registry = crate::controllers::ControllerRegistry::new();
    let controller: Arc<dyn IrrigationController> = Arc::new(node.controller(Some(KEY)));
    registry.set(vec![(controller, true)]);
    let unconfirmed = registry.reconcile_stop_all().await;
    assert!(unconfirmed.is_empty(), "{unconfirmed:?}");
    assert_eq!(node.commands().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_run_the_node_does_not_confirm_may_be_open_and_is_closed_in_time() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    node.set(|relays| relays.stuck = true);
    let error = controller.run_zone("front", 60).await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeUnconfirmed);
    assert!(valve_may_have_opened(&error));
    assert_eq!(node.commands(), [(FRONT, true)], "sent once, never again");
    sleep(Duration::from_secs(120)).await;
    assert_eq!(node.commands(), [(FRONT, true), (FRONT, false)]);
}

#[tokio::test(start_paused = true)]
async fn stopped_means_that_the_node_says_off() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    node.set(|relays| relays.stuck = true);
    for error in [
        controller.stop_zone("front").await.unwrap_err(),
        controller.stop_all().await.unwrap_err(),
    ] {
        assert_eq!(code(&error), FailureCode::EsphomeUnconfirmed);
        // The node answers. Silence would keep every zone from being watered.
        assert!(matches!(error, ControllerError::Remote(_)));
    }
    // The stop did not take, so the run's own timer still has to close it.
    node.set(|relays| relays.stuck = false);
    sleep(Duration::from_secs(120)).await;
    assert!(!node.is_on(FRONT));
}

/// A node reports nothing when a switch was already off, and a stop has to be
/// confirmed all the same.
#[tokio::test(start_paused = true)]
async fn a_stop_of_a_zone_that_is_off_is_confirmed() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    controller.stop_zone("front").await.unwrap();
    controller.stop_all().await.unwrap();
    assert_eq!(node.commands().len(), 4);
}

/// The reaper's stop comes half a minute after every run. Where a `sprinkler`
/// component waters the next zone by then, an off to the first would end it.
#[tokio::test(start_paused = true)]
async fn a_stop_of_a_zone_that_has_ended_leaves_the_next_one_on() {
    let node = Node::start(Some(KEY)).await;
    node.component(Duration::ZERO);
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    sleep(Duration::from_secs(62)).await;
    controller.run_zone("back", 600).await.unwrap();
    sleep(Duration::from_secs(28)).await;
    controller.stop_zone("front").await.unwrap();
    assert!(node.is_on(BACK), "the off to one zone closed the other");
    let expected = [(FRONT, true), (FRONT, false), (BACK, true)];
    assert_eq!(node.commands(), expected);
    controller.stop_zone("back").await.unwrap();
    assert!(!node.is_on(BACK));
}

/// A zone that another one replaced has ended too, and its timer is still set.
#[tokio::test(start_paused = true)]
async fn the_timer_of_a_replaced_zone_leaves_the_other_one_on() {
    let node = Node::start(Some(KEY)).await;
    node.component(Duration::ZERO);
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    sleep(Duration::from_secs(30)).await;
    controller.run_zone("back", 600).await.unwrap();
    assert!(!node.is_on(FRONT));
    sleep(Duration::from_secs(60)).await;
    assert!(node.is_on(BACK), "the first zone's timer closed the second");
    sleep(Duration::from_secs(600)).await;
    assert!(!node.is_on(BACK));
}

/// The component's switch says "on" at once and "off" until the valve opens.
#[tokio::test(start_paused = true)]
async fn a_start_that_still_waits_in_the_component_is_closed() {
    let node = Node::start(Some(KEY)).await;
    node.component(Duration::from_secs(25));
    let controller = connected(&node).await;
    let error = controller.run_zone("front", 600).await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeUnconfirmed);
    assert!(!zone(&controller, "front").await.running, "not open yet");
    controller.stop_zone("front").await.unwrap();
    assert_eq!(node.commands(), [(FRONT, true), (FRONT, false)]);
    sleep(Duration::from_secs(60)).await;
    assert!(!node.is_on(FRONT), "the valve opened after its stop");
}

/// Five seconds between two valves is the pause ESPHome's own examples have.
#[tokio::test(start_paused = true)]
async fn a_start_counts_once_the_valve_is_open() {
    let node = Node::start(Some(KEY)).await;
    node.component(Duration::from_secs(8));
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    assert!(node.is_on(FRONT));
    sleep(Duration::from_secs(70)).await;
    assert!(!node.is_on(FRONT));
}

/// A slow node, and the next zone started while the end of the last one is
/// still being asked about.
#[tokio::test(start_paused = true)]
async fn a_start_in_the_middle_of_a_stop_is_not_undone_by_it() {
    let node = Node::start(Some(KEY)).await;
    node.component(Duration::ZERO);
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    sleep(Duration::from_secs(59)).await;
    node.set(|relays| relays.lag = Duration::from_millis(500));
    sleep(Duration::from_millis(2300)).await;
    controller.run_zone("back", 600).await.unwrap();
    sleep(Duration::from_secs(30)).await;
    assert_eq!(node.commands(), [(FRONT, true), (BACK, true)]);
    assert!(node.is_on(BACK));
}

/// Until the node has said off once, a start from before LocalSky's restart may
/// still be on its way.
#[tokio::test(start_paused = true)]
async fn the_first_stop_after_a_start_of_localsky_is_always_sent() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    controller.stop_zone("front").await.unwrap();
    controller.stop_zone("front").await.unwrap();
    assert_eq!(node.commands(), [(FRONT, false)], "and the next one is not");
    // Opened by somebody else: closed.
    node.set(|relays| relays.switch(FRONT, true));
    controller.stop_zone("front").await.unwrap();
    assert!(!node.is_on(FRONT));
    // After two minutes none can be on its way any more. An off that is not
    // needed would end the watering of another zone.
    sleep(OLD_START).await;
    controller.stop_zone("back").await.unwrap();
    assert_eq!(node.commands(), [(FRONT, false); 2]);
}

/// The network goes in the middle of a run and the relay stays on.
#[tokio::test(start_paused = true)]
async fn an_off_that_could_not_be_sent_is_sent_when_the_node_is_back() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    sleep(Duration::from_secs(30)).await;
    node.away(true);
    sleep(Duration::from_secs(600)).await;
    assert!(node.is_on(FRONT));
    node.away(false);
    sleep(Duration::from_secs(35)).await;
    assert!(!node.is_on(FRONT), "nobody closed it");
    sleep(Duration::from_secs(600)).await;
    assert_eq!(node.commands(), [(FRONT, true), (FRONT, false)], "once");
}

#[tokio::test(start_paused = true)]
async fn an_off_that_is_owed_does_not_close_a_newer_run() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    node.away(true);
    sleep(Duration::from_secs(120)).await;
    node.away(false);
    while controller.run_zone("front", 600).await.is_err() {
        sleep(Duration::from_millis(100)).await;
    }
    sleep(Duration::from_secs(300)).await;
    assert!(node.is_on(FRONT));
    sleep(Duration::from_secs(310)).await;
    assert!(!node.is_on(FRONT));
}

/// Another device at the address, or a firmware with other names.
#[tokio::test(start_paused = true)]
async fn stop_all_does_not_claim_what_it_could_not_do() {
    let node = Node::start(Some(KEY)).await;
    let config = |zones: &[(&str, &str)]| EsphomeNativeConfig {
        host: "127.0.0.1".into(),
        port: node.port,
        encryption_key: Some(KEY.into()),
        zone_entity_map: zones
            .iter()
            .map(|(slug, station)| (slug.to_string(), station.to_string()))
            .collect(),
    };
    let none_fits = config(&[("a", "switch.one"), ("b", "valve.two")]);
    let controller = built(none_fits).unwrap();
    controller.status().await.unwrap();
    let error = controller.stop_all().await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeNoEntity);
    // An answer too.
    assert!(matches!(error, ControllerError::Remote(_)));

    let two = config(&[("front", "switch.front_lawn"), ("back", "switch.back_lawn")]);
    let controller = built(two).unwrap();
    controller.status().await.unwrap();
    controller.run_zone("front", 600).await.unwrap();
    controller.run_zone("back", 600).await.unwrap();
    node.set(|relays| relays.renamed = true);
    node.hang_up.notify_waiters();
    sleep(Duration::from_secs(5)).await;
    let error = controller.stop_all().await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeNoEntity);
    assert!(!node.is_on(BACK), "the other zone is closed all the same");
    assert!(node.is_on(FRONT));
}

#[tokio::test(start_paused = true)]
async fn a_zone_whose_entity_is_gone_does_not_hold_the_others() {
    let node = Node::start(Some(KEY)).await;
    let mut config = EsphomeNativeConfig {
        host: "127.0.0.1".into(),
        port: node.port,
        encryption_key: Some(KEY.into()),
        zone_entity_map: BTreeMap::new(),
    };
    for (slug, station) in [("a", "switch.renamed"), ("b", "switch.back_lawn")] {
        config.zone_entity_map.insert(slug.into(), station.into());
    }
    let controller = built(config).unwrap();
    controller.status().await.unwrap();
    controller.run_zone("b", 60).await.unwrap();
    let missing = controller.run_zone("a", 60).await.unwrap_err();
    assert!(matches!(missing, ControllerError::ZoneUnknown(_)));
    controller.stop_all().await.unwrap();
    assert!(!node.is_on(BACK));
    assert!(!zone(&controller, "a").await.running_known);
}

#[tokio::test(start_paused = true)]
async fn it_connects_again_after_the_node_restarted() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    controller.run_zone("front", 600).await.unwrap();
    let port = node.port;
    node.stop().await;
    sleep(Duration::from_secs(1)).await;
    assert!(controller.status().await.is_err(), "it knows");
    let error = controller.stop_zone("front").await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeDisconnected);
    let node = Node::at(port, Some(KEY)).await;
    sleep(Duration::from_secs(60)).await;
    assert!(
        !zone(&controller, "front").await.running,
        "off after a restart"
    );
    controller.run_zone("back", 60).await.unwrap();
    assert_eq!(node.commands(), [(BACK, true)]);
}

/// The other end is gone and nobody said so: a pulled plug.
#[tokio::test(start_paused = true)]
async fn a_node_that_falls_silent_is_given_up() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    node.set(|relays| relays.mute = true);
    let error = controller.run_zone("front", 60).await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeUnanswered);
    assert!(valve_may_have_opened(&error));
    sleep(Duration::from_secs(10)).await;
    assert!(controller.status().await.is_err());
    node.set(|relays| relays.mute = false);
    sleep(Duration::from_secs(60)).await;
    controller.status_fresh().await.unwrap();
}

/// The task fails while a stop waits for its answer: that is no answer, and
/// the task starts again with a connection of its own.
#[tokio::test(start_paused = true)]
async fn a_connection_that_fails_starts_again_and_confirms_nothing() {
    let node = Node::start(Some(KEY)).await;
    let tasks = Tasks::new();
    let config = three_zones(node.port, Some(KEY));
    let controller = EsphomeNative::new("esphome_test", config, &tasks).unwrap();
    controller.status().await.unwrap();
    controller.run_zone("front", 600).await.unwrap();
    node.set(|relays| {
        relays.stuck = true;
        relays.fatal = Some(id::SWITCH_COMMAND);
    });
    let began = Instant::now();
    let error = controller.stop_zone("front").await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeUnanswered);
    assert!(began.elapsed().as_secs() < 5, "it does not wait for nobody");
    // Refused until the task is back.
    let error = controller.stop_zone("front").await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeDisconnected);

    node.set(|relays| relays.stuck = false);
    sleep(Duration::from_secs(5)).await;
    let task = tasks.report().remove(0);
    assert_eq!(
        (task.name.as_str(), task.restarts),
        ("esphome_controller:1", 1)
    );
    controller.stop_zone("front").await.unwrap();
    let expected = [(FRONT, true), (FRONT, false), (FRONT, false)];
    assert_eq!(node.commands(), expected);

    // The Test button in the settings connects for a moment as well.
    drop(controller);
    sleep(Duration::from_secs(1)).await;
    assert!(tasks.report().is_empty(), "it ends with its controller");
}

#[tokio::test(start_paused = true)]
async fn an_off_that_is_owed_outlives_a_connection_that_fails() {
    let node = Node::start(Some(KEY)).await;
    let controller = connected(&node).await;
    controller.run_zone("front", 60).await.unwrap();
    node.away(true);
    sleep(Duration::from_secs(120)).await;
    node.set(|relays| relays.fatal = Some(id::SUBSCRIBE_STATES));
    node.away(false);
    sleep(Duration::from_secs(60)).await;
    assert!(node.relays.lock().unwrap().fatal.is_none(), "it failed");
    assert!(!node.is_on(FRONT), "nobody closed it");
    assert_eq!(node.commands(), [(FRONT, true), (FRONT, false)], "once");
}

#[tokio::test(start_paused = true)]
async fn the_wait_between_attempts_grows_to_a_cap() {
    let other = "//////////////////////////////////////////8=";
    let node = Node::start(Some(KEY)).await;
    let _controller = node.controller(Some(other));
    sleep(Duration::from_secs(200)).await;
    let attempts = node.relays.lock().unwrap().connections.clone();
    let waits: Vec<_> = attempts
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).as_secs())
        .collect();
    assert_eq!(waits[..7], [1, 2, 4, 8, 16, 30, 30], "{waits:?}");
}

/// A broken node lists switches without an end, and reports what it never
/// listed.
#[tokio::test(start_paused = true)]
async fn a_node_cannot_fill_the_memory() {
    let node = Node::start(Some(KEY)).await;
    node.set(|relays| {
        relays.on.insert(0x9999_9999, true);
        relays.more = ENTITIES_MAX - 4;
    });
    let controller = connected(&node).await;
    controller.status_fresh().await.unwrap();
    let view = controller.connection.view();
    assert_eq!(view.entities.len(), ENTITIES_MAX);
    assert_eq!(view.states.len(), 4);

    node.set(|relays| relays.more += 1);
    let controller = node.controller(Some(KEY));
    let error = controller.status().await.unwrap_err();
    assert_eq!(code(&error), FailureCode::EsphomeTooMany);
    assert!(error.to_string().contains(&ENTITIES_MAX.to_string()));
}

#[test]
fn a_name_that_fits_two_entities_fits_none() {
    let entity = |key: u32, device: u32, object_id: &str, name: &str| Entity {
        key: Key { key, device },
        domain: Domain::Switch,
        object_id: object_id.into(),
        name: name.into(),
        plain: true,
    };
    // Names in another script end up with the same object id, and a sub-device
    // repeats a name.
    let entities = [
        entity(1, 0, "__", "前院"),
        entity(2, 0, "__", "后院"),
        entity(3, 0, "pump", "Pump"),
        entity(4, 9, "pump", "Pump"),
    ];
    assert!(entity_for("switch.__", &entities).is_none());
    assert!(entity_for("switch.pump", &entities).is_none());
    let stations: Vec<_> = discovered(&entities)
        .into_iter()
        .map(|zone| zone.station_id)
        .collect();
    assert_eq!(
        stations,
        [
            "switch.前院",
            "switch.后院",
            "switch.pump@0",
            "switch.pump@9"
        ]
    );
    for (station, entity) in stations.iter().zip(&entities) {
        assert_eq!(entity_for(station, &entities), Some(entity));
    }
}

#[tokio::test]
async fn a_key_that_is_none_is_refused_before_connecting() {
    let config = EsphomeNativeConfig {
        host: "192.0.2.60".into(),
        port: 6053,
        encryption_key: Some("the old password".into()),
        zone_entity_map: BTreeMap::new(),
    };
    let error = built(config).err().unwrap();
    assert!(matches!(error, ControllerError::Init(_)));
    assert!(!error.to_string().contains("password"));
}
