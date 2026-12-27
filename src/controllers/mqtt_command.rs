// Generic MQTT controller.
//
// Publishes a configured on/off payload to a per-zone topic when LocalSky
// runs/stops a zone. Connects once at construction and maintains a background
// event-loop task that keeps the rumqttc client alive + reconnecting; the
// run_zone / stop_zone calls enqueue a publish and wait for its PUBACK.
//
// Commands go out with QoS 1. QoS 0 has no answer at all, and QoS 2 costs a
// second round trip to keep a command from arriving twice, which does no harm
// here: a valve that is told "off" twice is off. The acknowledgment says that
// the broker has the command, not that the board has it. What the board did is
// known only from its state topic, so a zone that has one counts as stopped
// when that topic reads off. That starts with the first state LocalSky can
// read: a topic nobody publishes to, or that says something else, is no reason
// to doubt a stop.
//
// This is the "anything that listens to MQTT" controller. Targets:
//   - ESPHome with `switch.mqtt:` blocks
//   - Tasmota POWER1/POWER2 (cmnd/<topic>/POWER on/off)
//   - Sonoff / Shelly devices in MQTT mode
//   - Zigbee2MQTT relay devices (zigbee2mqtt/<friendly_name>/set body)
//   - DIY relay boards (ESP32, Raspberry Pi GPIO bridges)
//   - OpenSprinkler's MQTT plug-in
//
// OPTIONAL state readback: when a zone has a `state_topic` (and/or the
// controller has an `availability_topic` / `flow_topic`), the adapter
// subscribes and the board's reported state flows back into status(). This is
// the HA-native MQTT convention (state + availability + LWT) that ESPHome,
// Tasmota and Z2M already speak. Without a state_topic, or with one that never
// says anything readable, the acknowledgment is all there is: LocalSky owns the
// shutoff timer and reports running state from its own run log.
//
// run_zone fires the on-publish, spawns a shutoff timer that publishes the
// matching off payload after duration_s, and returns a RunHandle once the
// broker has the command.
// stop_zone / stop_all publish off right away and cancel that timer, and a new
// run replaces it: a timer left behind would close the zone's next run early.
// A zone's commands go out one at a time, and a timer whose run is over by the
// time its turn comes sends nothing.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::panic::{resume_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::FutureExt;
use rumqttc::{AsyncClient, Event, EventLoop, MqttOptions, Outgoing, Packet, QoS};
use tokio::sync::{oneshot, Mutex, MutexGuard, Notify};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use crate::config::schema::MqttCommandConfig;
use crate::failure::{Failure, FailureCode};
use crate::model::ValveUnread;
use crate::ports::irrigation_controller::{
    ControllerCaps, ControllerError, ControllerResult, ControllerStatus, IrrigationController,
    RunHandle, RunRecord, ZoneRuntimeStatus,
};

use crate::controllers::guard::RUN_SECONDS_MAX;
use crate::tasks::{Heartbeat, Tasks, MQTT_CONTROLLER};

/// How long a command gets, from the moment it is its turn, to be acknowledged
/// by the broker. With `STATE_WAIT` it stays inside the bound that startup
/// gives its stop.
const ACK_WAIT: Duration = Duration::from_secs(5);
/// How long a valve gets after that to read off. A battery valve on a radio
/// network wakes up every few seconds.
const STATE_WAIT: Duration = Duration::from_secs(8);
/// The pause before a full queue is tried again.
const QUEUE_PAUSE: Duration = Duration::from_millis(50);

// ----- pure payload classifiers (unit-tested; no I/O) -----

/// How boards name an open and a closed valve. Many are told "0" and report
/// "OFF", and the config names only the word for "running".
const STATE_WORDS: [(&str, &str); 4] = [
    ("on", "off"),
    ("1", "0"),
    ("true", "false"),
    ("open", "closed"),
];

/// What a word says about a valve everywhere but on an inverted relay.
fn usual_meaning(word: &str) -> Option<bool> {
    STATE_WORDS.iter().find_map(|(on, off)| {
        let is = |name: &str| word.eq_ignore_ascii_case(name);
        is(on).then_some(true).or(is(off).then_some(false))
    })
}

/// Whether a reported state means running, stopped, or unknown. Trimmed,
/// case-insensitive compares.
///
/// The zone's own two words come first, so a relay that opens on "0" reads
/// right. The opposite of the word for running means stopped. Any other word
/// counts for what it usually means, where the zone's own words do too: a board
/// that is told "ON" may report "true". Where neither of them is a usual word,
/// no other one counts.
fn classify_running(payload: &str, on_match: &str, off_match: &str) -> Option<bool> {
    let (payload, on, off) = (payload.trim(), on_match.trim(), off_match.trim());
    if payload.eq_ignore_ascii_case(on) {
        return Some(true);
    }
    let opposite = STATE_WORDS.iter().any(|(a, b)| {
        let pair = |x: &str, y: &str| on.eq_ignore_ascii_case(x) && payload.eq_ignore_ascii_case(y);
        pair(a, b) || pair(b, a)
    });
    if payload.eq_ignore_ascii_case(off) || opposite {
        return Some(false);
    }
    // Whether each of its words is used in the usual sense.
    let usual = [usual_meaning(on), usual_meaning(off).map(|open| !open)];
    if usual.contains(&Some(false)) || !usual.contains(&Some(true)) {
        return None;
    }
    usual_meaning(payload)
}

/// The part of a state message that holds one zone's state: the whole payload,
/// or the named field of a JSON body. `None` when a field is named and the
/// message does not have it: a board may send other things on the topic, and
/// those say nothing about this valve.
fn reported_value<'a>(payload: &'a str, json_path: Option<&str>) -> Option<Cow<'a, str>> {
    use serde_json::Value;
    let Some(path) = json_path else {
        return Some(Cow::Borrowed(payload));
    };
    let body = serde_json::from_str::<Value>(payload).ok()?;
    let value = match crate::sources::mqtt_subscribe::walk_json(&body, path)? {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    Some(Cow::Owned(value))
}

/// The word a command uses for the state it asks for. Zigbee2MQTT is told
/// `{"state":"ON"}` and reports `ON` in the same field.
fn state_word(command: &str, json_path: Option<&str>) -> String {
    let field = json_path.and_then(|path| reported_value(command, Some(path)));
    field.map_or_else(|| command.to_string(), Cow::into_owned)
}

/// Parse a flow-topic payload as gallons/min. Whole-payload, trimmed.
fn parse_flow(payload: &str) -> Option<f64> {
    payload
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

/// Classify an availability-topic payload. `Some(true)` = online, `Some(false)`
/// = offline, `None` = neither (indeterminate; the caller leaves the last known
/// value unchanged rather than guessing).
fn classify_availability(payload: &str, online: &str, offline: &str) -> Option<bool> {
    let p = payload.trim();
    if p.eq_ignore_ascii_case(online) {
        Some(true)
    } else if p.eq_ignore_ascii_case(offline) {
        Some(false)
    } else {
        None
    }
}

/// Topics the adapter subscribes to and how to interpret them. Built once
/// from config and shared (read-only) with the event-loop task.
struct SubMeta {
    /// state_topic -> the zones that read it. A Vec so several zones can
    /// legitimately share one state topic (a multi-relay board that reports
    /// all zones on one topic, or two slugs mapped to the same physical
    /// relay); every mapped zone updates on a message.
    state: HashMap<String, Vec<StateReader>>,
    availability_topic: Option<String>,
    /// payload meaning "online" on availability_topic.
    payload_available: String,
    /// payload meaning "offline" on availability_topic.
    payload_not_available: String,
    flow_topic: Option<String>,
}

/// How one zone reads its state topic.
struct StateReader {
    slug: String,
    /// The value that means running.
    on: String,
    /// The value that means stopped.
    off: String,
    /// The field of a JSON body that holds the value.
    json_path: Option<String>,
}

impl SubMeta {
    fn from_config(config: &MqttCommandConfig) -> Self {
        let mut state: HashMap<String, Vec<StateReader>> = HashMap::new();
        for (slug, cmd) in &config.zone_command_map {
            if let Some(topic) = cmd.reports_on() {
                // Falls back to the command's own payload.
                let on = cmd.state_on_payload.as_ref().unwrap_or(&cmd.on_payload);
                let json_path = cmd.state_json_path.as_deref().map(str::trim);
                let json_path = json_path.filter(|p| !p.is_empty());
                state
                    .entry(topic.to_string())
                    .or_default()
                    .push(StateReader {
                        slug: slug.clone(),
                        on: state_word(on, json_path),
                        off: state_word(&cmd.off_payload, json_path),
                        json_path: json_path.map(String::from),
                    });
            }
        }
        Self {
            state,
            availability_topic: config.availability_topic.clone(),
            payload_available: config.payload_available.clone(),
            payload_not_available: config.payload_not_available.clone(),
            flow_topic: config.flow_topic.clone(),
        }
    }

    /// Every topic to subscribe to on (re)connect.
    fn topics(&self) -> Vec<String> {
        let mut t: Vec<String> = self.state.keys().cloned().collect();
        if let Some(a) = &self.availability_topic {
            t.push(a.clone());
        }
        if let Some(f) = &self.flow_topic {
            t.push(f.clone());
        }
        t
    }
}

/// State learned from subscribed topics. `None`/absent means "not reported".
#[derive(Default)]
struct SharedState {
    /// zone_slug -> running. Only populated for zones with a state_topic.
    running: Mutex<HashMap<String, ReportedRunning>>,
    /// Told of every message on a state topic.
    reported: Notify,
    /// Last availability value; None when no availability_topic is configured.
    available: Mutex<Option<bool>>,
    flow_gpm: Mutex<Option<f64>>,
}

#[derive(Clone, Copy, Default)]
struct ReportedRunning {
    running: bool,
    known: bool,
    /// Nothing was reported since the zone was last told to open, so this is
    /// the state from before that run.
    before_run: bool,
    /// The topic has given a state LocalSky can read, on this connection or an
    /// earlier one. From then on a stop waits for it to read off.
    readable: bool,
    /// The zone has watered and was stopped, and the topic had given none.
    missed: bool,
}

impl ReportedRunning {
    fn observe(&mut self, payload: &str, on: &str, off: &str) {
        let reported = classify_running(payload, on, off);
        if let Some(running) = reported {
            self.running = running;
        }
        // An unrecognized message is evidence that we cannot interpret the
        // board's state. Preserve the last value, but never certify it idle.
        self.known = reported.is_some();
        self.before_run = false;
        self.readable |= self.known;
    }

    /// The board says, after everything it was told, that the valve is closed.
    fn off(&self) -> bool {
        self.known && !self.running && !self.before_run
    }
}

/// Commands the broker has not acknowledged yet. rumqttc hands them over in the
/// order they were queued, and a command has a packet id only from then on.
#[derive(Default)]
struct Unanswered {
    queued: VecDeque<oneshot::Sender<()>>,
    sent: HashMap<u16, oneshot::Sender<()>>,
}

impl Unanswered {
    fn handed_over(&mut self, packet: u16) {
        if let Some(answer) = self.queued.pop_front() {
            self.sent.insert(packet, answer);
        }
    }

    fn acknowledged(&mut self, packet: u16) {
        if let Some(answer) = self.sent.remove(&packet) {
            let _ = answer.send(());
        }
    }
}

/// The way to the broker, for the commands, the shutoff timers and the event
/// loop. Every publish goes through `queue`, or the packet ids would be given
/// to the wrong commands.
#[derive(Clone)]
struct Link {
    client: AsyncClient,
    unanswered: Arc<std::sync::Mutex<Unanswered>>,
}

impl Link {
    fn unanswered(&self) -> std::sync::MutexGuard<'_, Unanswered> {
        // A loop that failed with this in its hands must not end the commands.
        self.unanswered.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queue a command. The receiver hears when the broker has acknowledged it,
    /// and that nobody ever will when the connection is lost.
    fn queue(&self, topic: &str, retain: bool, payload: &str) -> Result<Answer, Box<Failure>> {
        let (done, answer) = oneshot::channel();
        // One lock for both, so they keep the same order.
        let mut unanswered = self.unanswered();
        self.client
            .try_publish(topic, QoS::AtLeastOnce, retain, payload)
            .map_err(|e| {
                Box::new(crate::diagnostics::from_error(
                    &e,
                    "MQTT publish zone command",
                ))
            })?;
        unanswered.queued.push_back(done);
        Ok(answer)
    }

    /// Queue an off, with or without a connection. Without one it goes out on
    /// the next: a valve that may be open has to be told, and one that is closed
    /// loses nothing.
    async fn queue_off(&self, topic: &str, payload: &str) -> Result<Answer, Box<Failure>> {
        let give_up = Instant::now() + ACK_WAIT;
        loop {
            // Retained, like every off: the closing command is the one a
            // reconnecting device should find waiting.
            match self.queue(topic, true, payload) {
                Err(failure) if try_again(&failure, give_up) => {
                    tokio::time::sleep(QUEUE_PAUSE).await;
                }
                queued => return queued,
            }
        }
    }

    /// The connection is gone, and every unanswered command with it. None goes
    /// out on the next one: whoever sent it was told that it failed.
    fn lost(&self, eventloop: &mut EventLoop) {
        let mut unanswered = self.unanswered();
        eventloop.clean();
        eventloop.pending.clear();
        eventloop.state.events.clear();
        eventloop.state.collision = None;
        *unanswered = Unanswered::default();
    }
}

/// Resolves when the broker has acknowledged a command.
type Answer = oneshot::Receiver<()>;

/// Whether a command could not be queued only because there is no room yet.
fn try_again(failure: &Failure, give_up: Instant) -> bool {
    failure.code == FailureCode::MqttQueue && Instant::now() < give_up
}

/// Wait for the broker to acknowledge a command. Without an answer the command
/// may still have arrived.
async fn acknowledged(answer: Answer, give_up: Instant) -> ControllerResult<()> {
    let answered = tokio::time::timeout_at(give_up, answer).await;
    if matches!(answered, Ok(Ok(()))) {
        return Ok(());
    }
    let mut failure = Failure::new(FailureCode::MqttUnacknowledged, "MQTT zone command");
    if answered.is_err() {
        failure.timeout_ms = Some(ACK_WAIT.as_millis() as u64);
    }
    Err(ControllerError::transport(failure))
}

pub struct MqttCommand {
    id: String,
    config: MqttCommandConfig,
    link: Link,
    /// Tracks broker connection state for status().reachable.
    connected: Arc<Mutex<bool>>,
    /// Reported state from subscribed topics (empty when none configured).
    shared: Arc<SharedState>,
    /// One per zone in the config. Held while a command for the zone is sent,
    /// so what is checked under it is still true when the command goes out.
    shutoffs: HashMap<String, Arc<Mutex<Shutoff>>>,
}

/// The shutoff of a zone's latest run.
#[derive(Default)]
struct Shutoff {
    /// Counts the zone's runs and stops. A timer belongs to one of them.
    generation: u64,
    timer: Option<JoinHandle<()>>,
    /// The broker took the on of that run.
    ran: bool,
}

impl Shutoff {
    /// A newer command was sent: the timer of the run before it is void, even
    /// one that has fired and waits for its turn.
    fn supersede(&mut self) {
        self.generation += 1;
        self.ran = false;
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }
}

/// The off at the end of one run.
struct RunEnd {
    link: Link,
    turn: Arc<Mutex<Shutoff>>,
    /// The run it belongs to.
    generation: u64,
    controller_id: String,
    zone: String,
    topic: String,
    payload: String,
}

impl RunEnd {
    /// Nobody waits for the answer: the deadline row of the run is still there,
    /// and its stop does. But a connection that is lost takes the off with it,
    /// so then it goes out again on the next one.
    async fn send(self) {
        loop {
            // Held until the off is queued, so no new run gets between the
            // check and the command.
            let latest = self.turn.lock().await;
            if latest.generation != self.generation {
                return;
            }
            let queued = self.link.queue_off(&self.topic, &self.payload).await;
            drop(latest);
            match queued {
                Ok(answer) => {
                    debug!(
                        controller = %self.controller_id,
                        zone = %self.zone,
                        topic = %self.topic,
                        "mqtt shutoff: off queued"
                    );
                    if answer.await.is_ok() {
                        return;
                    }
                }
                Err(error) => {
                    warn!(
                        controller = %self.controller_id,
                        zone = %self.zone,
                        topic = %self.topic,
                        %error,
                        "mqtt shutoff: off publish failed; zone may still be running"
                    );
                    return;
                }
            }
        }
    }
}

impl Drop for MqttCommand {
    /// The timers end with the controller. The deadline ledger closes what
    /// was still running.
    fn drop(&mut self) {
        for shutoff in self.shutoffs.values() {
            // Taken only by a timer that is sending its off right now.
            if let Ok(mut shutoff) = shutoff.try_lock() {
                shutoff.supersede();
            }
        }
    }
}

impl MqttCommand {
    /// The connection to the broker is a task among `tasks`.
    pub fn new(id: impl Into<String>, config: MqttCommandConfig, tasks: &Tasks) -> Self {
        let id = id.into();
        let client_id = config
            .client_id
            .clone()
            .unwrap_or_else(|| format!("localsky-controller-{}", id));
        let mut opts = MqttOptions::new(&client_id, &config.broker_host, config.broker_port);
        opts.set_keep_alive(Duration::from_secs(30));
        opts.set_transport(crate::net::mqtt_transport(config.tls));
        if let (Some(u), Some(p)) = (&config.username, &config.password) {
            opts.set_credentials(u, p);
        }
        let (client, eventloop) = AsyncClient::new(opts, 32);
        let connected = Arc::new(Mutex::new(false));
        let shared = Arc::new(SharedState::default());

        let sub_meta = Arc::new(SubMeta::from_config(&config));
        let link = Link {
            client,
            unanswered: Arc::default(),
        };

        // A number and not the id: the owner chose the id, and the name of a
        // task is in the settings summary for a public issue.
        // The first free one: a controller can go while others stay.
        let others = tasks.report();
        let mut names = (1..).map(|n| format!("{MQTT_CONTROLLER}:{n}"));
        let name = names
            .find(|name| others.iter().all(|other| other.name != *name))
            .unwrap_or_default();
        let own = (
            id.clone(),
            Arc::new(Mutex::new(eventloop)),
            link.clone(),
            connected.clone(),
            sub_meta,
            shared.clone(),
        );
        tasks.supervise_events(&name, own, |beat, own| async move {
            let (id, eventloop, link, connected, sub_meta, shared) = own;
            let mut eventloop = eventloop.lock().await;
            let run = drive_eventloop(
                &beat,
                &id,
                &mut eventloop,
                &link,
                &connected,
                &sub_meta,
                &shared,
            );
            let ended = AssertUnwindSafe(run).catch_unwind().await;
            // It starts again in a few seconds. Until then nothing can confirm
            // a command: who waits for an answer hears so now, and a new
            // command is refused.
            let mut connected = connected.lock().await;
            *connected = false;
            link.lost(&mut eventloop);
            drop(connected);
            clear_stale_telemetry(&shared).await;
            if let Err(panic) = ended {
                resume_unwind(panic);
            }
        });
        let mut shutoffs = HashMap::new();
        for slug in config.zone_command_map.keys() {
            shutoffs.insert(slug.clone(), Arc::default());
        }
        Self {
            id,
            config,
            link,
            connected,
            shared,
            shutoffs,
        }
    }

    fn zone_command(
        &self,
        slug: &str,
    ) -> Result<&crate::config::schema::MqttZoneCommand, ControllerError> {
        self.config
            .zone_command_map
            .get(slug)
            .ok_or_else(|| ControllerError::ZoneUnknown(slug.to_string()))
    }

    /// Refuse to claim delivery when nothing can deliver.
    ///
    /// Disconnected from the broker, or told by the availability topic that
    /// the device itself is offline, the answer is a transport error at once:
    /// the row stays armed and the reaper retries every tick until the command
    /// can land. The connection counts as up for as long as the answer is kept.
    async fn deliverable(&self) -> ControllerResult<MutexGuard<'_, bool>> {
        let connected = self.connected.lock().await;
        if !*connected {
            return Err(ControllerError::transport(Failure::new(
                FailureCode::MqttDisconnected,
                "MQTT command delivery",
            )));
        }
        if *self.shared.available.lock().await == Some(false) {
            return Err(ControllerError::transport(Failure::new(
                FailureCode::MqttDeviceOffline,
                "MQTT command delivery",
            )));
        }
        Ok(connected)
    }

    /// The zone's turn to be sent a command. A link that is down is refused
    /// before the wait.
    async fn turn(&self, slug: &str) -> ControllerResult<MutexGuard<'_, Shutoff>> {
        let shutoff = self
            .shutoffs
            .get(slug)
            .ok_or_else(|| ControllerError::ZoneUnknown(slug.to_string()))?;
        drop(self.deliverable().await?);
        Ok(shutoff.lock().await)
    }

    /// Close a valve, and return once that is known: the broker has the off
    /// and, where the zone's state can be read, the valve reads off.
    async fn close_zone(&self, slug: &str) -> ControllerResult<()> {
        let mut shutoff = self.turn(slug).await?;
        let give_up = Instant::now() + ACK_WAIT;
        let answer = self.queue_zone(slug, false, give_up).await?;
        acknowledged(answer, give_up).await?;
        let reports = self.zone_command(slug)?.reports_on().is_some();
        // Looked at after the answer: what the topic says at the start of a
        // connection comes in before it.
        if reports && !self.readable(slug, &shutoff).await {
            debug!(controller = %self.id, zone = slug, "the state topic has never given a readable state; the broker's answer settles the stop");
        } else if reports && !self.reads_off(slug).await {
            let mut failure = Failure::new(FailureCode::MqttUnconfirmed, "MQTT zone stop");
            failure.timeout_ms = Some(STATE_WAIT.as_millis() as u64);
            // An answer, not silence: the broker took the command. Silence
            // would keep every other zone from being watered.
            return Err(ControllerError::remote(failure));
        }
        // Until the stop is known to have worked, the timer is needed.
        shutoff.supersede();
        Ok(())
    }

    /// Whether the zone's state topic has ever given a readable state. One that
    /// has not, although the zone watered, is remembered for the person who can
    /// set it right.
    async fn readable(&self, slug: &str, shutoff: &Shutoff) -> bool {
        let mut running = self.shared.running.lock().await;
        let state = running.entry(slug.to_string()).or_default();
        state.missed |= !state.readable && shutoff.ran;
        state.readable
    }

    /// Wait for the board to say that the zone is off.
    async fn reads_off(&self, slug: &str) -> bool {
        let off = async {
            loop {
                // Asked for first, so no message falls between the look and
                // the wait.
                let next = self.shared.reported.notified();
                let running = self.shared.running.lock().await;
                if running.get(slug).is_some_and(ReportedRunning::off) {
                    return;
                }
                drop(running);
                next.await;
            }
        };
        tokio::time::timeout(STATE_WAIT, off).await.is_ok()
    }

    /// The off that ends a zone's run.
    fn run_end(&self, slug: &str, generation: u64) -> ControllerResult<RunEnd> {
        let cmd = self.zone_command(slug)?;
        Ok(RunEnd {
            link: self.link.clone(),
            turn: self.shutoffs.get(slug).cloned().unwrap_or_default(),
            generation,
            controller_id: self.id.clone(),
            zone: slug.to_string(),
            topic: cmd.topic.clone(),
            payload: cmd.off_payload.clone(),
        })
    }

    /// Hand a zone's command to the client. Caller holds the zone's turn.
    async fn queue_zone(&self, slug: &str, on: bool, give_up: Instant) -> ControllerResult<Answer> {
        let cmd = self.zone_command(slug)?;
        let payload = if on {
            &cmd.on_payload
        } else {
            &cmd.off_payload
        };
        // OFF is always retained. A device that drops off the broker and
        // reconnects receives the last retained command, and the safe
        // command to receive is the one that closes the valve; a retained
        // ON would be the opposite. ON follows the operator's setting.
        let retain = if on { cmd.retain } else { true };
        loop {
            // Held until the command is queued: a connection that is lost takes
            // it back only when it was queued before that.
            let connected = self.deliverable().await?;
            let mut running = self.shared.running.lock().await;
            match self.link.queue(&cmd.topic, retain, payload) {
                Ok(answer) => {
                    if let Some(reading) = running.get_mut(slug).filter(|_| on) {
                        reading.before_run = true;
                    }
                    debug!(
                        controller = %self.id,
                        zone = slug,
                        topic = cmd.topic,
                        on = on,
                        "mqtt command queued",
                    );
                    return Ok(answer);
                }
                Err(failure) if try_again(&failure, give_up) => {}
                Err(failure) => return Err(ControllerError::Transport(failure)),
            }
            drop((running, connected));
            tokio::time::sleep(QUEUE_PAUSE).await;
        }
    }
}

async fn drive_eventloop(
    beat: &Heartbeat,
    id: &str,
    eventloop: &mut EventLoop,
    link: &Link,
    connected: &Mutex<bool>,
    sub_meta: &SubMeta,
    shared: &SharedState,
) {
    info!(controller = %id, "mqtt controller event loop started");
    let mut pending = 0usize;
    let mut subscribe_failed = false;
    let mut up = false;
    loop {
        match beat.while_waiting(eventloop.poll()).await {
            Ok(Event::Incoming(Packet::ConnAck(_))) => {
                up = true;
                let topics = sub_meta.topics();
                pending = 0;
                subscribe_failed = false;
                *connected.lock().await = topics.is_empty();
                info!(controller = %id, "mqtt controller connected; awaiting readback subscriptions");
                // (Re)subscribe to every readback topic on each connect so
                // subscriptions survive a reconnect. Retained state topics
                // deliver the current value immediately.
                if !topics.is_empty() {
                    let filters = topics
                        .into_iter()
                        .map(|topic| rumqttc::SubscribeFilter::new(topic, QoS::AtLeastOnce));
                    match link.client.try_subscribe_many(filters) {
                        Ok(()) => pending = 1,
                        Err(error) => {
                            subscribe_failed = true;
                            let failure = crate::diagnostics::from_error(
                                &error,
                                "MQTT controller readback subscription",
                            );
                            warn!(controller = %id, %failure, "mqtt subscribe failed");
                        }
                    }
                }
            }
            Ok(Event::Incoming(Packet::SubAck(ack))) => {
                pending = pending.saturating_sub(1);
                if let Some(failure) = crate::net::stream_failure::mqtt_subscription(&ack) {
                    subscribe_failed = true;
                    clear_stale_telemetry(shared).await;
                    warn!(controller = %id, %failure, "MQTT controller readback subscription denied");
                }
                *connected.lock().await = pending == 0 && !subscribe_failed;
            }
            Ok(Event::Outgoing(Outgoing::Publish(packet))) => {
                link.unanswered().handed_over(packet);
            }
            Ok(Event::Incoming(Packet::PubAck(ack))) => {
                link.unanswered().acknowledged(ack.pkid);
            }
            Ok(Event::Incoming(Packet::Publish(p))) => {
                #[cfg(test)]
                assert_ne!(p.topic, "test/panic", "a test ends the loop");
                let payload = String::from_utf8_lossy(&p.payload);
                if let Some(subs) = sub_meta.state.get(&p.topic) {
                    // Every zone mapped to this state topic updates.
                    let mut running = shared.running.lock().await;
                    for sub in subs {
                        let Some(value) = reported_value(&payload, sub.json_path.as_deref()) else {
                            continue;
                        };
                        let state = running.entry(sub.slug.clone()).or_default();
                        state.observe(&value, &sub.on, &sub.off);
                        debug!(controller = %id, zone = %sub.slug, running = state.running, known = state.known, "mqtt state update");
                    }
                    drop(running);
                    shared.reported.notify_waiters();
                } else if sub_meta.availability_topic.as_deref() == Some(p.topic.as_str()) {
                    // Online/offline only; an unrecognized payload is
                    // indeterminate and leaves the last known value alone.
                    if let Some(online) = classify_availability(
                        &payload,
                        &sub_meta.payload_available,
                        &sub_meta.payload_not_available,
                    ) {
                        *shared.available.lock().await = Some(online);
                    }
                } else if sub_meta.flow_topic.as_deref() == Some(p.topic.as_str()) {
                    *shared.flow_gpm.lock().await = parse_flow(&payload);
                }
            }
            Ok(Event::Incoming(Packet::Disconnect)) => {
                *connected.lock().await = false;
                clear_stale_telemetry(shared).await;
                warn!(controller = %id, "mqtt controller broker-disconnected");
            }
            Ok(_) => {}
            Err(e) => {
                let mut connected = connected.lock().await;
                *connected = false;
                // Once per connection. What a shutoff timer queues while there
                // is none goes out on the next.
                if std::mem::take(&mut up) {
                    link.lost(eventloop);
                }
                drop(connected);
                clear_stale_telemetry(shared).await;
                warn!(controller = %id, error = %crate::net::stream_failure::mqtt(&e, "MQTT controller connection"), "mqtt controller eventloop error; rumqttc will reconnect");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}

/// On a broker disconnect, drop telemetry learned over the (now-dead) link so
/// the dashboard never shows a stale "live" flow or a phantom availability. A
/// reconnect re-reads retained topics and re-populates these.
async fn clear_stale_telemetry(shared: &SharedState) {
    for state in shared.running.lock().await.values_mut() {
        state.known = false;
    }
    *shared.available.lock().await = None;
    *shared.flow_gpm.lock().await = None;
}

#[async_trait]
impl IrrigationController for MqttCommand {
    fn id(&self) -> &str {
        &self.id
    }

    fn supports(&self) -> ControllerCaps {
        ControllerCaps {
            // A flow_topic means the board reports flow; otherwise no meter.
            flow_meter: self.config.flow_topic.is_some(),
            rain_sensor: false,
            master_valve: false,
            // MQTT is per-topic, so concurrent zones run fine; the broker
            // handles each publish independently.
            multi_zone_parallel: true,
            history_query: false,
            remote_program_upload: false,
            water_level: false,
            per_zone_stop: true,
            duration_quantum_s: 1,
        }
    }

    /// Every zone it can command. `status` names only those with a state topic,
    /// and the difference is what nobody can see is closed.
    fn mapped_zone_slugs(&self) -> Vec<String> {
        self.config.zone_command_map.keys().cloned().collect()
    }

    async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
        // Defensive cap (2h) matching the API's RUN_SECONDS_MAX. On the
        // fire-and-forget path the in-process shutoff timer below is the ONLY
        // thing that closes the valve, so an unbounded duration is a
        // stuck-valve risk for exactly this (DIY) audience.
        let capped = duration_s.min(RUN_SECONDS_MAX).max(1);
        if capped != duration_s {
            warn!(
                controller = %self.id,
                zone = %slug,
                requested = duration_s,
                clamped = capped,
                "mqtt clamping run duration to 7200s"
            );
        }
        let duration_s = capped;
        let mut shutoff = self.turn(slug).await?;
        let give_up = Instant::now() + ACK_WAIT;
        let answer = self.queue_zone(slug, true, give_up).await?;
        // The zone's earlier timer belongs to a run this one replaced.
        shutoff.supersede();
        // MQTT targets are dumb command sinks with no native run timer:
        // without a scheduled off-publish the valve stays open until
        // something else closes it. Spawn the shutoff timer here, before the
        // broker has answered, so the promise in the RunHandle
        // (planned_duration_s) is kept whatever becomes of this call.
        // An earlier stop_zone/stop_all publishes off and cancels it.
        let end = self.run_end(slug, shutoff.generation)?;
        shutoff.timer = Some(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(duration_s as u64)).await;
            end.send().await;
        }));
        if let Err(error) = acknowledged(answer, give_up).await {
            // The caller hears that nothing runs. Should the command still get
            // to the board, the off is right behind it instead of at the end of
            // the run, on the next connection when this one is gone.
            let end = self.run_end(slug, shutoff.generation)?;
            if let Some(timer) = shutoff.timer.replace(tokio::spawn(end.send())) {
                timer.abort();
            }
            return Err(error);
        }
        shutoff.ran = true;
        Ok(RunHandle {
            controller_id: self.id.clone(),
            zone_slug: slug.to_string(),
            started_epoch: chrono::Utc::now().timestamp(),
            planned_duration_s: duration_s,
            provider_ref: self
                .config
                .zone_command_map
                .get(slug)
                .map(|c| c.topic.clone()),
        })
    }

    async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
        self.close_zone(slug).await
    }

    async fn stop_all(&self) -> ControllerResult<()> {
        // One answer for a link that is down, not one per zone: startup asks
        // again until the client has connected.
        if !self.config.zone_command_map.is_empty() {
            drop(self.deliverable().await?);
        }
        // Close every configured zone, all at once: each may have to wait for
        // its answer, and the last valve must not wait for all the others.
        let zones = self.config.zone_command_map.keys();
        let stops = zones.map(|slug| async move { (slug, self.close_zone(slug).await) });
        let mut error: Option<ControllerError> = None;
        for (slug, stopped) in futures::future::join_all(stops).await {
            let Err(e) = stopped else { continue };
            warn!(
                controller = %self.id,
                zone = slug,
                error = %e,
                "mqtt stop_all: zone is not confirmed closed",
            );
            // A silent broker is the answer that counts, whichever zone met it.
            if !matches!(error, Some(ControllerError::Transport(_))) {
                error = Some(e);
            }
        }
        error.map_or(Ok(()), Err)
    }

    async fn status(&self) -> ControllerResult<ControllerStatus> {
        let connected = *self.connected.lock().await;
        // If an availability topic is configured, an explicit "offline" makes
        // the controller unreachable even while the broker link is up. With no
        // availability topic, reachability == broker connection.
        let available = *self.shared.available.lock().await;
        let reachable = connected && available.unwrap_or(true);

        // Only report runtime state for zones that have a `state_topic`, those
        // are the ones the board actually reports back. Command-only
        // (fire-and-forget) zones are OMITTED here on purpose: emitting them
        // with running=false would authoritatively contradict the engine's own
        // view (the refresher would mark running_known=true,false), so a zone
        // LocalSky just started would show idle and the optimistic UI would
        // fire a false "controller didn't confirm" toast. Omitting them lets
        // the refresher fall through to running_known=false and use the run log.
        let running = self.shared.running.lock().await;
        let zone_states = self
            .config
            .zone_command_map
            .iter()
            .filter(|(_, cmd)| cmd.reports_on().is_some())
            .map(|(slug, _)| ZoneRuntimeStatus {
                slug: slug.clone(),
                running: running
                    .get(slug)
                    .map(|state| state.running)
                    .unwrap_or(false),
                remaining_s: None,
                last_run_epoch: None,
                running_known: reachable && running.get(slug).is_some_and(|state| state.known),
            })
            .collect();

        let flow_gpm = if reachable {
            *self.shared.flow_gpm.lock().await
        } else {
            None
        };
        Ok(ControllerStatus {
            observed_epoch: None,
            reachable,
            master_enabled: None,
            water_level_pct: None,
            rain_sensor_tripped: None,
            current_program: None,
            zone_states,
            // Only surface flow while the broker link is up; a disconnect
            // clears it, but gate here too so a value can never read as "live"
            // when we can't be receiving updates.
            flow_gpm,
            flow_connected: flow_gpm.is_some(),
            firmware: None,
        })
    }

    /// The zones without a state topic, and those whose topic has not given a
    /// readable state yet.
    async fn unread_valves(&self, _answer: &ControllerStatus) -> Vec<(String, ValveUnread)> {
        let running = self.shared.running.lock().await;
        let zones = self.config.zone_command_map.iter();
        zones
            .filter_map(|(slug, cmd)| {
                let state = running.get(slug).copied().unwrap_or_default();
                let why = match cmd.reports_on() {
                    Some(_) if state.readable => return None,
                    Some(_) if state.missed => ValveUnread::UnreadableTopic,
                    _ => ValveUnread::NotReported,
                };
                Some((slug.clone(), why))
            })
            .collect()
    }

    async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
        // No remote history; the runs store layer holds the local log.
        Ok(Vec::new())
    }
}

/// A broker on loopback, for the tests that need its answers.
#[cfg(test)]
pub(crate) mod fake_broker {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{tcp::OwnedReadHalf, TcpListener};
    use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

    #[derive(Default)]
    struct Seen {
        /// Every command, as `topic payload`.
        commands: Mutex<Vec<String>>,
        silent: AtomicBool,
        /// The way to the client that is connected now.
        client: Mutex<Option<UnboundedSender<Vec<u8>>>>,
    }

    pub(crate) struct FakeBroker {
        pub port: u16,
        seen: Arc<Seen>,
    }

    impl FakeBroker {
        /// Takes a client, one at a time, from `delay` on.
        pub async fn start(delay: Duration) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen = Arc::new(Seen::default());
            let broker = seen.clone();
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                while let Ok((socket, _)) = listener.accept().await {
                    let (read, mut write) = socket.into_split();
                    let (out, mut packets) = unbounded_channel::<Vec<u8>>();
                    *broker.client.lock().unwrap() = Some(out.clone());
                    let send = async {
                        // An empty packet hangs up.
                        while let Some(packet) = packets.recv().await.filter(|p| !p.is_empty()) {
                            write.write_all(&packet).await.unwrap();
                        }
                    };
                    tokio::select! {
                        _ = serve(read, out, &broker) => {}
                        _ = send => {}
                    }
                }
            });
            Self { port, seen }
        }

        /// Take commands and acknowledge none of them.
        pub fn silent(&self, silent: bool) {
            self.seen.silent.store(silent, Ordering::SeqCst);
        }

        pub fn commands(&self) -> Vec<String> {
            self.seen.commands.lock().unwrap().clone()
        }

        /// Wait for a command to arrive.
        pub async fn hears(&self, command: &str) {
            tokio::time::timeout(Duration::from_secs(5), async {
                while !self.commands().iter().any(|c| c == command) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("no {command:?} in {:?}", self.commands()));
        }

        /// What a board publishes.
        pub fn report(&self, topic: &str, payload: &str) {
            let mut packet = vec![0x30, (2 + topic.len() + payload.len()) as u8];
            assert!(packet[1] < 0x80, "one length byte is enough here");
            packet.extend([0, topic.len() as u8]);
            packet.extend(topic.bytes().chain(payload.bytes()));
            self.send(packet);
        }

        pub fn hang_up(&self) {
            self.send(Vec::new());
        }

        fn send(&self, packet: Vec<u8>) {
            let client = self.seen.client.lock().unwrap();
            client.as_ref().unwrap().send(packet).unwrap();
        }
    }

    /// Read one client's packets, and answer them, until it is gone.
    async fn serve(
        mut read: OwnedReadHalf,
        out: UnboundedSender<Vec<u8>>,
        broker: &Seen,
    ) -> std::io::Result<()> {
        loop {
            let head = read.read_u8().await?;
            let mut length = 0;
            for shift in [0, 7, 14, 21] {
                let byte = read.read_u8().await?;
                length |= usize::from(byte & 0x7f) << shift;
                if byte & 0x80 == 0 {
                    break;
                }
            }
            let mut body = vec![0; length];
            read.read_exact(&mut body).await?;
            // The end of the string that starts here.
            let string =
                |at: usize| at + 2 + usize::from(u16::from_be_bytes([body[at], body[at + 1]]));
            let answer = match head >> 4 {
                // CONNECT
                1 => vec![0x20, 2, 0, 0],
                // PUBLISH
                3 => {
                    assert_eq!(head & 0b110, 0b010, "commands go out with QoS 1");
                    let topic = string(0);
                    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
                    let command = format!("{} {}", text(&body[2..topic]), text(&body[topic + 2..]));
                    broker.commands.lock().unwrap().push(command);
                    if broker.silent.load(Ordering::SeqCst) {
                        continue;
                    }
                    vec![0x40, 2, body[topic], body[topic + 1]]
                }
                // SUBSCRIBE: every filter is granted.
                8 => {
                    let mut granted = Vec::new();
                    let mut at = 2;
                    while at < body.len() {
                        at = string(at) + 1;
                        granted.push(1);
                    }
                    let mut answer = vec![0x90, 2 + granted.len() as u8, body[0], body[1]];
                    answer.append(&mut granted);
                    answer
                }
                // PINGREQ
                12 => vec![0xd0, 0],
                _ => continue,
            };
            let _ = out.send(answer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake_broker::FakeBroker;
    use super::*;
    use crate::config::schema::MqttZoneCommand;
    use crate::controllers::dispatch::{
        Arm, Dispatcher, RunOutcome, RunRequest, Source, StopScope, SLOW_VALVE_S,
    };
    use crate::controllers::{reaper, ControllerRegistry};
    use crate::persistence::{ActiveRun, ActiveRunsStore, RunsStore};
    use std::collections::BTreeMap;

    fn zone(topic: &str, on: &str, off: &str) -> MqttZoneCommand {
        MqttZoneCommand {
            topic: topic.into(),
            on_payload: on.into(),
            off_payload: off.into(),
            retain: false,
            state_topic: None,
            state_on_payload: None,
            state_json_path: None,
        }
    }

    fn cfg() -> MqttCommandConfig {
        let mut map = BTreeMap::new();
        map.insert(
            "back_yard".to_string(),
            zone("homeassistant/switch/back_yard/set", "ON", "OFF"),
        );
        map.insert(
            "front_lawn".to_string(),
            zone("tasmota/cmnd/front_lawn/POWER", "1", "0"),
        );
        MqttCommandConfig {
            broker_host: "127.0.0.1".into(),
            broker_port: 1883,
            tls: false,
            username: None,
            password: None,
            client_id: Some("test-controller".into()),
            availability_topic: None,
            payload_available: "online".into(),
            payload_not_available: "offline".into(),
            flow_topic: None,
            zone_command_map: map,
        }
    }

    fn cfg_stateful() -> MqttCommandConfig {
        let mut c = cfg();
        let by = c.zone_command_map.get_mut("back_yard").unwrap();
        by.state_topic = Some("homeassistant/switch/back_yard/state".into());
        c.availability_topic = Some("diy-irrig/status".into());
        c.flow_topic = Some("diy-irrig/flow".into());
        c
    }

    #[tokio::test]
    async fn id_and_caps() {
        let c = MqttCommand::new("mq", cfg(), &Tasks::new());
        assert_eq!(c.id(), "mq");
        let caps = c.supports();
        assert!(caps.multi_zone_parallel);
        assert!(!caps.flow_meter);
    }

    #[tokio::test]
    async fn flow_topic_enables_flow_meter_cap() {
        let c = MqttCommand::new("mq", cfg_stateful(), &Tasks::new());
        assert!(c.supports().flow_meter);
        assert!(c
            .config
            .zone_command_map
            .values()
            .any(|z| z.state_topic.is_some()));
    }

    /// With no broker on the other end, a stop is not a success: the
    /// reaper keeps the deadline row and retries. A run is refused for
    /// the same reason; a valve nobody can reach must not be "started".
    #[tokio::test]
    async fn a_stop_into_a_disconnected_broker_is_a_transport_error() {
        let c = MqttCommand::new("mq", cfg(), &Tasks::new());
        let zone = c.config.zone_command_map.keys().next().unwrap().clone();
        let err = c.stop_zone(&zone).await.unwrap_err();
        assert!(
            matches!(err, ControllerError::Transport(ref m) if m.code == crate::failure::FailureCode::MqttDisconnected),
            "{err:?}"
        );
        let err = c.stop_all().await.unwrap_err();
        assert!(matches!(err, ControllerError::Transport(_)), "{err:?}");
        let err = c.run_zone(&zone, 60).await.unwrap_err();
        assert!(matches!(err, ControllerError::Transport(_)), "{err:?}");
    }

    /// The device saying "offline" on its availability topic is the same
    /// answer, even with the broker connected.
    #[tokio::test]
    async fn a_device_reporting_offline_refuses_the_command() {
        let (c, mut captured) = with_captured_publishes().await;
        *c.shared.available.lock().await = Some(false);
        let err = c.stop_zone("back_yard").await.unwrap_err();
        assert!(
            matches!(err, ControllerError::Transport(ref m) if m.code == crate::failure::FailureCode::MqttDeviceOffline),
            "{err:?}"
        );
        assert!(published(&mut captured).is_empty());
        // Connected and available: the command goes out.
        *c.shared.available.lock().await = Some(true);
        c.stop_zone("back_yard").await.unwrap();
        assert_eq!(published(&mut captured), [BACK_OFF]);
    }

    #[tokio::test]
    async fn unknown_zone_errors() {
        let c = MqttCommand::new("mq", cfg(), &Tasks::new());
        let err = c.run_zone("not_a_zone", 60).await.unwrap_err();
        assert!(matches!(err, ControllerError::ZoneUnknown(_)));
    }

    #[tokio::test(start_paused = true)]
    async fn run_zone_enqueues_on_and_schedules_off() {
        let (c, mut captured) = with_captured_publishes().await;
        let handle = c.run_zone("back_yard", 1).await.unwrap();
        assert_eq!(handle.planned_duration_s, 1);
        assert_eq!(
            handle.provider_ref.as_deref(),
            Some("homeassistant/switch/back_yard/set")
        );
        assert_eq!(published(&mut captured), [BACK_ON]);
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(published(&mut captured), [BACK_OFF]);
    }

    /// A connected controller whose publishes stay in the returned event
    /// loop, which nobody polls. Nobody acknowledges them either.
    async fn unanswered_publishes() -> (MqttCommand, EventLoop) {
        let tasks = Tasks::new();
        let mut c = MqttCommand::new("mq", cfg(), &tasks);
        tasks.shut_down();
        *c.connected.lock().await = true;
        let (client, captured) =
            AsyncClient::new(MqttOptions::new("captured", "127.0.0.1", 1883), 32);
        c.link.client = client;
        (c, captured)
    }

    /// The same, and every command is acknowledged a moment later.
    async fn with_captured_publishes() -> (MqttCommand, EventLoop) {
        let (c, captured) = unanswered_publishes().await;
        let unanswered = c.link.unanswered.clone();
        tokio::spawn(async move {
            loop {
                let queued = std::mem::take(&mut unanswered.lock().unwrap().queued);
                for answer in queued {
                    let _ = answer.send(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        (c, captured)
    }

    /// What was published since the last look, as `topic payload`.
    fn published(captured: &mut EventLoop) -> Vec<String> {
        captured.clean();
        captured
            .pending
            .drain(..)
            .filter_map(|request| match request {
                rumqttc::Request::Publish(p) => Some(format!(
                    "{} {}",
                    p.topic,
                    String::from_utf8_lossy(&p.payload)
                )),
                _ => None,
            })
            .collect()
    }

    const BACK_ON: &str = "homeassistant/switch/back_yard/set ON";
    const BACK_OFF: &str = "homeassistant/switch/back_yard/set OFF";

    /// The timer of a run that was stopped must not close the zone's next
    /// run, and the next run still gets its own shutoff.
    #[tokio::test(start_paused = true)]
    async fn a_stopped_runs_timer_does_not_close_the_next_run() {
        let (c, mut captured) = with_captured_publishes().await;
        c.run_zone("back_yard", 60).await.unwrap();
        c.stop_zone("back_yard").await.unwrap();
        c.run_zone("back_yard", 600).await.unwrap();
        assert_eq!(published(&mut captured), [BACK_ON, BACK_OFF, BACK_ON]);
        tokio::time::sleep(Duration::from_secs(61)).await;
        assert!(published(&mut captured).is_empty(), "the zone is still on");
        tokio::time::sleep(Duration::from_secs(540)).await;
        assert_eq!(published(&mut captured), [BACK_OFF]);
    }

    /// The same without a stop in between, after Stop all, and for a
    /// sibling, whose timer nothing here may touch.
    #[tokio::test(start_paused = true)]
    async fn a_new_run_replaces_only_its_own_zones_timer() {
        let (c, mut captured) = with_captured_publishes().await;
        c.run_zone("back_yard", 60).await.unwrap();
        c.run_zone("front_lawn", 60).await.unwrap();
        c.run_zone("back_yard", 600).await.unwrap();
        published(&mut captured);
        tokio::time::sleep(Duration::from_secs(61)).await;
        assert_eq!(
            published(&mut captured),
            ["tasmota/cmnd/front_lawn/POWER 0"]
        );
        c.stop_all().await.unwrap();
        published(&mut captured);
        tokio::time::sleep(Duration::from_secs(700)).await;
        assert!(published(&mut captured).is_empty(), "no timer is left");
    }

    /// The first run's timer fires while the next run's ON is on its way out,
    /// before anything could cancel that timer.
    #[tokio::test(start_paused = true)]
    async fn a_timer_that_fires_behind_a_new_on_does_not_close_the_new_run() {
        let (c, mut captured) = with_captured_publishes().await;
        let c = Arc::new(c);
        c.run_zone("back_yard", 60).await.unwrap();
        // A full queue holds the next ON back until somebody reads.
        while c
            .link
            .client
            .try_publish("filler", QoS::AtLeastOnce, false, "x")
            .is_ok()
        {}
        tokio::time::sleep(Duration::from_secs(57)).await;
        let next = c.clone();
        let next = tokio::spawn(async move { next.run_zone("back_yard", 600).await });
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!next.is_finished(), "the ON is still waiting");

        let mut sent = published(&mut captured);
        sent.extend(published(&mut captured));
        next.await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        sent.extend(published(&mut captured));
        sent.retain(|command| !command.starts_with("filler"));
        assert_eq!(sent, [BACK_ON, BACK_ON], "the new run stays on");

        tokio::time::sleep(Duration::from_secs(600)).await;
        assert_eq!(published(&mut captured), [BACK_OFF], "and ends on time");
    }

    #[tokio::test(start_paused = true)]
    async fn timers_end_with_the_controller() {
        let (c, mut captured) = with_captured_publishes().await;
        c.run_zone("back_yard", 60).await.unwrap();
        published(&mut captured);
        drop(c);
        tokio::time::sleep(Duration::from_secs(61)).await;
        assert!(published(&mut captured).is_empty());
    }

    #[tokio::test]
    async fn status_omits_command_only_zones() {
        // cfg() has NO state_topics, so status() must not assert running state
        // for any zone (it would contradict the engine's own view). Zones are
        // omitted, letting the refresher fall through to running_known=false.
        let c = MqttCommand::new("mq", cfg(), &Tasks::new());
        let s = c.status().await.unwrap();
        assert!(
            s.zone_states.is_empty(),
            "command-only zones must be omitted from status"
        );
        // The list says so, or a status without them would read as all idle.
        assert_eq!(c.mapped_zone_slugs(), ["back_yard", "front_lawn"]);
        assert!(!s.flow_connected);
    }

    #[tokio::test]
    async fn status_reports_state_topic_zones() {
        // cfg_stateful() gives back_yard a state_topic, so it (and only it) is
        // reported; front_lawn (command-only) is omitted.
        let c = MqttCommand::new("mq", cfg_stateful(), &Tasks::new());
        let s = c.status().await.unwrap();
        let slugs: Vec<_> = s.zone_states.iter().map(|z| z.slug.clone()).collect();
        assert_eq!(slugs, vec!["back_yard".to_string()]);
        assert!(!s.zone_states[0].running_known, "a topic is not a reading");
        assert!(
            !s.flow_connected,
            "a configured topic is not meter evidence"
        );
    }

    #[test]
    fn submeta_collects_state_topics_and_on_match() {
        let meta = SubMeta::from_config(&cfg_stateful());
        // back_yard has a state topic; front_lawn does not.
        let subs = meta
            .state
            .get("homeassistant/switch/back_yard/state")
            .unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].slug, "back_yard");
        assert_eq!(subs[0].on, "ON"); // stored verbatim; match is case-insensitive

        // topics() includes state + availability + flow.
        let topics = meta.topics();
        assert!(topics.contains(&"homeassistant/switch/back_yard/state".to_string()));
        assert!(topics.contains(&"diy-irrig/status".to_string()));
        assert!(topics.contains(&"diy-irrig/flow".to_string()));
        assert_eq!(topics.len(), 3);
    }

    #[test]
    fn submeta_shares_one_state_topic_across_zones() {
        // Two zones reporting on the same state topic both register (C3).
        let mut cfg = cfg();
        let shared_topic = "diy/relays/state";
        for slug in ["back_yard", "front_lawn"] {
            let z = cfg.zone_command_map.get_mut(slug).unwrap();
            z.state_topic = Some(shared_topic.into());
        }
        let meta = SubMeta::from_config(&cfg);
        let subs = meta.state.get(shared_topic).unwrap();
        assert_eq!(subs.len(), 2, "both zones map to the shared state topic");
        let slugs: std::collections::BTreeSet<_> = subs.iter().map(|s| s.slug.as_str()).collect();
        assert!(slugs.contains("back_yard") && slugs.contains("front_lawn"));
    }

    #[test]
    fn state_payloads_distinguish_idle_from_uninterpretable() {
        for payload in ["ON", " on ", "on"] {
            assert_eq!(classify_running(payload, "ON", "OFF"), Some(true));
        }
        assert_eq!(classify_running(" off ", "ON", "OFF"), Some(false));
        for payload in ["", "unknown", "{\"POWER\":\"ON\"}"] {
            assert_eq!(classify_running(payload, "ON", "OFF"), None);
        }
    }

    /// A board that is told "0" and reports "OFF" is stopped.
    #[test]
    fn stopped_is_the_off_payload_or_the_opposite_of_the_running_word() {
        for (payload, on, off, running) in [
            ("OFF", "ON", "0", Some(false)),
            ("off", "ON", r#"{"state":"OFF"}"#, Some(false)),
            ("closed", "OPEN", "SHUT", Some(false)),
            ("false", "true", "OFF", Some(false)),
            ("0", "1", "off", Some(false)),
            // Neither word of the zone is a usual one, and no word at all.
            ("0", "GO", "SHUT", None),
            ("unavailable", "ON", "OFF", None),
        ] {
            assert_eq!(classify_running(payload, on, off), running, "{payload}");
        }
    }

    /// A board may be told "ON" and report `true`. A relay that opens on "0"
    /// means the opposite of everybody else, so only its own words count there.
    #[test]
    fn a_board_may_report_with_another_word_than_it_is_told() {
        for (payload, on, off, running) in [
            ("true", "ON", "OFF", Some(true)),
            ("False", "ON", "OFF", Some(false)),
            ("1", "ON", "OFF", Some(true)),
            ("open", "1", "0", Some(true)),
            ("closed", "true", "false", Some(false)),
            ("0", "0", "1", Some(true)),
            ("1", "0", "1", Some(false)),
            ("on", "0", "1", None),
            ("off", "0", "1", None),
            ("0", "ON", "stop", Some(false)),
            ("true", "go", "OFF", Some(true)),
            ("ON", "go", "stop", None),
            // Told "ON", and reports "OFF" while it runs.
            ("OFF", "OFF", "OFF", Some(true)),
            ("ON", "OFF", "OFF", Some(false)),
        ] {
            let read = classify_running(payload, on, off);
            assert_eq!(read, running, "{payload} for {on} and {off}");
        }
    }

    #[test]
    fn a_named_field_is_read_from_a_json_state() {
        let read = |payload, path| reported_value(payload, path).map(Cow::into_owned);
        let some = |value: &str| Some(value.to_string());
        let body = r#"{"state":"ON","outputs":[{"on":false}],"power":1,"link":null}"#;
        assert_eq!(read(body, Some("state")), some("ON"));
        assert_eq!(read(body, Some("outputs.0.on")), some("false"));
        assert_eq!(read(body, Some("power")), some("1"));
        // Present but no state: that is a reading nobody can interpret.
        assert_eq!(read(body, Some("link")), some("null"));
        // Not there: the message is about something else.
        assert_eq!(read(body, Some("relay")), None);
        // Without a field the whole payload counts. With one, a payload that
        // does not have it says nothing.
        assert_eq!(read(body, None), some(body));
        assert_eq!(read("OFF", Some("state")), None);
        assert_eq!(read("1", Some("state")), None);
    }

    /// Zigbee2MQTT is told `{"state":"ON"}`. The word to look for is the one in
    /// that field, unless the zone names another.
    #[test]
    fn the_state_field_of_a_json_command_is_the_word_to_look_for() {
        let words = |state_on: Option<&str>, path: &str| {
            let mut cfg = cfg_stateful();
            let zone = cfg.zone_command_map.get_mut("back_yard").unwrap();
            zone.on_payload = r#"{"state":"ON","brightness":1}"#.into();
            zone.off_payload = r#"{"state":"OFF"}"#.into();
            zone.state_on_payload = state_on.map(String::from);
            zone.state_json_path = Some(path.into());
            let mut meta = SubMeta::from_config(&cfg);
            let mut readers = meta.state.drain().next().unwrap().1;
            let reader = readers.remove(0);
            (reader.on, reader.off)
        };
        let pair = |on: &str, off: &str| (on.to_string(), off.to_string());
        assert_eq!(words(None, "state"), pair("ON", "OFF"));
        assert_eq!(words(Some("open"), "state"), pair("open", "OFF"));
        // The command does not have the field that the board reports in.
        let (_, off) = words(None, "state_l1");
        assert_eq!(off, r#"{"state":"OFF"}"#);
    }

    /// Every valve is told at once, so a broker that does not answer costs one
    /// wait, not one per zone.
    #[tokio::test(start_paused = true)]
    async fn stop_all_waits_once_for_a_silent_broker() {
        let (c, mut captured) = unanswered_publishes().await;
        let began = Instant::now();
        let error = c.stop_all().await.unwrap_err();
        assert_eq!(code(&error), FailureCode::MqttUnacknowledged);
        assert!(began.elapsed() < ACK_WAIT + Duration::from_secs(1));
        assert_eq!(published(&mut captured).len(), 2);
    }

    // ---- a stop counts once it is confirmed (a real client, a fake broker) ----

    const STATE: &str = "homeassistant/switch/back_yard/state";

    fn code(error: &ControllerError) -> FailureCode {
        error.diagnostic().code
    }

    /// Poll until it holds.
    async fn until<F: std::future::Future<Output = bool>>(what: &str, holds: impl Fn() -> F) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !holds().await {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("never happened: {what}"));
    }

    /// One zone behind a fake broker, with its ledger and its history.
    struct Yard {
        broker: FakeBroker,
        tasks: Tasks,
        c: Arc<MqttCommand>,
        ledger: ActiveRunsStore,
        runs: RunsStore,
    }

    impl Yard {
        async fn new(edit: impl FnOnce(&mut MqttZoneCommand)) -> Self {
            let broker = FakeBroker::start(Duration::ZERO).await;
            let mut config = cfg();
            config.broker_port = broker.port;
            edit(config.zone_command_map.get_mut("back_yard").unwrap());
            let mut db = rusqlite::Connection::open_in_memory().unwrap();
            crate::persistence::run_migrations(&mut db).unwrap();
            let db = Arc::new(Mutex::new(db));
            let tasks = Tasks::new();
            let yard = Self {
                broker,
                c: Arc::new(MqttCommand::new("mq", config, &tasks)),
                tasks,
                ledger: ActiveRunsStore::new(db.clone()),
                runs: RunsStore::new(db),
            };
            yard.connected().await;
            yard
        }

        async fn connected(&self) {
            until("connected", || async { *self.c.connected.lock().await }).await;
        }

        /// The zone's reported state.
        async fn reads(&self, running: bool) {
            until("reported state", || async {
                let status = self.c.status().await.unwrap();
                let zone = &status.zone_states[0];
                zone.running_known && zone.running == running
            })
            .await;
        }

        /// Ten minutes, the way every run is dispatched.
        fn run(&self) -> JoinHandle<RunOutcome> {
            let controller: Arc<dyn IrrigationController> = self.c.clone();
            let (runs, ledger) = (self.runs.clone(), self.ledger.clone());
            tokio::spawn(async move {
                Dispatcher::new(Default::default(), Some(&runs), Some(&ledger))
                    .run(RunRequest {
                        session_id: "one".into(),
                        zone: "back_yard",
                        zone_name: "Back Yard",
                        controller: &controller,
                        seconds: 600,
                        source: Source::Manual,
                        ceiling_s: None,
                        arm: Arm::ThisRun,
                        record_row: true,
                        cycle: None,
                        push: None,
                        now_epoch: now(),
                    })
                    .await
            })
        }

        fn stop(&self) -> JoinHandle<Result<StopScope, ControllerError>> {
            let controller: Arc<dyn IrrigationController> = self.c.clone();
            let (runs, ledger) = (self.runs.clone(), self.ledger.clone());
            tokio::spawn(async move {
                Dispatcher::new(Default::default(), Some(&runs), Some(&ledger))
                    .stop(&controller, "back_yard", now())
                    .await
            })
        }

        /// The zone's deadline row.
        async fn row(&self) -> Option<ActiveRun> {
            self.ledger.armed_for("back_yard").await.unwrap()
        }
    }

    fn now() -> i64 {
        chrono::Utc::now().timestamp()
    }

    /// Queued for the broker is not delivered.
    #[tokio::test]
    async fn a_stop_the_broker_never_acknowledges_fails_and_keeps_its_row() {
        let yard = Yard::new(|_| {}).await;
        let ran = yard.run().await.unwrap();
        assert!(matches!(ran, RunOutcome::Dispatched { .. }), "{ran:?}");
        yard.broker.silent(true);
        let began = Instant::now();
        let stop = yard.stop();
        yard.broker.hears(BACK_OFF).await;
        // Nothing more will come: skip to the end of the wait.
        tokio::time::pause();
        let error = stop.await.unwrap().unwrap_err();
        assert!(began.elapsed() < ACK_WAIT + Duration::from_secs(1));
        assert_eq!(code(&error), FailureCode::MqttUnacknowledged);
        assert!(error.to_string().contains("did not acknowledge"), "{error}");
        let row = yard.row().await.expect("the valve may be open");
        assert!(row.off_deadline_epoch <= now(), "the reaper asks again now");
    }

    #[tokio::test]
    async fn an_acknowledged_stop_without_a_state_topic_clears_the_row() {
        let yard = Yard::new(|_| {}).await;
        yard.run().await.unwrap();
        assert!(yard.row().await.is_some());
        yard.stop().await.unwrap().unwrap();
        assert_eq!(yard.broker.commands(), [BACK_ON, BACK_OFF]);
        assert!(yard.row().await.is_none());
    }

    /// With a plain state and with a field of a JSON state.
    #[tokio::test]
    async fn a_stopped_valve_keeps_its_row_until_it_reads_off() {
        for (path, on, off) in [
            (None, "ON", "OFF"),
            (
                Some("state"),
                r#"{"battery":80,"state":"ON"}"#,
                r#"{"battery":80,"state":"OFF"}"#,
            ),
        ] {
            let yard = Yard::new(|zone| {
                zone.state_topic = Some(STATE.into());
                zone.state_json_path = path.map(String::from);
            })
            .await;
            yard.run().await.unwrap();
            yard.broker.report(STATE, on);
            yard.reads(true).await;

            let stop = yard.stop();
            yard.broker.hears(BACK_OFF).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!stop.is_finished(), "{path:?}: the valve still reads on");
            assert!(yard.row().await.is_some(), "{path:?}");

            yard.broker.report(STATE, off);
            stop.await.unwrap().unwrap();
            assert!(yard.row().await.is_none(), "{path:?}");
        }
    }

    /// A valve behind Zigbee2MQTT, told and read in JSON.
    #[tokio::test]
    async fn a_valve_that_is_told_in_json_confirms_its_stop() {
        let yard = Yard::new(|zone| {
            zone.on_payload = r#"{"state":"ON"}"#.into();
            zone.off_payload = r#"{"state":"OFF"}"#.into();
            zone.state_topic = Some(STATE.into());
            zone.state_json_path = Some("state".into());
        })
        .await;
        yard.run().await.unwrap();
        yard.broker
            .report(STATE, r#"{"linkquality":80,"state":"ON"}"#);
        yard.reads(true).await;
        let stop = yard.stop();
        yard.broker
            .hears(r#"homeassistant/switch/back_yard/set {"state":"OFF"}"#)
            .await;
        // Not JSON, so it says nothing about the valve.
        yard.broker.report(STATE, "OFF");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!stop.is_finished());
        yard.broker
            .report(STATE, r#"{"linkquality":80,"state":"OFF"}"#);
        stop.await.unwrap().unwrap();
        assert!(yard.row().await.is_none());
    }

    /// Nothing readable has ever come in on the topic: the broker's answer
    /// settles the stop, at once. The person hears of it only when the zone has
    /// watered, and not anymore once a state can be read.
    #[tokio::test]
    async fn a_topic_without_a_readable_state_holds_up_no_stop() {
        let unread = |yard: &Yard| {
            let c = yard.c.clone();
            async move {
                let answer = c.status().await.unwrap();
                let mut zones = c.unread_valves(&answer).await;
                zones.retain(|(zone, _)| zone == "back_yard");
                zones.pop().map(|(_, why)| why)
            }
        };
        for payload in [None, Some(r#"{"battery":80}"#), Some("idle")] {
            let yard = Yard::new(|zone| zone.state_topic = Some(STATE.into())).await;
            assert_eq!(unread(&yard).await, Some(ValveUnread::NotReported));
            let began = Instant::now();
            yard.stop().await.unwrap().unwrap();
            assert_eq!(
                unread(&yard).await,
                Some(ValveUnread::NotReported),
                "nothing ran, so nothing was missed"
            );
            yard.run().await.unwrap();
            if let Some(payload) = payload {
                yard.broker.report(STATE, payload);
            }
            yard.stop().await.unwrap().unwrap();
            assert!(began.elapsed() < Duration::from_secs(4), "{payload:?}");
            assert!(yard.row().await.is_none(), "{payload:?}");
            assert_eq!(unread(&yard).await, Some(ValveUnread::UnreadableTopic));

            // From the first readable state on, the valve has the last word.
            yard.broker.report(STATE, "ON");
            yard.reads(true).await;
            assert_eq!(unread(&yard).await, None);
            let stop = yard.stop();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!stop.is_finished(), "{payload:?}: it reads on");
            stop.abort();
        }
    }

    /// Losing the connection does not make a valve unreadable again.
    #[tokio::test]
    async fn a_topic_that_was_read_once_counts_after_a_lost_connection() {
        let yard = Yard::new(|zone| zone.state_topic = Some(STATE.into())).await;
        yard.broker.report(STATE, "ON");
        yard.reads(true).await;
        yard.broker.hang_up();
        until("hung up", || async { !*yard.c.connected.lock().await }).await;
        yard.connected().await;
        let stop = yard.stop();
        yard.broker.hears(BACK_OFF).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!stop.is_finished(), "the valve has not said that it closed");
        yard.broker.report(STATE, "OFF");
        stop.await.unwrap().unwrap();
    }

    /// The bound passes: the valve is unclosed and has a little longer. Then its
    /// row is due, and the reaper settles it, without a word in History, since
    /// the valve reads off by then. The run's record ends there.
    #[tokio::test]
    async fn a_valve_that_never_reads_off_is_kept_as_unclosed() {
        let yard = Yard::new(|zone| zone.state_topic = Some(STATE.into())).await;
        yard.run().await.unwrap();
        yard.broker.report(STATE, "ON");
        yard.reads(true).await;
        let stop = yard.stop();
        yard.broker.hears(BACK_OFF).await;
        until("acknowledged", || async {
            let unanswered = yard.c.link.unanswered.lock().unwrap();
            unanswered.queued.is_empty() && unanswered.sent.is_empty()
        })
        .await;
        tokio::time::pause();
        let error = stop.await.unwrap().unwrap_err();
        tokio::time::resume();
        // An answer, not silence: another zone's run is not refused over it.
        assert!(matches!(error, ControllerError::Remote(_)), "{error:?}");
        assert_eq!(code(&error), FailureCode::MqttUnconfirmed);
        let row = yard.row().await.expect("the valve is not closed");
        let due = row.off_deadline_epoch;
        assert!(due <= now() + SLOW_VALVE_S, "not at the end of the run");
        assert!(due > now(), "a slow valve is no alarm yet");

        yard.broker.report(STATE, "OFF");
        yard.reads(false).await;
        let controller: Arc<dyn IrrigationController> = yard.c.clone();
        let registry = ControllerRegistry::new();
        registry.set(vec![(controller, true)]);
        let mut audit = reaper::ReapAudit::default();
        let runs = Some(&yard.runs);
        let settled =
            reaper::reap_once_audited(&yard.ledger, &registry, due, runs, None, &mut audit).await;
        assert_eq!(settled, 1);
        assert!(yard.row().await.is_none());
        let history = yard.runs.window(0, now() + 3_600).await.unwrap();
        assert_eq!(history.len(), 1, "{history:?}");
        assert!(history[0].end_epoch.unwrap() <= due, "{history:?}");
    }

    /// "Off" from before the run says nothing about the stop after it.
    #[tokio::test]
    async fn a_reading_from_before_the_run_confirms_no_stop() {
        let yard = Yard::new(|zone| zone.state_topic = Some(STATE.into())).await;
        yard.broker.report(STATE, "OFF");
        yard.reads(false).await;
        yard.run().await.unwrap();
        let stop = yard.stop();
        yard.broker.hears(BACK_OFF).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!stop.is_finished());
        yard.broker.report(STATE, "OFF");
        stop.await.unwrap().unwrap();
    }

    /// The run is reported as failed, so should its command arrive late, the
    /// off comes right behind it. Until then the deadline stands.
    #[tokio::test]
    async fn a_run_the_broker_never_acknowledges_is_closed_again() {
        let yard = Yard::new(|_| {}).await;
        yard.broker.silent(true);
        let run = yard.run();
        yard.broker.hears(BACK_ON).await;
        tokio::time::pause();
        let out = run.await.unwrap();
        tokio::time::resume();
        let RunOutcome::Failed {
            error,
            sent: true,
            deadline_armed: true,
        } = out
        else {
            panic!("{out:?}");
        };
        assert_eq!(code(&error), FailureCode::MqttUnacknowledged);
        assert!(yard.row().await.is_some());
        yard.broker.hears(BACK_OFF).await;
    }

    /// The connection drops with the on on its way, and nobody knows whether the
    /// board got it. The off goes out on the next connection, the on never does.
    #[tokio::test]
    async fn the_off_behind_a_lost_on_goes_out_after_a_reconnect() {
        let yard = Yard::new(|_| {}).await;
        yard.broker.silent(true);
        let run = yard.run();
        yard.broker.hears(BACK_ON).await;
        yard.broker.hang_up();
        yard.broker.silent(false);
        let out = run.await.unwrap();
        assert!(matches!(out, RunOutcome::Failed { .. }), "{out:?}");
        yard.broker.hears(BACK_OFF).await;
        assert_eq!(yard.broker.commands(), [BACK_ON, BACK_OFF]);
    }

    /// The same when nobody notices at first that the connection is gone: the
    /// off that was sent into it goes out again.
    #[tokio::test]
    async fn an_off_that_is_lost_with_its_connection_goes_out_again() {
        let yard = Yard::new(|_| {}).await;
        yard.broker.silent(true);
        let run = yard.run();
        yard.broker.hears(BACK_ON).await;
        tokio::time::pause();
        let out = run.await.unwrap();
        tokio::time::resume();
        assert!(matches!(out, RunOutcome::Failed { .. }), "{out:?}");
        yard.broker.hears(BACK_OFF).await;
        yard.broker.hang_up();
        yard.broker.silent(false);
        until("sent again", || async {
            yard.broker.commands() == [BACK_ON, BACK_OFF, BACK_OFF]
        })
        .await;
    }

    /// The connection is lost with a command on its way: that is an error at
    /// once, and nothing goes out later that nobody waits for.
    #[tokio::test]
    async fn a_command_does_not_outlive_its_connection() {
        let yard = Yard::new(|_| {}).await;
        yard.run().await.unwrap();
        yard.broker.silent(true);
        let began = Instant::now();
        let stop = yard.stop();
        yard.broker.hears(BACK_OFF).await;
        yard.broker.hang_up();
        let error = stop.await.unwrap().unwrap_err();
        assert!(began.elapsed() < ACK_WAIT, "it does not wait for nobody");
        // Not "disconnected", which stands for a command that never went out.
        assert_eq!(code(&error), FailureCode::MqttUnacknowledged);

        yard.broker.silent(false);
        until("hung up", || async { !*yard.c.connected.lock().await }).await;
        yard.connected().await;
        yard.stop().await.unwrap().unwrap();
        assert_eq!(yard.broker.commands(), [BACK_ON, BACK_OFF, BACK_OFF]);
        assert!(yard.row().await.is_none());
    }

    /// The loop fails while a stop waits for its answer: that is no answer, and
    /// the loop starts again with a connection of its own.
    #[tokio::test]
    async fn a_loop_that_fails_starts_again_and_confirms_nothing() {
        let yard = Yard::new(|_| {}).await;
        yard.run().await.unwrap();
        yard.broker.silent(true);
        let began = Instant::now();
        let stop = yard.stop();
        yard.broker.hears(BACK_OFF).await;
        yard.broker.report("test/panic", "");
        let error = stop.await.unwrap().unwrap_err();
        assert!(began.elapsed() < ACK_WAIT, "it does not wait for nobody");
        assert_eq!(code(&error), FailureCode::MqttUnacknowledged);
        assert!(yard.row().await.is_some());
        // Refused until the loop is back.
        let error = yard.stop().await.unwrap().unwrap_err();
        assert_eq!(code(&error), FailureCode::MqttDisconnected);

        yard.broker.silent(false);
        yard.connected().await;
        let task = yard.tasks.report().remove(0);
        assert_eq!(
            (task.name.as_str(), task.restarts),
            ("mqtt_controller:1", 1)
        );
        yard.stop().await.unwrap().unwrap();
        assert_eq!(yard.broker.commands(), [BACK_ON, BACK_OFF, BACK_OFF]);
        assert!(yard.row().await.is_none());
    }

    #[test]
    fn parse_flow_reads_plain_numbers_only() {
        assert_eq!(parse_flow(" 3.5 "), Some(3.5));
        assert_eq!(parse_flow("0"), Some(0.0));
        assert_eq!(parse_flow("nan-ish"), None);
        assert_eq!(parse_flow("{\"gpm\":3.5}"), None);
        for payload in ["NaN", "inf", "-1"] {
            assert_eq!(parse_flow(payload), None);
        }
    }

    #[tokio::test]
    async fn reported_state_requires_a_parseable_message_on_the_current_connection() {
        let tasks = Tasks::new();
        let c = MqttCommand::new("mq", cfg_stateful(), &tasks);
        tasks.shut_down();
        *c.connected.lock().await = true;
        assert!(!c.status().await.unwrap().zone_states[0].running_known);
        let mut reading = ReportedRunning::default();
        reading.observe("ON", "ON", "OFF");
        c.shared
            .running
            .lock()
            .await
            .insert("back_yard".into(), reading);
        let state = c.status().await.unwrap().zone_states.remove(0);
        assert!(state.running && state.running_known);
        reading.observe("malformed", "ON", "OFF");
        c.shared
            .running
            .lock()
            .await
            .insert("back_yard".into(), reading);
        let state = c.status().await.unwrap().zone_states.remove(0);
        assert!(state.running && !state.running_known);
        reading.observe("OFF", "ON", "OFF");
        c.shared
            .running
            .lock()
            .await
            .insert("back_yard".into(), reading);
        let state = c.status().await.unwrap().zone_states.remove(0);
        assert!(!state.running && state.running_known);
        clear_stale_telemetry(&c.shared).await;
        assert!(!c.status().await.unwrap().zone_states[0].running_known);
    }

    #[test]
    fn classify_availability_online_offline_indeterminate() {
        assert_eq!(
            classify_availability("online", "online", "offline"),
            Some(true)
        );
        assert_eq!(
            classify_availability(" OFFLINE ", "online", "offline"),
            Some(false)
        );
        // Anything else is indeterminate -> caller leaves last value alone.
        assert_eq!(classify_availability("weird", "online", "offline"), None);
    }
}
