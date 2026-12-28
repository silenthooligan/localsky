//! The connection to one ESPHome node, held by one task.
//!
//! The task connects, reads what the node has, follows its states and carries
//! out orders one after another in the order they came. While there is no
//! connection it answers every order with "not sent", so nothing waits in a
//! queue to open a valve later. It is one of the supervised background tasks:
//! one that fails starts again, and counts as no connection until then.

use std::collections::HashMap;
use std::panic::{resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::wire::{id, Fields, Link, Message, Payload, WireResult, OPERATION};
use crate::failure::{Failure, FailureCode};
use crate::tasks::{Ended, Heartbeat, Next, Tasks, ESPHOME_CONTROLLER};

/// How long connecting may take, up to the node's list of entities. An ESP8266
/// needs a second or two for the encryption alone.
const CONNECT_WAIT: Duration = Duration::from_secs(8);
/// The wait before connecting again: doubled after each failure, up to the last.
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
/// A connection that lasted this long starts the waits from the beginning.
const STEADY: Duration = Duration::from_secs(30);
/// A quiet node is asked whether it is there.
const PING_EVERY: Duration = Duration::from_secs(20);
/// It answers at once, or the connection is dead.
const PONG_WAIT: Duration = Duration::from_secs(8);
/// How long a new state may take.
const STATE_WAIT: Duration = Duration::from_secs(5);
/// A valve is a motor that has to turn. And a `sprinkler` component opens a
/// valve only after its pause since the one before, usually some seconds.
const SLOW_STATE_WAIT: Duration = Duration::from_secs(15);
/// While a new state is awaited, the node is asked for its states this often.
const READ_EVERY: Duration = Duration::from_secs(1);
/// The pause between a node's word that it has read a command and the question
/// for its states. A switch of a `sprinkler` component, or a template switch
/// with a lambda, first repeats what it was told, and says what its valve really
/// does from the node's next round of work on. The question must not come in the
/// same round; the next one starts after 16 milliseconds.
const SETTLE: Duration = Duration::from_millis(50);
/// The most switches and valves taken from one node. Eight port expanders with
/// sixteen relays each, all that fit on one bus, make 128 zones, and with a
/// `sprinkler` component every zone has three switches: under 400.
pub(super) const ENTITIES_MAX: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Domain {
    Switch,
    Valve,
}

impl Domain {
    pub fn as_str(self) -> &'static str {
        match self {
            Domain::Switch => "switch",
            Domain::Valve => "valve",
        }
    }
}

/// The node's own number for an entity, and the sub-device it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub key: u32,
    pub device: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Entity {
    pub key: Key,
    pub domain: Domain,
    pub object_id: String,
    pub name: String,
    /// Neither a setting nor a diagnostic of the node.
    pub plain: bool,
}

/// What the node last said about an entity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct State {
    /// `None`: the node has no state for it yet. A valve is running until it
    /// is shut and at rest.
    pub running: Option<bool>,
    closing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Want {
    On,
    Off,
    /// No command: only what the state is.
    Report,
}

impl Want {
    fn met_by(self, state: State) -> bool {
        match self {
            Want::On => state.running == Some(true) && !state.closing,
            Want::Off => state.running == Some(false),
            Want::Report => true,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum Answer {
    /// The node reported the wanted state after it received the command.
    Confirmed,
    /// The node has read the command, and no such report came in time.
    Taken,
    /// Sent, and not a word from the node since. It may have arrived.
    Unanswered,
    /// Never sent. With the last reason there is no connection, if any.
    NotSent(Option<Box<Failure>>),
}

/// The node as the task knows it.
#[derive(Debug, Clone, Default)]
pub(super) struct View {
    /// The first connection has succeeded or failed.
    settled: bool,
    pub up: bool,
    pub failure: Option<Box<Failure>>,
    pub version: Option<String>,
    pub entities: Arc<Vec<Entity>>,
    pub states: HashMap<Key, State>,
}

struct Order {
    wants: Vec<(Entity, Want)>,
    reply: oneshot::Sender<Vec<Answer>>,
}

impl Order {
    fn refuse(self, failure: Option<Box<Failure>>) {
        let answers = vec![Answer::NotSent(failure); self.wants.len()];
        let _ = self.reply.send(answers);
    }
}

/// A handle to the task. The task ends with the last one.
#[derive(Clone)]
pub(super) struct Connection {
    orders: mpsc::Sender<Order>,
    view: watch::Receiver<View>,
    starts: Arc<AtomicU64>,
}

impl Connection {
    /// The connection is a task among `tasks`.
    pub fn open(
        controller: String,
        host: String,
        port: u16,
        key: Option<[u8; 32]>,
        tasks: &Tasks,
    ) -> Self {
        let (orders, inbox) = mpsc::channel(32);
        let (publish, view) = watch::channel(View::default());
        let task = Task {
            controller,
            host,
            port,
            key,
            inbox,
            publish,
        };
        // A number and not the id: the owner chose the id, and the name of a
        // task is in the settings summary for a public issue.
        let others = tasks.report();
        let mut names = (1..).map(|n| format!("{ESPHOME_CONTROLLER}:{n}"));
        let name = names
            .find(|name| others.iter().all(|other| other.name != *name))
            .unwrap_or_default();
        let run = |beat: Heartbeat, task: Arc<Mutex<Task>>| async move {
            task.lock().await.run_or_fail(&beat).await;
        };
        let task = Arc::new(Mutex::new(task));
        tasks.supervise_until(&name, task, run, |ended| match ended {
            Ended::Panicked => Next::Restart("panicked".into()),
            // The last handle is gone, and the controller with it.
            Ended::Returned(()) => Next::Done,
        });
        Self {
            orders,
            view,
            starts: Arc::default(),
        }
    }

    /// What the task last published. Once the tasks have been told to end,
    /// there is no connection, whatever it said before.
    pub fn view(&self) -> View {
        match self.view.has_changed() {
            Ok(_) => self.view.borrow().clone(),
            Err(_) => View::default(),
        }
    }

    pub async fn settled(&self) -> View {
        let _ = self.view.clone().wait_for(|view| view.settled).await;
        self.view()
    }

    /// Wait until there is a connection. `false`: there will be none any more.
    pub async fn up(&self) -> bool {
        let _ = self.view.clone().wait_for(|view| view.up).await;
        self.view.has_changed().is_ok()
    }

    /// Counts the commands so far that open something.
    pub fn starts(&self) -> u64 {
        self.starts.load(Ordering::SeqCst)
    }

    /// Send the commands together and wait for the node's word on each.
    pub async fn set(&self, wants: Vec<(Entity, Want)>) -> Vec<Answer> {
        if wants.is_empty() {
            return Vec::new();
        }
        if wants.iter().any(|(_, want)| *want == Want::On) {
            self.starts.fetch_add(1, Ordering::SeqCst);
        }
        let count = wants.len();
        let (reply, answers) = oneshot::channel();
        if self.orders.send(Order { wants, reply }).await.is_err() {
            return vec![Answer::NotSent(None); count];
        }
        // The task answers every order it takes. When it has failed with this
        // one in its hands, whether the command went out is not known.
        answers
            .await
            .unwrap_or_else(|_| vec![Answer::Unanswered; count])
    }
}

struct Task {
    controller: String,
    host: String,
    port: u16,
    key: Option<[u8; 32]>,
    inbox: mpsc::Receiver<Order>,
    publish: watch::Sender<View>,
}

/// An order whose commands went out.
struct Pending {
    order: Order,
    /// `true` once the node has reported the wanted state.
    met: Vec<bool>,
    /// The answer to this ping comes after the node has read the commands.
    read: u64,
    /// It has come.
    taken: bool,
    /// The answer to this one comes after the node has had time to carry them
    /// out: a state before it may be older than that, or a mere echo of the
    /// command. `None`: not sent yet.
    fence: Option<u64>,
    until: Instant,
    ask_again: Instant,
}

impl Pending {
    fn answer(self) {
        let answers = self
            .met
            .iter()
            .map(|met| match (met, self.taken) {
                (true, _) => Answer::Confirmed,
                (false, true) => Answer::Taken,
                (false, false) => Answer::Unanswered,
            })
            .collect();
        let _ = self.order.reply.send(answers);
    }
}

/// Why a connection ended.
enum End {
    Failed(Box<Failure>),
    /// Nobody holds the controller any more.
    Dropped,
}

impl Task {
    /// `run`, and when that fails, no connection from then on. The next start
    /// comes some seconds later, and until then nothing can be confirmed: who
    /// waits for an answer hears so now, and a new command is refused.
    async fn run_or_fail(&mut self, beat: &Heartbeat) {
        let ended = AssertUnwindSafe(self.run(beat)).catch_unwind().await;
        if let Err(panic) = ended {
            self.publish.send_replace(View {
                settled: true,
                ..View::default()
            });
            while let Ok(order) = self.inbox.try_recv() {
                order.refuse(None);
            }
            resume_unwind(panic);
        }
    }

    async fn run(&mut self, beat: &Heartbeat) {
        let mut wait = RETRY_FIRST;
        loop {
            let started = Instant::now();
            match self.session(beat).await {
                End::Dropped => return,
                End::Failed(failure) => {
                    let known = self.publish.borrow().failure.as_ref().map(|f| f.code);
                    if known == Some(failure.code) {
                        debug!(controller = %self.controller, %failure, "esphome: still no connection");
                    } else {
                        warn!(controller = %self.controller, %failure, "esphome: no connection");
                    }
                    self.publish.send_replace(View {
                        settled: true,
                        failure: Some(failure),
                        ..View::default()
                    });
                }
            }
            if started.elapsed() >= STEADY {
                wait = RETRY_FIRST;
            }
            beat.mark();
            if !self.refuse_until(tokio::time::sleep(wait)).await {
                return;
            }
            wait = (wait * 2).min(RETRY_MAX);
        }
    }

    /// Answer every order with "not sent" until `end`. `false`: nobody holds
    /// the controller any more.
    async fn refuse_until(&mut self, end: impl std::future::Future<Output = ()>) -> bool {
        tokio::pin!(end);
        loop {
            tokio::select! {
                () = &mut end => return true,
                order = self.inbox.recv() => match order {
                    Some(order) => order.refuse(self.publish.borrow().failure.clone()),
                    None => return false,
                },
            }
        }
    }

    /// One connection, from the first byte to the last.
    async fn session(&mut self, beat: &Heartbeat) -> End {
        beat.mark();
        let (host, port, key) = (self.host.clone(), self.port, self.key);
        let mut opened = None;
        let connecting = async {
            let work = introduce(&host, port, key.as_ref());
            opened = Some(match tokio::time::timeout(CONNECT_WAIT, work).await {
                Ok(result) => result,
                Err(_) => Err(Box::new(Failure::new(FailureCode::Timeout, OPERATION))),
            });
        };
        if !self.refuse_until(connecting).await {
            return End::Dropped;
        }
        let (mut link, view) = match opened {
            Some(Ok(opened)) => opened,
            Some(Err(failure)) => return End::Failed(failure),
            None => return End::Dropped,
        };
        info!(
            controller = %self.controller,
            entities = view.entities.len(),
            version = view.version.as_deref().unwrap_or("unknown"),
            "esphome: connected"
        );
        self.publish.send_replace(view);
        self.follow(&mut link, beat).await
    }

    async fn follow(&mut self, link: &mut Link, beat: &Heartbeat) -> End {
        let mut pending: Vec<Pending> = Vec::new();
        let (mut pings, mut pongs) = (0u64, 0u64);
        let mut last_heard = Instant::now();
        let mut last_ping = Instant::now();
        let end = loop {
            // A quiet node is pinged, so this comes by every few seconds.
            beat.mark();
            // The next moment at which there is something to do without the
            // node saying anything.
            let quiet = if pings > pongs {
                last_ping.max(last_heard) + PONG_WAIT
            } else {
                last_heard.max(last_ping) + PING_EVERY
            };
            let next = pending
                .iter()
                .map(|p| p.until.min(p.ask_again))
                .fold(quiet, Instant::min);
            let outcome = tokio::select! {
                message = link.receive() => match message {
                    Ok(message) => {
                        last_heard = Instant::now();
                        if message.id == id::PING_RESPONSE {
                            pongs += 1;
                            for order in pending.iter_mut().filter(|p| p.read == pongs) {
                                order.taken = true;
                                order.ask_again = last_heard + SETTLE;
                            }
                            Ok(())
                        } else {
                            self.hear(link, &message, &mut pending, pongs).await
                        }
                    }
                    Err(failure) => Err(failure),
                },
                order = self.inbox.recv() => {
                    let Some(order) = order else { break End::Dropped };
                    match send_order(link, order, pings).await {
                        Ok(Some(sent)) => {
                            pings += 1;
                            last_ping = Instant::now();
                            pending.push(sent);
                            Ok(())
                        }
                        Ok(None) => Ok(()),
                        Err(failure) => Err(failure),
                    }
                }
                () = tokio::time::sleep_until(next) => {
                    let now = Instant::now();
                    for late in pending.extract_if(.., |p| now >= p.until) {
                        late.answer();
                    }
                    if now >= quiet && pings > pongs {
                        Err(Box::new(Failure::new(FailureCode::Timeout, OPERATION)))
                    } else if now >= quiet {
                        pings += 1;
                        last_ping = now;
                        link.send(&[(id::PING_REQUEST, Payload::default())]).await
                    } else if is_time_to_ask(&mut pending, now, pings, pongs) {
                        // A node says nothing by itself when a switch was
                        // already as it should be. Only this question is
                        // repeated, never a command.
                        pings += 1;
                        last_ping = now;
                        link.send(&[
                            (id::PING_REQUEST, Payload::default()),
                            (id::SUBSCRIBE_STATES, Payload::default()),
                        ])
                        .await
                    } else {
                        Ok(())
                    }
                }
            };
            if let Err(failure) = outcome {
                break End::Failed(failure);
            }
        };
        // What went out and was not confirmed stays that way.
        pending.into_iter().for_each(Pending::answer);
        end
    }

    async fn hear(
        &mut self,
        link: &mut Link,
        message: &Message,
        pending: &mut Vec<Pending>,
        pongs: u64,
    ) -> WireResult<()> {
        #[cfg(test)]
        assert_ne!(message.id, id::TEST_PANIC, "a test ends the task");
        if let Some((key, state)) = read_state(message)? {
            // What the node did not list is nothing this can name or command.
            self.publish.send_if_modified(|view| {
                let listed = view.entities.iter().any(|entity| entity.key == key);
                if listed {
                    view.states.insert(key, state);
                }
                listed
            });
            let answered = |p: &&mut Pending| p.fence.is_some_and(|fence| pongs >= fence);
            for order in pending.iter_mut().filter(answered) {
                for ((entity, want), met) in order.order.wants.iter().zip(&mut order.met) {
                    if entity.key == key && want.met_by(state) {
                        *met = true;
                    }
                }
            }
            for done in pending.extract_if(.., |p| p.met.iter().all(|met| *met)) {
                done.answer();
            }
            return Ok(());
        }
        housekeeping(link, message).await
    }
}

/// The commands, and a ping to know when the node has read them. `None`: nobody
/// waits for the order any more, so what would open a valve is not sent.
async fn send_order(link: &mut Link, order: Order, pings: u64) -> WireResult<Option<Pending>> {
    if order.reply.is_closed() && order.wants.iter().any(|(_, want)| *want == Want::On) {
        return Ok(None);
    }
    let mut messages: Vec<_> = order.wants.iter().filter_map(command).collect();
    messages.push((id::PING_REQUEST, Payload::default()));
    let now = Instant::now();
    let slow = |(entity, want): &(Entity, Want)| match want {
        Want::On => true,
        Want::Off => entity.domain == Domain::Valve,
        Want::Report => false,
    };
    let wait = match order.wants.iter().any(slow) {
        true => SLOW_STATE_WAIT,
        false => STATE_WAIT,
    };
    let sent = Pending {
        met: vec![false; order.wants.len()],
        order,
        read: pings + 1,
        taken: false,
        fence: None,
        until: now + wait,
        // Until the node has read the commands there is nothing to ask.
        ask_again: now + wait,
    };
    if let Err(failure) = link.send(&messages).await {
        // Some of it may have arrived.
        sent.answer();
        return Err(failure);
    }
    Ok(Some(sent))
}

fn command((entity, want): &(Entity, Want)) -> Option<(u16, Payload)> {
    let on = match want {
        Want::On => true,
        Want::Off => false,
        Want::Report => return None,
    };
    let payload = Payload::default().fixed32(1, entity.key.key);
    let device = u64::from(entity.key.device);
    Some(match entity.domain {
        Domain::Switch => (id::SWITCH_COMMAND, payload.flag(2, on).uint(3, device)),
        Domain::Valve => (
            id::VALVE_COMMAND,
            payload
                .flag(2, true)
                .float(3, if on { 1.0 } else { 0.0 })
                .uint(5, device),
        ),
    })
}

/// Whether an order needs the node's states now. The next ping goes out just
/// before the question, so for an order that asks for the first time the
/// states after its answer count.
fn is_time_to_ask(pending: &mut [Pending], now: Instant, pings: u64, pongs: u64) -> bool {
    let mut due = false;
    for order in pending.iter_mut().filter(|p| now >= p.ask_again) {
        // One question at a time: more of them would only make a slow node
        // slower, until no answer comes in time.
        if pings > pongs {
            order.ask_again = now + SETTLE;
        } else {
            order.fence.get_or_insert(pings + 1);
            order.ask_again = now + READ_EVERY;
            due = true;
        }
    }
    due
}

/// What a node may ask at any time. Everything else it sends is about parts of
/// it that do not water.
async fn housekeeping(link: &mut Link, message: &Message) -> WireResult<()> {
    match message.id {
        id::PING_REQUEST => link.send(&[(id::PING_RESPONSE, Payload::default())]).await,
        id::DISCONNECT_REQUEST => {
            let _ = link
                .send(&[(id::DISCONNECT_RESPONSE, Payload::default())])
                .await;
            Err(Box::new(Failure::new(FailureCode::StreamClosed, OPERATION)))
        }
        // Sent only by a node from before 2026.1 that still has a password.
        id::AUTH_RESPONSE if Fields::read(&message.payload)?.flag(1) => Err(Box::new(
            Failure::new(FailureCode::EsphomePassword, OPERATION),
        )),
        _ => Ok(()),
    }
}

fn read_state(message: &Message) -> WireResult<Option<(Key, State)>> {
    if !matches!(message.id, id::SWITCH_STATE | id::VALVE_STATE) {
        return Ok(None);
    }
    let fields = Fields::read(&message.payload)?;
    let (device, state) = if message.id == id::SWITCH_STATE {
        let state = State {
            running: (!fields.flag(4)).then(|| fields.flag(2)),
            closing: false,
        };
        (fields.uint(3), state)
    } else {
        // 0 is idle, 1 opening, 2 closing. A position that is not a number is
        // no position, and must not read as shut.
        let (position, moving) = (fields.float(2), fields.uint(3));
        let state = State {
            running: (moving != 0 || !position.is_nan()).then_some(moving != 0 || position > 0.0),
            closing: moving == 2,
        };
        (fields.uint(4), state)
    };
    let key = Key {
        key: fields.fixed32(1),
        device: device as u32,
    };
    Ok(Some((key, state)))
}

/// ESPHome's rule for an object id, for a node that no longer sends one.
fn object_id(name: &str) -> String {
    name.chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '_' | '-') => c,
            _ => '_',
        })
        .collect()
}

fn read_entity(message: &Message, node: &str) -> WireResult<Entity> {
    let fields = Fields::read(&message.payload)?;
    let (domain, category, device) = if message.id == id::LIST_SWITCH {
        (Domain::Switch, 8, 10)
    } else {
        (Domain::Valve, 7, 12)
    };
    // An entity without a name goes by the node's.
    let name = Some(fields.text(3)).filter(|name| !name.is_empty());
    let name = name.unwrap_or_else(|| node.to_string());
    let sent = Some(fields.text(1)).filter(|sent| !sent.is_empty());
    Ok(Entity {
        key: Key {
            key: fields.fixed32(2),
            device: fields.uint(device) as u32,
        },
        domain,
        object_id: sent.unwrap_or_else(|| object_id(&name)),
        name,
        plain: fields.uint(category) == 0,
    })
}

/// Connect, say who is calling, and read what the node has.
async fn introduce(host: &str, port: u16, key: Option<&[u8; 32]>) -> WireResult<(Link, View)> {
    let mut link = Link::open(host, port, key).await?;
    let hello = Payload::default()
        .text(1, "LocalSky")
        .uint(2, 1)
        .uint(3, 14);
    link.send(&[
        (id::HELLO_REQUEST, hello),
        // For a node from before 2026.1. A newer one passes over it, so its
        // answer is not waited for.
        (id::AUTH_REQUEST, Payload::default()),
        (id::DEVICE_INFO_REQUEST, Payload::default()),
        (id::LIST_ENTITIES_REQUEST, Payload::default()),
    ])
    .await?;

    let (mut node, mut version) = (String::new(), None);
    let mut entities = Vec::new();
    loop {
        let message = link.receive().await?;
        match message.id {
            id::HELLO_RESPONSE => {
                if Fields::read(&message.payload)?.uint(1) > 1 {
                    let mut failure = Failure::new(FailureCode::StreamProtocol, OPERATION);
                    failure.error_kind = Some("newer_protocol");
                    return Err(Box::new(failure));
                }
            }
            id::DEVICE_INFO_RESPONSE => {
                let fields = Fields::read(&message.payload)?;
                let friendly = Some(fields.text(13)).filter(|name| !name.is_empty());
                node = friendly.unwrap_or_else(|| fields.text(2));
                version = Some(fields.text(4)).filter(|version| !version.is_empty());
            }
            id::LIST_SWITCH | id::LIST_VALVE if entities.len() == ENTITIES_MAX => {
                let failure = Failure::new(FailureCode::EsphomeTooMany, OPERATION);
                return Err(Box::new(failure));
            }
            id::LIST_SWITCH | id::LIST_VALVE => entities.push(read_entity(&message, &node)?),
            id::LIST_DONE => break,
            _ => housekeeping(&mut link, &message).await?,
        }
    }
    link.send(&[(id::SUBSCRIBE_STATES, Payload::default())])
        .await?;
    let view = View {
        settled: true,
        up: true,
        failure: None,
        version,
        entities: Arc::new(entities),
        states: HashMap::new(),
    };
    Ok((link, view))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Its last word must not stand as the state of the valves.
    #[tokio::test]
    async fn a_connection_whose_task_is_gone_is_down_and_sends_nothing() {
        let (orders, inbox) = mpsc::channel(1);
        let (publish, view) = watch::channel(View {
            settled: true,
            up: true,
            ..View::default()
        });
        let connection = Connection {
            orders,
            view,
            starts: Arc::default(),
        };
        assert!(connection.view().up);
        drop((inbox, publish));
        assert!(!connection.view().up);
        assert!(!connection.settled().await.up);
        assert!(!connection.up().await, "nothing to wait for");
        let entity = Entity {
            key: Key { key: 7, device: 0 },
            domain: Domain::Switch,
            object_id: "front_lawn".into(),
            name: "Front Lawn".into(),
            plain: true,
        };
        let answers = connection.set(vec![(entity, Want::On)]).await;
        assert!(matches!(answers[..], [Answer::NotSent(None)]));
    }

    /// The rule is ESPHome's own (`str_sanitize` after `str_snake_case`).
    #[test]
    fn an_object_id_is_made_the_way_the_node_makes_it() {
        assert_eq!(object_id("Front Lawn"), "front_lawn");
        assert_eq!(object_id("Zone-1 (back)"), "zone-1__back_");
        assert_eq!(object_id("Césped"), "c_sped");
    }

    #[test]
    fn a_valve_is_off_only_when_it_is_shut_and_at_rest() {
        let heard = |position: f32, moving: u64| {
            let payload = Payload::default()
                .fixed32(1, 7)
                .float(2, position)
                .uint(3, moving)
                .0;
            let message = Message {
                id: id::VALVE_STATE,
                payload,
            };
            read_state(&message).unwrap().unwrap().1
        };
        assert!(Want::Off.met_by(heard(0.0, 0)));
        for still_wet in [heard(0.0, 2), heard(0.4, 2), heard(0.4, 0), heard(0.0, 1)] {
            assert!(!Want::Off.met_by(still_wet), "{still_wet:?}");
            assert_eq!(still_wet.running, Some(true));
        }
        assert!(Want::On.met_by(heard(1.0, 0)));
        assert!(Want::On.met_by(heard(0.2, 1)));
        assert!(!Want::On.met_by(heard(0.8, 2)), "on its way shut");
        let nowhere = heard(f32::NAN, 0);
        assert_eq!(nowhere.running, None, "no position is not shut");
        assert!(!Want::Off.met_by(nowhere));
    }

    #[test]
    fn a_switch_without_a_state_is_neither_on_nor_off() {
        let payload = Payload::default().fixed32(1, 7).flag(4, true).0;
        let message = Message {
            id: id::SWITCH_STATE,
            payload,
        };
        let (_, state) = read_state(&message).unwrap().unwrap();
        assert_eq!(state.running, None);
        assert!(!Want::Off.met_by(state) && !Want::On.met_by(state));
        assert!(Want::Report.met_by(state));
    }
}
