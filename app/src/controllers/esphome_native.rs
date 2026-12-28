//! An ESPHome device as a sprinkler controller, over its native protocol.
//!
//! One task holds the connection to the node (`connection.rs`); the protocol
//! itself is in `wire.rs`. Zones are the node's switches and valves, one entity
//! per zone.
//!
//! What this adapter promises about water:
//!
//!   - LocalSky ends the run: the zone's own timer turns the entity off. A stop
//!     or a newer run replaces that timer, and a timer whose run is over sends
//!     nothing. With the node away at that moment, the timer waits for it.
//!   - A command counts as done when the node reports the new state after it has
//!     carried out the command. "Stopped" means the node says off.
//!   - An off that is not needed is not sent. On a node with ESPHome's
//!     `sprinkler` component an off to one valve, even one that is shut, ends
//!     whatever the component waters.
//!   - No connection: the command was not sent, and nothing opened. Sent and no
//!     new state in time: the zone may be open, so its timer and its deadline
//!     stay armed.
//!   - A command that went out is never repeated by itself, and one that nobody
//!     waits for any more is not sent late.

mod connection;
mod wire;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{debug, warn};

use self::connection::{Answer, Connection, Entity, View, Want};
use crate::config::schema::EsphomeNativeConfig;
use crate::controllers::guard::RUN_SECONDS_MAX;
use crate::failure::{Failure, FailureCode};
use crate::model::ValveUnread;
use crate::ports::irrigation_controller::{
    ControllerCaps, ControllerError, ControllerResult, ControllerStatus, DiscoveredZone,
    IrrigationController, RunHandle, RunRecord, ZoneRuntimeStatus,
};
use crate::tasks::Tasks;

/// How long a start from before a restart of LocalSky may take to open its
/// valve. The delays of a `sprinkler` component are usually some seconds.
const OLD_START: Duration = Duration::from_secs(120);

pub struct EsphomeNative {
    id: String,
    /// By zone slug.
    zones: BTreeMap<String, Zone>,
    connection: Connection,
}

/// One zone and the entity it opens.
#[derive(Clone)]
struct Zone {
    controller: String,
    slug: String,
    /// `switch.<object id>` or `valve.<object id>`.
    station: String,
    /// Held while a command for the zone is under way, so what is checked under
    /// it is still true when the command goes out.
    turn: Arc<Mutex<Shutoff>>,
    connection: Connection,
    /// When this process began to look after it.
    since: Instant,
}

/// The shutoff of a zone's latest run.
#[derive(Default)]
struct Shutoff {
    /// Counts the zone's runs and stops. A timer belongs to one of them.
    generation: u64,
    timer: Option<JoinHandle<()>>,
    known: Known,
}

/// What this process knows about a zone since the node last said that it is
/// off.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Known {
    /// The node has not said it to this process. For the first two minutes a
    /// start from before a restart of LocalSky may still be on its way.
    #[default]
    Nothing,
    /// Off, and nothing was started since.
    Off,
    /// A start that the node confirmed.
    Opened,
    /// A start that was sent and not confirmed. The valve may still open: a
    /// `sprinkler` component has delays before it does.
    MayOpen,
}

impl Shutoff {
    /// A newer command took effect: the timer of the run before it is void,
    /// even one that has fired and waits for its turn.
    fn supersede(&mut self) {
        self.generation += 1;
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }

    /// The node says off.
    fn closed(&mut self) {
        self.known = Known::Off;
        self.supersede();
    }
}

impl Drop for EsphomeNative {
    /// The timers end with the controller. The deadline ledger closes what was
    /// still running.
    fn drop(&mut self) {
        for zone in self.zones.values() {
            // Taken only by a timer that is closing its zone right now.
            if let Ok(mut shutoff) = zone.turn.try_lock() {
                shutoff.supersede();
            }
        }
    }
}

/// Every name an entity can be bound by, the plain one first. ESPHome's object
/// id is made from the name, so two names in another script can end up with the
/// same one, and a sub-device can repeat a name of its parent.
fn names(entity: &Entity) -> [String; 3] {
    let domain = entity.domain.as_str();
    [
        format!("{domain}.{}", entity.object_id),
        format!("{domain}.{}", entity.name),
        format!("{domain}.{}@{}", entity.object_id, entity.key.device),
    ]
}

/// The one entity a station names. A name that fits two entities fits none:
/// the wrong zone would be watered half of the time.
fn entity_for<'a>(station: &str, entities: &'a [Entity]) -> Option<&'a Entity> {
    let mut fitting = entities
        .iter()
        .filter(|entity| names(entity).iter().any(|name| name == station));
    let found = fitting.next();
    found.filter(|_| fitting.next().is_none())
}

fn discovered(entities: &[Entity]) -> Vec<DiscoveredZone> {
    let mut zones = Vec::new();
    // A node's restart switch or a sprinkler component's settings are marked
    // as configuration by ESPHome. They are not zones.
    for entity in entities.iter().filter(|entity| entity.plain) {
        let station = names(entity)
            .into_iter()
            .find(|name| entity_for(name, entities).is_some());
        match station {
            Some(station_id) => zones.push(DiscoveredZone {
                station_id,
                name: entity.name.clone(),
            }),
            None => warn!(entity = %entity.name, "two entities of the node have the same name"),
        }
    }
    zones
}

/// Whether the node refuses this connection for good, until somebody changes
/// the key on one side.
fn is_credential(failure: &Failure) -> bool {
    matches!(
        failure.code,
        FailureCode::EsphomeKey
            | FailureCode::EsphomeKeyMissing
            | FailureCode::EsphomePlaintext
            | FailureCode::EsphomePassword
    )
}

/// The command never left: nothing opened and nothing closed.
fn not_sent(cause: Option<Box<Failure>>) -> ControllerError {
    match cause {
        Some(cause) if is_credential(&cause) => ControllerError::AuthFailed(cause),
        cause => {
            let mut failure =
                Failure::new(FailureCode::EsphomeDisconnected, "ESPHome command delivery");
            failure.causes = cause.into_iter().map(|cause| *cause).collect();
            ControllerError::transport(failure)
        }
    }
}

/// Whether nothing went out because there is no connection.
fn is_not_sent(error: &ControllerError) -> bool {
    match error {
        ControllerError::AuthFailed(_) => true,
        ControllerError::Transport(failure) => failure.code == FailureCode::EsphomeDisconnected,
        _ => false,
    }
}

/// The node answers and does not have what the zone is bound to. An answer, not
/// silence: silence would keep every other zone from being watered.
fn missing(station: &str) -> ControllerError {
    ControllerError::remote(
        Failure::new(FailureCode::EsphomeNoEntity, "ESPHome stop").with_resource(station),
    )
}

/// The node has the command and did not report the new state.
fn unconfirmed(station: &str) -> Failure {
    Failure::new(
        FailureCode::EsphomeUnconfirmed,
        "ESPHome command confirmation",
    )
    .with_resource(station)
}

/// The command left and the node said nothing.
fn unanswered(station: &str) -> ControllerError {
    ControllerError::transport(
        Failure::new(FailureCode::EsphomeUnanswered, "ESPHome command delivery")
            .with_resource(station),
    )
}

/// What the answer to an off means to whoever asked for it.
fn closed(answer: Option<Answer>, station: &str) -> ControllerResult<()> {
    match answer {
        Some(Answer::Confirmed) => Ok(()),
        // An answer, not silence: silence would keep every other zone from
        // being watered.
        Some(Answer::Taken) => Err(ControllerError::remote(unconfirmed(station))),
        Some(Answer::Unanswered) => Err(unanswered(station)),
        Some(Answer::NotSent(cause)) => Err(not_sent(cause)),
        None => Err(not_sent(None)),
    }
}

impl EsphomeNative {
    /// The connection to the device is a task among `tasks`.
    pub fn new(
        id: impl Into<String>,
        config: EsphomeNativeConfig,
        tasks: &Tasks,
    ) -> ControllerResult<Self> {
        let id = id.into();
        let entered = config.encryption_key.as_deref().map(str::trim);
        let key = match entered.filter(|key| !key.is_empty()) {
            None => None,
            Some(key) => Some(crate::station_id::esphome_key(key).ok_or_else(|| {
                ControllerError::init(
                    Failure::new(FailureCode::ConfigField, "ESPHome controller")
                        .with_field("encryption_key"),
                )
            })?),
        };
        let host = config.host.trim().to_string();
        let connection = Connection::open(id.clone(), host, config.port, key, tasks);
        let zones = config.zone_entity_map.into_iter().map(|(slug, station)| {
            let zone = Zone {
                controller: id.clone(),
                slug: slug.clone(),
                station,
                turn: Arc::default(),
                connection: connection.clone(),
                since: Instant::now(),
            };
            (slug, zone)
        });
        Ok(Self {
            zones: zones.collect(),
            id,
            connection,
        })
    }

    /// The node as it is now, or why there is no connection. Waits for the
    /// first connection to succeed or fail, never for a later one.
    async fn connected(&self) -> ControllerResult<View> {
        let view = self.connection.settled().await;
        if view.up {
            return Ok(view);
        }
        Err(match view.failure {
            Some(failure) if is_credential(&failure) => ControllerError::AuthFailed(failure),
            Some(failure) => ControllerError::Transport(failure),
            None => not_sent(None),
        })
    }

    fn zone(&self, slug: &str) -> ControllerResult<&Zone> {
        self.zones
            .get(slug)
            .ok_or_else(|| ControllerError::ZoneUnknown(slug.to_string()))
    }
}

impl Zone {
    /// The zone's entity on the connected node.
    fn entity(&self) -> ControllerResult<Entity> {
        let view = self.connection.view();
        if !view.up {
            return Err(not_sent(view.failure));
        }
        entity_for(&self.station, &view.entities)
            .cloned()
            .ok_or_else(|| ControllerError::ZoneUnknown(self.slug.clone()))
    }

    /// The zone's turn. A node that is away is refused before the wait.
    async fn turn(&self) -> ControllerResult<OwnedMutexGuard<Shutoff>> {
        self.entity()?;
        Ok(self.turn.clone().lock_owned().await)
    }

    /// Close the zone, and return once the node says that it is off. The caller
    /// has the zone's turn.
    ///
    /// The off is sent unless the node says that the zone is off already and no
    /// start can still be on its way: see `Known`.
    async fn close(&self, shutoff: &mut Shutoff) -> ControllerResult<()> {
        // Looked up now: the node may have come back with other entities while
        // the caller waited.
        let entity = self.entity()?;
        let on_its_way = match shutoff.known {
            Known::Nothing => self.since.elapsed() < OLD_START,
            Known::MayOpen => true,
            Known::Off | Known::Opened => false,
        };
        if on_its_way || !self.reads_off(&entity).await? {
            let answer = self.connection.set(vec![(entity, Want::Off)]).await.pop();
            closed(answer, &self.station)?;
        }
        shutoff.known = Known::Off;
        Ok(())
    }

    /// Ask the node now, and say whether it answers off.
    async fn reads_off(&self, entity: &Entity) -> ControllerResult<bool> {
        let asked = || vec![(entity.clone(), Want::Report)];
        for _ in 0..2 {
            let starts = self.connection.starts();
            let answer = self.connection.set(asked()).await.pop();
            if let Some(Answer::NotSent(cause)) = answer {
                return Err(not_sent(cause));
            }
            let state = self.connection.view().states.get(&entity.key).copied();
            if matches!(answer, Some(Answer::Confirmed))
                && state.is_some_and(|state| state.running == Some(false))
            {
                return Ok(true);
            }
            // Another zone was started while this one was asked about. Where
            // only one can be open, that has closed this one, and the off would
            // end the other: ask again.
            if self.connection.starts() == starts {
                break;
            }
        }
        Ok(false)
    }
}

/// What a run needs until its shutoff is armed, on its own feet: a caller that
/// goes away in between must not leave a zone open without its timer.
struct Start {
    zone: Zone,
    entity: Entity,
    seconds: u32,
}

impl Start {
    async fn run(self, mut shutoff: OwnedMutexGuard<Shutoff>) -> Answer {
        let wants = vec![(self.entity.clone(), Want::On)];
        let answer = self.zone.connection.set(wants).await.pop();
        let answer = answer.unwrap_or(Answer::NotSent(None));
        shutoff.known = match answer {
            Answer::Confirmed => Known::Opened,
            Answer::Taken | Answer::Unanswered => Known::MayOpen,
            Answer::NotSent(_) => return answer,
        };
        // Also when it is not confirmed: the zone may be open.
        shutoff.supersede();
        let generation = shutoff.generation;
        shutoff.timer = Some(tokio::spawn(self.finish(generation)));
        answer
    }

    /// Close the zone when its run is over.
    async fn finish(self, generation: u64) {
        tokio::time::sleep(Duration::from_secs(u64::from(self.seconds))).await;
        let zone = self.zone;
        let (controller, slug) = (&zone.controller, &zone.slug);
        loop {
            // Held until the node has answered, so no new run gets between the
            // check and the command.
            let mut latest = zone.turn.lock().await;
            if latest.generation != generation {
                return;
            }
            match zone.close(&mut latest).await {
                Ok(()) => {
                    debug!(%controller, zone = %slug, "esphome shutoff timer: the node says off");
                    return;
                }
                Err(error) if is_not_sent(&error) => warn!(
                    %controller, zone = %slug,
                    "esphome shutoff timer: no connection; the zone is closed when the node is back"
                ),
                // An off that went out is not repeated here. The deadline
                // ledger asks for the next one.
                Err(error) => {
                    warn!(
                        %controller, zone = %slug, %error,
                        "esphome shutoff timer: off is not confirmed; the zone may still be running"
                    );
                    return;
                }
            }
            drop(latest);
            // The controller is gone, or its connection is.
            if Arc::strong_count(&zone.turn) == 1 || !zone.connection.up().await {
                return;
            }
        }
    }
}

#[async_trait]
impl IrrigationController for EsphomeNative {
    fn id(&self) -> &str {
        &self.id
    }

    fn supports(&self) -> ControllerCaps {
        ControllerCaps {
            flow_meter: false,
            rain_sensor: false,
            master_valve: false,
            // Many boards could, but a `sprinkler` component opens one at a time.
            multi_zone_parallel: false,
            history_query: false,
            remote_program_upload: false,
            water_level: false,
            per_zone_stop: true,
            duration_quantum_s: 1,
        }
    }

    fn mapped_zone_slugs(&self) -> Vec<String> {
        self.zones.keys().cloned().collect()
    }

    async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
        let duration_s = duration_s.clamp(1, RUN_SECONDS_MAX);
        let zone = self.zone(slug)?;
        let shutoff = zone.turn().await?;
        let start = Start {
            // Looked up again: the node may have come back with other entities
            // while this waited.
            entity: zone.entity()?,
            zone: zone.clone(),
            seconds: duration_s,
        };
        match tokio::spawn(start.run(shutoff)).await {
            Ok(Answer::Confirmed) => {}
            Ok(Answer::NotSent(cause)) => return Err(not_sent(cause)),
            // Not an answer that says no: the valve may be open.
            Ok(Answer::Taken) => {
                return Err(ControllerError::transport(unconfirmed(&zone.station)))
            }
            Ok(Answer::Unanswered) | Err(_) => return Err(unanswered(&zone.station)),
        }
        Ok(RunHandle {
            controller_id: self.id.clone(),
            zone_slug: slug.to_string(),
            started_epoch: chrono::Utc::now().timestamp(),
            planned_duration_s: duration_s,
            provider_ref: Some(zone.station.clone()),
        })
    }

    async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
        let zone = self.zone(slug)?;
        let mut shutoff = zone.turn().await?;
        zone.close(&mut shutoff).await?;
        // Only once the node says off: until then the timer is needed.
        shutoff.supersede();
        Ok(())
    }

    /// Every mapped zone off, in one go, whatever each of them reads: here the
    /// whole device is meant.
    ///
    /// A zone whose entity the node does not have is passed over: nothing can
    /// open it through this connection, and an error for it would hold the
    /// other zones closed after every start. It counts as failed when this
    /// process has started it, or when no zone is left to close.
    async fn stop_all(&self) -> ControllerResult<()> {
        if self.zones.is_empty() {
            return Ok(());
        }
        let view = self.connection.view();
        if !view.up {
            return Err(not_sent(view.failure));
        }
        let (mut failed, mut passed_over) = (None, None);
        let (mut turns, mut wants) = (Vec::new(), Vec::new());
        // Always in the map's order, so two of these cannot wait for each other.
        for zone in self.zones.values() {
            let turn = zone.turn.lock().await;
            match zone.entity() {
                Ok(entity) => {
                    turns.push((zone, turn));
                    wants.push((entity, Want::Off));
                }
                Err(ControllerError::ZoneUnknown(slug)) => {
                    warn!(controller = %self.id, zone = %slug, "esphome stop_all: the node has no such entity");
                    if matches!(turn.known, Known::Opened | Known::MayOpen) {
                        failed = Some(missing(&zone.station));
                    }
                    passed_over = Some(missing(&zone.station));
                }
                Err(error) => failed = Some(error),
            }
        }
        if wants.is_empty() {
            failed = failed.or(passed_over);
        }
        let answers = self.connection.set(wants).await;
        for ((zone, mut shutoff), answer) in turns.into_iter().zip(answers) {
            match closed(Some(answer), &zone.station) {
                Ok(()) => shutoff.closed(),
                Err(error) => failed = Some(error),
            }
        }
        match failed {
            None => Ok(()),
            Some(error) => {
                warn!(controller = %self.id, %error, "esphome stop_all: a zone is not confirmed off");
                Err(error)
            }
        }
    }

    async fn status(&self) -> ControllerResult<ControllerStatus> {
        let view = self.connected().await?;
        let zone_states = self
            .zones
            .iter()
            .map(|(slug, zone)| {
                let reported = entity_for(&zone.station, &view.entities)
                    .and_then(|entity| view.states.get(&entity.key))
                    .and_then(|state| state.running);
                ZoneRuntimeStatus {
                    slug: slug.clone(),
                    running: reported.unwrap_or(false),
                    remaining_s: None,
                    last_run_epoch: None,
                    running_known: reported.is_some(),
                }
            })
            .collect();
        Ok(ControllerStatus {
            reachable: true,
            master_enabled: None,
            water_level_pct: None,
            rain_sensor_tripped: None,
            current_program: None,
            zone_states,
            flow_gpm: None,
            flow_connected: false,
            firmware: view.version.clone(),
            observed_epoch: None,
        })
    }

    /// Asks the node instead of believing the last report: a connection that
    /// has just died still looks open for a moment.
    async fn status_fresh(&self) -> ControllerResult<ControllerStatus> {
        let view = self.connected().await?;
        let asked: Vec<_> = self
            .zones
            .values()
            .filter_map(|zone| entity_for(&zone.station, &view.entities))
            .map(|entity| (entity.clone(), Want::Report))
            .collect();
        for answer in self.connection.set(asked).await {
            match answer {
                Answer::Confirmed => {}
                Answer::NotSent(cause) => return Err(not_sent(cause)),
                Answer::Taken | Answer::Unanswered => {
                    return Err(ControllerError::transport(Failure::new(
                        FailureCode::Timeout,
                        "ESPHome status",
                    )))
                }
            }
        }
        self.status().await
    }

    /// The switches the node itself has no state for: a `template` one that
    /// neither is optimistic nor has a lambda.
    async fn unread_valves(&self, _: &ControllerStatus) -> Vec<(String, ValveUnread)> {
        let view = self.connection.view();
        let has_none = |zone: &&Zone| {
            let entity = entity_for(&zone.station, &view.entities);
            let state = entity.and_then(|entity| view.states.get(&entity.key));
            state.is_some_and(|state| state.running.is_none())
        };
        let unread = self.zones.values().filter(has_none);
        unread
            .map(|zone| (zone.slug.clone(), ValveUnread::NotReported))
            .collect()
    }

    async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
        Ok(Vec::new())
    }

    async fn discover_zones(&self) -> ControllerResult<Vec<DiscoveredZone>> {
        Ok(discovered(&self.connected().await?.entities))
    }
}

#[cfg(test)]
pub(crate) mod tests;
