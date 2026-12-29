// Push dispatcher. A small mpsc channel + background task that drains
// PushEvents emitted by the HA refresher and fans them out to all
// currently-subscribed browsers via Web Push (VAPID-signed).
//
// Failure mode: the push service answers 410 Gone (or 404) when a
// subscription has been revoked by the browser. We delete those rows
// immediately so the subscription list stays clean; other transient
// errors are logged and the row is preserved for the next attempt.
//
// The key that signs them (VAPID) is looked up at delivery: one named in the
// settings, else one named in the environment, else the installation's own,
// which it makes the first time somebody asks for its public half
// (`vapid_public_key`). Without a key browser delivery is unavailable; the
// shared channels still work.

use crate::config::schema::{Notifications, WebPushConfig};
use crate::failure::{Failure, FailureCode};
use crate::notification_preferences::EventKind;
use crate::notifications::Fanout;
use crate::ports::notification_sink::NotificationEvent;
use crate::push::message;
use crate::push::store::{self, StoredSubscription};
use crate::tasks::{Heartbeat, Tasks};
use anyhow::Result;
use chrono::Timelike;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};
use tokio::task::{Id, JoinError, JoinSet};

#[derive(Debug, Clone)]
pub enum PushEvent {
    /// A zone just transitioned from idle to running. `name` is the
    /// human-friendly zone name (e.g. "Back yard"); `slug` matches the
    /// snapshot.
    ZoneStarted {
        name: String,
        slug: String,
        stop: Option<crate::controllers::notification_runs::NotificationRun>,
    },
    /// A zone just transitioned from running to idle. `duration_min` is
    /// the run length in minutes (rounded).
    ZoneStopped {
        name: String,
        slug: String,
        duration_min: u32,
    },
    /// Optional outlook admitted once per local day at the configured time.
    /// The delivery claim survives restarts. `verdict` is the current outlook.
    DailyVerdict { verdict: String, reason: String },
    /// A durable, once-per-local-day outlook for exactly one device.
    DeviceOutlook {
        endpoint: String,
        date_local: String,
        reason: String,
    },
    /// Measured weather crossing a threshold; never an official warning.
    Weather { kind: EventKind, body: String },
    /// A configured soil probe stopped producing valid readings (see
    /// the refresher's probe-fault detection). Sent once per probe per
    /// process lifetime. `since_epoch` is the last valid reading; None
    /// when the channel never produced one.
    SoilProbeFault {
        zone_name: String,
        zone_slug: String,
        since_epoch: Option<i64>,
    },
    /// A zone's soil probe was QUARANTINED: it reported a wild outlier vs
    /// its siblings (or went offline) so the engine inferred this zone's
    /// soil from the trustworthy neighbors instead of trusting the probe.
    /// Distinct from `SoilProbeFault` (which is a probe that stopped
    /// producing readings entirely): here the probe IS producing values,
    /// they're just untrustworthy. Sent once per zone per quarantine
    /// episode (see the refresher's edge-latch). `raw_pct` is the suspect
    /// reading the probe reported; `None` when the zone was offline-inferred.
    /// `yard_pct` is the trustworthy sibling median the engine used instead.
    SoilProbeSuspect {
        zone_name: String,
        zone_slug: String,
        raw_pct: Option<f64>,
        yard_pct: f64,
    },
    /// The weekly tuning report generated with at least one actionable
    /// recommendation. Emitted by scheduler::tuning_report at most once
    /// per 7 local days (persisted dedupe, M0014). Deep-links to the
    /// zones view where the recommendations and their Apply live; the
    /// service worker supports no action buttons, so the notification
    /// itself is link-only.
    TuningReportReady { recommendation_count: usize },
    /// A zone's per-run limit was raised past the 60 minute default by a
    /// config write (settings editor save or tuning Apply, both behind
    /// the UI confirmation). Informational safety notice: every
    /// subscribed device learns the line was crossed; nothing persists
    /// here (the config snapshot trail is the audit). Emitted by
    /// runtime::apply_runtime_config AFTER a successful save only.
    RunCapRaised {
        zone_name: String,
        zone_slug: String,
        minutes: u32,
    },
    /// A Home Assistant deployment planned a run for zones whose weekly
    /// target is inferred from the name rather than set. Sent once per
    /// process, the first tick that plans one: those installs dispatched
    /// nothing before 0.7.22, and an owner who never opens the UI has no
    /// other way to hear that the valves are about to open.
    InferredTargetsPlanned { zones: Vec<String> },
    /// A valve command was refused or failed at the controller.
    DispatchFailed {
        zone_name: String,
        zone_slug: String,
        controller_id: String,
        error: String,
    },
    /// A controller could not be reached when it was needed.
    ControllerOffline {
        controller_id: String,
        error: String,
    },
    /// A valve is past its shutoff deadline and LocalSky could not
    /// confirm it closed. The most dangerous state the product has.
    ValveUnclosed {
        zone_name: String,
        zone_slug: String,
        controller_id: String,
        overdue_s: i64,
    },
    /// The task that closes a valve past its shutoff deadline has done no
    /// round for `silent_s`, so a valve left open would stay open.
    ValveCheckStopped { silent_s: u64 },
    /// The flow meter reads water moving while no zone is commanded on.
    /// `units` are the household's, for the sentence.
    FlowWithoutCommand {
        gpm: f64,
        units: crate::model::Units,
    },
    /// A configured weather source has stopped reporting.
    SourceOffline { source_id: String, silent_s: i64 },
}

#[derive(Clone, Serialize)]
struct PushPayload {
    title: String,
    body: String,
    /// Notification grouping tag, same tag replaces previous notification
    /// instead of stacking.
    tag: String,
    /// URL the notification opens when tapped. Defaults to /irrigation.
    url: String,
}

fn allowed_for_device(
    ev: &PushEvent,
    sub: &StoredSubscription,
    now: chrono::DateTime<chrono::FixedOffset>,
) -> bool {
    let minute = now.hour() * 60 + now.minute();
    let kind = match ev {
        PushEvent::ZoneStarted { .. } => EventKind::WateringStarted,
        PushEvent::ZoneStopped { .. } => EventKind::WateringFinished,
        PushEvent::DispatchFailed { .. } | PushEvent::ControllerOffline { .. } => {
            EventKind::WateringProblem
        }
        PushEvent::ValveUnclosed { .. }
        | PushEvent::ValveCheckStopped { .. }
        | PushEvent::FlowWithoutCommand { .. } => EventKind::UrgentEquipment,
        PushEvent::SoilProbeFault { .. } | PushEvent::SoilProbeSuspect { .. } => {
            EventKind::SoilSensor
        }
        PushEvent::SourceOffline { .. } => EventKind::WeatherSource,
        PushEvent::TuningReportReady { .. } => EventKind::Tuning,
        PushEvent::RunCapRaised { .. } | PushEvent::InferredTargetsPlanned { .. } => {
            EventKind::Configuration
        }
        PushEvent::Weather { kind, .. } => *kind,
        PushEvent::DailyVerdict { .. } => return false,
        PushEvent::DeviceOutlook {
            endpoint,
            date_local,
            ..
        } => {
            return endpoint == &sub.endpoint
                && date_local == &now.format("%Y-%m-%d").to_string()
                && sub.preferences.outlook_due(minute)
        }
    };
    sub.preferences.allows(kind, minute)
}

/// How long the push service keeps a message for a phone that is off or
/// asleep, and how much that phone's battery it is worth (RFC 8030, `TTL` and
/// `Urgency`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Class {
    /// The safety of a valve, or a controller that does not do as it is told.
    Urgent,
    /// News that is old after an hour.
    Timely,
    /// What is still true a day later.
    Standing,
    /// The test message from Settings. Somebody is waiting for it.
    Test,
}

impl Class {
    /// Every kind of message is named here, with no arm for the rest: a new
    /// kind does not compile until it has been given its class.
    #[deny(clippy::wildcard_enum_match_arm)]
    fn of(event: &PushEvent) -> Self {
        match event {
            PushEvent::ValveUnclosed { .. }
            | PushEvent::ValveCheckStopped { .. }
            | PushEvent::FlowWithoutCommand { .. }
            | PushEvent::DispatchFailed { .. }
            | PushEvent::ControllerOffline { .. } => Self::Urgent,
            PushEvent::ZoneStarted { .. }
            | PushEvent::ZoneStopped { .. }
            | PushEvent::Weather { .. }
            | PushEvent::DeviceOutlook { .. }
            | PushEvent::DailyVerdict { .. } => Self::Timely,
            PushEvent::SourceOffline { .. }
            | PushEvent::SoilProbeFault { .. }
            | PushEvent::SoilProbeSuspect { .. }
            | PushEvent::TuningReportReady { .. }
            | PushEvent::RunCapRaised { .. }
            | PushEvent::InferredTargetsPlanned { .. } => Self::Standing,
        }
    }

    /// `TTL`, in seconds, and `Urgency`.
    fn headers(self) -> (&'static str, &'static str) {
        match self {
            Self::Urgent => ("86400", "high"),
            Self::Timely => ("3600", "normal"),
            Self::Standing => ("86400", "normal"),
            Self::Test => ("60", "high"),
        }
    }
}

#[derive(Clone)]
pub struct PushDispatcher {
    sender: mpsc::Sender<PushEvent>,
}

impl PushDispatcher {
    /// A dispatcher whose events land in the returned receiver instead of
    /// a browser, for tests that need to see what was pushed.
    #[cfg(test)]
    pub fn capturing() -> (Self, mpsc::Receiver<PushEvent>) {
        let (sender, rx) = mpsc::channel(64);
        (Self { sender }, rx)
    }

    /// Best-effort emit. Drops the event if the channel is full or
    /// closed (push is fire-and-forget). Cheap; safe to call from the
    /// HA refresher's hot loop.
    pub fn emit(&self, ev: PushEvent) {
        self.try_emit(ev);
    }

    /// `emit` for an event that must not be lost: false when it was dropped.
    pub fn try_emit(&self, ev: PushEvent) -> bool {
        let sent = self.sender.try_send(ev);
        if let Err(e) = &sent {
            tracing::debug!("push channel full or closed, dropping event: {e}");
        }
        sent.is_ok()
    }
}

/// How many events may wait for the dispatcher, and how many messages for one
/// device or for the shared channels. What comes on top of that is dropped.
const QUEUE: usize = 64;

/// How many devices are sent to at the same moment.
const AT_ONCE: usize = 8;

/// Spawn the background dispatcher task. Returns a sender handle the
/// HA refresher captures and emits into.
pub fn spawn_dispatcher(tasks: &Tasks, conn: Option<Arc<Mutex<Connection>>>) -> PushDispatcher {
    start_dispatcher(tasks, conn, sinks_config, VapidConfig::current)
}

/// `settings` and `key` are read at delivery, so that a saved ntfy topic, Slack
/// webhook or key takes effect without a restart. Events are rare; the reads
/// are cheap.
fn start_dispatcher(
    tasks: &Tasks,
    conn: Option<Arc<Mutex<Connection>>>,
    settings: impl Fn() -> Notifications + Clone + Send + Sync + 'static,
    key: impl Fn() -> Option<VapidConfig> + Clone + Send + Sync + 'static,
) -> PushDispatcher {
    let (sender, events) = mpsc::channel(QUEUE);
    // Shared by every start of the task: what was sent meanwhile and what waits
    // for a device is delivered.
    let kept = Arc::new(Mutex::new((events, Outbox::default())));
    let own = (kept, conn, settings, key, shared_channels(tasks));
    tasks.supervise_events("notifications", own, |beat, own| async move {
        let (kept, conn, settings, key, shared) = own;
        let mut kept = kept.lock().await;
        let (events, outbox) = &mut *kept;
        dispatch(&beat, events, outbox, conn, settings, key, shared).await;
    });
    PushDispatcher { sender }
}

/// Hand every event to the channels and devices it is for. Nobody waits here
/// for an answer, so no silent service holds up a later event. Ends when nobody
/// is left who could send an event, once the last message is sent.
async fn dispatch(
    beat: &Heartbeat,
    events: &mut mpsc::Receiver<PushEvent>,
    outbox: &mut Outbox,
    conn: Option<Arc<Mutex<Connection>>>,
    settings: impl Fn() -> Notifications + Send + Sync,
    key: impl Fn() -> Option<VapidConfig> + Send + Sync,
    shared: mpsc::Sender<(Fanout, NotificationEvent)>,
) {
    enum Step {
        Event(PushEvent),
        Sent(std::result::Result<(Id, ()), JoinError>),
        Over,
    }
    // Built once, so that messages to one service share its connection.
    let client = push_client(crate::net::extra_ca::current(), SEND_TIMEOUT);
    loop {
        let step = beat
            .while_waiting(async {
                tokio::select! {
                    Some(ev) = events.recv() => Step::Event(ev),
                    Some(task) = outbox.sending.join_next_with_id() => Step::Sent(task),
                    else => Step::Over,
                }
            })
            .await;
        match step {
            Step::Event(ev) => {
                let made = receive(ev, conn.as_ref(), &settings, &key, &shared).await;
                if let Some((message, subs)) = made {
                    outbox.add(message, subs);
                }
            }
            Step::Sent(task) => outbox.ended(task),
            Step::Over => break,
        }
        if let Some(conn) = &conn {
            outbox.start(&client, conn);
        }
    }
    tracing::warn!("push: dispatcher channel closed");
}

/// Give the shared channels the event, and make the message for the devices,
/// with the list of them. None when no device is to hear of it.
async fn receive(
    ev: PushEvent,
    conn: Option<&Arc<Mutex<Connection>>>,
    settings: &(impl Fn() -> Notifications + Send + Sync),
    key: &(impl Fn() -> Option<VapidConfig> + Send + Sync),
    shared: &mpsc::Sender<(Fanout, NotificationEvent)>,
) -> Option<(Message, Vec<StoredSubscription>)> {
    let preferences = settings();
    let outlook = matches!(ev, PushEvent::DailyVerdict { .. });
    // Recheck at delivery: disabling summaries or leaving the scheduled
    // window also suppresses anything in the queue.
    if outlook {
        let now = crate::timeutil::now_local();
        let minute = now.hour() * 60 + now.minute();
        if !preferences.daily_outlook.due_at(minute) {
            return None;
        }
    }
    let now = chrono::Utc::now().timestamp();
    if let Some(sink_event) = crate::notifications::from_push_event(&ev, now) {
        let fanout = Fanout::from_config(&preferences);
        if !fanout.is_empty() && shared.try_send((fanout, sink_event)).is_err() {
            tracing::warn!("push: ntfy or Slack is too far behind; dropping event");
        }
    }
    let Some(conn) = conn else {
        tracing::debug!("push: history db not configured; dropping event");
        return None;
    };
    if !preferences.web_push_enabled || outlook {
        return None;
    }
    let cfg = key()?;
    match store::list_all(conn.clone()).await {
        Ok(subs) => Some((Message::new(ev, cfg), subs)),
        Err(e) => {
            tracing::warn!("push: list subscriptions failed: {e}");
            None
        }
    }
}

/// ntfy and Slack get their messages from a task of their own, one after
/// another, so that they and the devices do not wait for each other.
fn shared_channels(tasks: &Tasks) -> mpsc::Sender<(Fanout, NotificationEvent)> {
    let (sender, messages) = mpsc::channel::<(Fanout, NotificationEvent)>(QUEUE);
    // A panic costs the message it came with, not the ones behind it.
    let own = Arc::new(Mutex::new(messages));
    tasks.supervise_events("shared_notifications", own, |beat, own| async move {
        let mut messages = own.lock().await;
        while let Some((fanout, event)) = beat.while_waiting(messages.recv()).await {
            fanout.deliver(&event).await;
        }
    });
    sender
}

/// One event as the devices get it, and the key it goes out with.
struct Message {
    event: PushEvent,
    cfg: VapidConfig,
    tag: String,
    body: String,
}

impl Message {
    fn new(event: PushEvent, cfg: VapidConfig) -> Self {
        let payload = render_payload(&event);
        let mut message = serde_json::to_value(&payload).expect("serializable push payload");
        if let PushEvent::ZoneStarted {
            stop: Some(stop), ..
        } = &event
        {
            message["stop"] = serde_json::json!(stop);
        }
        Self {
            body: message.to_string(),
            tag: payload.tag,
            event,
            cfg,
        }
    }
}

/// The messages on their way to devices. Several devices are sent to side by
/// side. One device gets its messages one at a time and in order, so that
/// "started" never arrives after "done", and a device whose push service is
/// silent keeps only its own messages waiting.
#[derive(Default)]
struct Outbox {
    /// Each for one device, the oldest first.
    waiting: VecDeque<(Arc<Message>, StoredSubscription)>,
    sending: JoinSet<()>,
    /// The endpoint each task of `sending` sends to.
    busy: HashMap<Id, String>,
}

impl Outbox {
    fn add(&mut self, message: Message, subs: Vec<StoredSubscription>) {
        let message = Arc::new(message);
        for sub in subs {
            let ahead = self.waiting.iter();
            if ahead.filter(|(_, to)| to.endpoint == sub.endpoint).count() >= QUEUE {
                tracing::warn!(
                    "push: {} is too far behind; dropping {}",
                    mask_endpoint(&sub.endpoint),
                    message.tag
                );
                continue;
            }
            self.waiting.push_back((message.clone(), sub));
        }
    }

    /// Send what can go now: the oldest message of every device that is not
    /// being sent to, as far as there is room.
    fn start(&mut self, client: &reqwest::Client, conn: &Arc<Mutex<Connection>>) {
        while self.sending.len() < AT_ONCE {
            let next = self
                .waiting
                .iter()
                .position(|(_, sub)| !self.busy.values().any(|to| *to == sub.endpoint));
            let Some((message, sub)) = next.and_then(|at| self.waiting.remove(at)) else {
                return;
            };
            // Evaluate just before each send, including the date and
            // summary window, so queued work cannot escape quiet hours.
            if !allowed_for_device(&message.event, &sub, crate::timeutil::now_local()) {
                continue;
            }
            let endpoint = sub.endpoint.clone();
            let (client, conn) = (client.clone(), conn.clone());
            let task = self
                .sending
                .spawn(async move { deliver(&client, &conn, sub, &message).await });
            self.busy.insert(task.id(), endpoint);
        }
    }

    /// The device of a task that has ended can have its next message, also
    /// when the task panicked.
    fn ended(&mut self, task: std::result::Result<(Id, ()), JoinError>) {
        let id = match &task {
            Ok((id, ())) => *id,
            Err(e) => e.id(),
        };
        let endpoint = self.busy.remove(&id).unwrap_or_default();
        if task.is_err() {
            tracing::error!("push: sending to {} panicked", mask_endpoint(&endpoint));
        }
    }
}

/// Send one device a message and act on the answer: a device its push service
/// no longer knows is forgotten, every other one stays for the next event.
async fn deliver(
    client: &reqwest::Client,
    conn: &Arc<Mutex<Connection>>,
    sub: StoredSubscription,
    message: &Message,
) {
    let Message {
        event,
        cfg,
        tag,
        body,
    } = message;
    match send_one(client, cfg, &sub, Class::of(event), body.as_bytes()).await {
        Ok(()) => {
            tracing::debug!("push: sent {tag} -> {}", mask_endpoint(&sub.endpoint));
        }
        Err(SendErr::Gone) | Err(SendErr::NotFound) => {
            tracing::info!(
                "push: pruning revoked endpoint {}",
                mask_endpoint(&sub.endpoint)
            );
            let _ = store::delete_endpoint(conn.clone(), sub.endpoint).await;
        }
        Err(SendErr::Failed { why, .. }) => {
            tracing::warn!(
                "push: send to {} failed: {why}",
                mask_endpoint(&sub.endpoint)
            );
        }
    }
}

/// The notifications block of the on-disk config, the same way the VAPID
/// keypair is read: the dispatcher is spawned before the boot config is
/// loaded and a saved change should apply without a restart.
pub(crate) fn sinks_config() -> Notifications {
    let config_path =
        std::env::var("CONFIG_PATH").unwrap_or_else(|_| "/data/localsky.toml".to_string());
    crate::config::loader::load_from_path(std::path::Path::new(&config_path))
        .map(|c| c.notifications)
        .unwrap_or_default()
}

fn render_payload(ev: &PushEvent) -> PushPayload {
    match ev {
        PushEvent::DeviceOutlook { reason, .. } => PushPayload {
            title: "Today's watering outlook".into(), body: reason.clone(),
            tag: "daily-verdict".into(), url: "/irrigation".into(),
        },
        PushEvent::Weather { kind, body } => PushPayload {
            title: kind.label().into(), body: body.clone(),
            tag: format!("weather-{kind:?}"), url: "/".into(),
        },
        PushEvent::DispatchFailed {
            zone_name,
            zone_slug,
            controller_id,
            error,
        } => PushPayload {
            title: format!("{zone_name} did not start"),
            body: format!("{controller_id} refused the command: {error}. Nothing watered."),
            tag: format!("dispatch-{zone_slug}"),
            url: format!("/zones/{zone_slug}"),
        },
        PushEvent::ControllerOffline {
            controller_id,
            error,
        } => PushPayload {
            title: format!("{controller_id} is not answering"),
            body: format!("{error}. Watering that needs this source cannot start until it responds."),
            tag: format!("controller-{controller_id}"),
            url: "/settings/devices".to_string(),
        },
        PushEvent::ValveUnclosed {
            zone_name,
            zone_slug,
            controller_id,
            overdue_s,
        } => PushPayload {
            title: format!("{zone_name} may still be open"),
            body: format!(
                "Its shutoff was due {} min ago and {controller_id} has not confirmed closing it. LocalSky keeps retrying; check the valve.",
                (overdue_s / 60).max(1)
            ),
            tag: format!("unclosed-{zone_slug}"),
            url: format!("/zones/{zone_slug}"),
        },
        PushEvent::ValveCheckStopped { silent_s } => PushPayload {
            title: "LocalSky stopped checking that valves close".to_string(),
            body: crate::notifications::valve_check_stopped(*silent_s),
            tag: "valve-check".to_string(),
            url: "/irrigation".to_string(),
        },
        PushEvent::SourceOffline { source_id, silent_s } => PushPayload {
            title: format!("{source_id} went quiet"),
            body: format!(
                "No observations for {} min. The engine falls back to the next source in priority until it returns.",
                silent_s / 60
            ),
            tag: format!("source-{source_id}"),
            url: "/settings/devices".to_string(),
        },
        PushEvent::FlowWithoutCommand { gpm, units } => PushPayload {
            title: "Water is flowing with nothing running".to_string(),
            body: crate::notifications::flow_without_command(*gpm, *units),
            tag: "flow-without-command".to_string(),
            url: "/".to_string(),
        },
        PushEvent::ZoneStarted { name, slug, .. } => PushPayload {
            title: format!("{name} started"),
            body: "Watering in progress.".to_string(),
            tag: format!("zone-{slug}"),
            url: "/irrigation".to_string(),
        },
        PushEvent::ZoneStopped {
            name,
            slug,
            duration_min,
        } => PushPayload {
            title: format!("{name} done"),
            body: crate::notifications::ran_for(*duration_min),
            tag: format!("zone-{slug}"),
            url: format!("/zones/{slug}"),
        },
        PushEvent::DailyVerdict { reason, .. } => {
            let title = "Today's watering outlook".to_string();
            let body = if reason.is_empty() {
                "See today's zone plans in LocalSky.".to_string()
            } else {
                reason.clone()
            };
            PushPayload {
                title,
                body,
                tag: "daily-verdict".to_string(),
                url: "/irrigation".to_string(),
            }
        }
        PushEvent::SoilProbeFault {
            zone_name,
            zone_slug,
            since_epoch,
        } => {
            // #3 (TZ correctness): render the "since {date}" in the deployment's
            // CONFIGURED timezone, not chrono::Local (the container TZ, which may
            // be UTC and roll the calendar date over wrong). The configured-TZ
            // offset is read from timeutil (process-wide, set at boot from
            // cfg.deployment.timezone); applied to the epoch it gives the right
            // wall-clock calendar day. This row is date-only (no clock time), so
            // the offset for "now" is correct for the displayed date.
            let tz_offset = *crate::timeutil::now_local().offset();
            let body = match since_epoch
                .and_then(|e| chrono::DateTime::from_timestamp(e, 0))
                .map(|dt| dt.with_timezone(&tz_offset))
            {
                Some(dt) => format!(
                    "A soil probe in {zone_name} has reported no valid reading since {}. Check Sensors. Watering is held if no usable probes remain.",
                    dt.format("%b %-d")
                ),
                None => format!(
                    "A soil probe in {zone_name} has never reported a valid reading. Check Sensors. Watering is held if no usable probes remain."
                ),
            };
            PushPayload {
                title: "Soil probe offline".to_string(),
                body,
                tag: format!("probe-fault-{zone_slug}"),
                url: "/sensors".to_string(),
            }
        }
        PushEvent::SoilProbeSuspect {
            zone_name,
            zone_slug,
            raw_pct,
            yard_pct,
        } => {
            let body = match raw_pct {
                Some(raw) => format!(
                    "{zone_name} reads {raw:.0}% vs the yard's {yard_pct:.0}% - watering decided from neighbors. Check the probe."
                ),
                None => format!(
                    "{zone_name}'s probe is offline; watering decided from the yard's {yard_pct:.0}% neighbors. Check the probe."
                ),
            };
            PushPayload {
                title: "Soil probe suspect".to_string(),
                body,
                tag: format!("probe-suspect-{zone_slug}"),
                url: "/sensors".to_string(),
            }
        }
        PushEvent::TuningReportReady {
            recommendation_count,
        } => {
            let body = if *recommendation_count == 1 {
                "1 zone has a tuning suggestion this week. Open it to review and apply.".to_string()
            } else {
                format!(
                    "{recommendation_count} zones have tuning suggestions this week. Open them \
                     to review and apply."
                )
            };
            PushPayload {
                title: "Tuning report ready".to_string(),
                body,
                tag: "tuning-report".to_string(),
                url: "/zones".to_string(),
            }
        }
        PushEvent::RunCapRaised {
            zone_name,
            zone_slug,
            minutes,
        } => PushPayload {
            title: format!("{zone_name} run limit raised to {minutes} minutes"),
            body: format!(
                "A single watering can now run up to {minutes} minutes. Cycle and soak \
                 still splits long runs to limit runoff."
            ),
            // One tag per zone: a repeat raise replaces the previous
            // notification instead of stacking.
            tag: format!("cap-raised-{zone_slug}"),
            url: format!("/zones/{zone_slug}"),
        },
        PushEvent::InferredTargetsPlanned { zones } => {
            let n = zones.len();
            let title = if n == 1 {
                "1 zone waters on an inferred target".to_string()
            } else {
                format!("{n} zones water on inferred targets")
            };
            PushPayload {
                title,
                body: format!(
                    "{}: the weekly target comes from the zone name because none is set. Set \
                     Weekly target and Sessions per week under Settings, then Zones.",
                    zones.join(", ")
                ),
                tag: "inferred-targets".to_string(),
                url: "/settings/zones".to_string(),
            }
        }
    }
}

/// What a push names in a failure, as the ntfy and Slack channels do.
pub(crate) const OPERATION: &str = "Web Push delivery";

#[derive(Debug)]
pub(crate) enum SendErr {
    Gone,
    NotFound,
    Failed {
        /// What happened, for whoever is waiting for the result.
        failure: Box<Failure>,
        /// The same in the client's own words, for the log.
        why: String,
    },
}

impl SendErr {
    /// The message could not be made, so nothing left this server.
    fn unsent(why: String) -> Self {
        let failure = Box::new(Failure::new(FailureCode::Request, OPERATION));
        Self::Failed { failure, why }
    }
}

/// How long a push service may take for one message. The next one for the same
/// device waits for it.
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// The app's HTTP client as a push takes it: the push service is a third
/// party, so it gets the product name, not the per-install identity the
/// weather services ask for.
fn push_client(extra: &crate::net::extra_ca::ExtraCa, timeout: Duration) -> reqwest::Client {
    crate::net::client_without_redirects(extra, timeout, "LocalSky")
}

async fn send_one(
    client: &reqwest::Client,
    cfg: &VapidConfig,
    sub: &StoredSubscription,
    class: Class,
    body: &[u8],
) -> Result<(), SendErr> {
    let service =
        reqwest::Url::parse(&sub.endpoint).map_err(|e| SendErr::unsent(format!("address: {e}")))?;
    let now = chrono::Utc::now().timestamp();
    let authorization = message::authorization(&cfg.key, &service, &cfg.subject, now)
        .map_err(|e| SendErr::unsent(format!("sign: {e}")))?;
    let sealed = message::seal(&sub.p256dh, &sub.auth, body)
        .map_err(|e| SendErr::unsent(format!("seal: {e}")))?;

    let failed = |failure: Failure| SendErr::Failed {
        why: failure.to_string(),
        failure: Box::new(failure),
    };
    let (ttl, urgency) = class.headers();
    let response = client
        .post(service)
        .header("TTL", ttl)
        .header("Urgency", urgency)
        .header("Content-Encoding", "aes128gcm")
        .header("Content-Type", "application/octet-stream")
        .header("Authorization", authorization)
        .body(sealed)
        .send()
        .await
        .map_err(|e| failed(crate::net::source_failure::from_reqwest(&e, OPERATION)))?;
    match response.status().as_u16() {
        200..=299 => Ok(()),
        404 => Err(SendErr::NotFound),
        410 => Err(SendErr::Gone),
        status => Err(failed(Failure::http(status, None, OPERATION))),
    }
}

/// Send one device a message now, the way every notification travels, for the
/// person who asked for it in Settings. Neither quiet hours nor the device's
/// choices hold it back.
pub(crate) async fn send_test(sub: &StoredSubscription, timeout: Duration) -> Result<(), SendErr> {
    let cfg = VapidConfig::current().ok_or_else(|| SendErr::unsent("no server key".to_string()))?;
    send_test_from(&cfg, sub, timeout).await
}

async fn send_test_from(
    cfg: &VapidConfig,
    sub: &StoredSubscription,
    timeout: Duration,
) -> Result<(), SendErr> {
    let client = push_client(crate::net::extra_ca::current(), timeout);
    let body = serde_json::to_string(&PushPayload {
        title: "LocalSky test".into(),
        body: "This is a test from LocalSky. Notifications for this device will arrive here."
            .into(),
        tag: "test".into(),
        url: "/settings/notifications".into(),
    })
    .expect("serializable push payload");
    send_one(&client, cfg, sub, Class::Test, body.as_bytes()).await
}

/// The key pair push alerts are signed with. The private file is all there is:
/// the public half is worked out from it at every use, so no copy of it, in the
/// settings, a backup or the environment, can disagree with the key that signs.
#[derive(Clone)]
struct VapidConfig {
    /// The private half, on the curve P-256.
    key: p256::SecretKey,
    /// "mailto:..." or HTTPS URL.
    subject: String,
    /// The public half as a browser takes it (base64url, no padding).
    public_key_b64u: String,
}

/// Why there is no key pair to use.
#[derive(Debug, PartialEq)]
enum NoKey {
    /// Nobody named one and this installation has made none yet.
    NotMade,
    /// One was named, or made, and cannot be used. Making another would cut
    /// off every device that trusts it, so that is left to the owner.
    Unusable,
}

/// Who the push service may turn to, when the owner names nobody (RFC 8292).
const PROJECT_CONTACT: &str = "https://github.com/silenthooligan/localsky";

impl VapidConfig {
    /// The pair whose private half is this file.
    fn read(path: &std::path::Path, contact: &str) -> std::result::Result<Self, String> {
        let private_pem =
            std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let key = message::read_key(&private_pem)
            .map_err(|e| format!("{} is no push key: {e}", path.display()))?;
        Ok(Self {
            public_key_b64u: message::public_half(&key),
            key,
            subject: contact.to_string(),
        })
    }

    /// The pair in use now, if there is one.
    fn current() -> Option<Self> {
        let path = config_path();
        Self::find(settings_key(&path).as_ref(), &environment_key(), &path).ok()
    }

    /// The pair named in the settings, else the one named in the environment,
    /// else the installation's own.
    fn find(
        settings: Option<&WebPushConfig>,
        environment: &WebPushConfig,
        config_path: &std::path::Path,
    ) -> std::result::Result<Self, NoKey> {
        let own = own_key_path(config_path);
        let named = || settings.into_iter().chain([environment]);
        let contact = named()
            .map(|key| key.vapid_subject.trim())
            .find(|contact| !contact.is_empty())
            .unwrap_or(PROJECT_CONTACT);
        let mut unusable = false;
        for key in named() {
            let path = std::path::Path::new(key.vapid_private_path.trim());
            // Until 1.2.5 setup wrote the own key into the settings, and a
            // backup leaves the key itself out. Restored on another server,
            // such settings name a file that was never there.
            if path.as_os_str().is_empty() || (path == own && !own.exists()) {
                continue;
            }
            match Self::read(path, contact) {
                Ok(pair) => return Ok(pair),
                Err(error) => {
                    tracing::warn!(%error, "push: the key named for push alerts cannot be used");
                    unusable = true;
                }
            }
        }
        if unusable {
            return Err(NoKey::Unusable);
        }
        if !own.exists() {
            return Err(NoKey::NotMade);
        }
        Self::read(&own, contact).map_err(|error| {
            tracing::warn!(%error, "push: this installation's key for push alerts cannot be used");
            NoKey::Unusable
        })
    }

    /// The pair in use, made now when there never was one.
    fn find_or_make(
        settings: Option<&WebPushConfig>,
        environment: &WebPushConfig,
        config_path: &std::path::Path,
    ) -> Option<Self> {
        // Two pages that ask at the same moment get the same key.
        static MAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        match Self::find(settings, environment, config_path) {
            Ok(pair) => return Some(pair),
            Err(NoKey::Unusable) => return None,
            Err(NoKey::NotMade) => {}
        }
        match generate_vapid_keypair(&own_key_path(config_path)) {
            Ok(_) => tracing::info!("made the key pair for push alerts"),
            Err(error) => {
                tracing::warn!(%error, "push alerts stay off: no key could be made");
                return None;
            }
        }
        Self::find(settings, environment, config_path).ok()
    }
}

fn config_path() -> std::path::PathBuf {
    std::env::var("CONFIG_PATH")
        .unwrap_or_else(|_| "/data/localsky.toml".to_string())
        .into()
}

/// The key named in the settings (`[notifications.web_push]`).
fn settings_key(config_path: &std::path::Path) -> Option<WebPushConfig> {
    crate::config::loader::load_from_path(config_path)
        .ok()?
        .notifications
        .web_push
}

/// The key named in the environment. The sample Compose file always sets a
/// path, so a key is named only where its public half is given too.
fn environment_key() -> WebPushConfig {
    let var = |name: &str| std::env::var(name).unwrap_or_default().trim().to_string();
    let vapid_public = var("VAPID_PUBLIC_KEY");
    WebPushConfig {
        vapid_private_path: if vapid_public.is_empty() {
            String::new()
        } else {
            var("VAPID_PRIVATE_KEY_PATH")
        },
        vapid_public,
        vapid_subject: var("VAPID_SUBJECT"),
    }
}

/// Where an installation keeps the private key it makes: beside its settings
/// file, on the same volume.
fn own_key_path(config_path: &std::path::Path) -> std::path::PathBuf {
    config_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("/data"))
        .join("keys")
        .join("vapid-private.pem")
}

/// Generate a fresh VAPID keypair, write the PKCS#8 PEM private key to
/// `private_path` (0600, parent dirs created), and return the base64url
/// (URL-safe, no pad) encoding of the RAW uncompressed 65-byte P-256 public
/// point, which is exactly the `applicationServerKey` the browser's
/// PushManager.subscribe() expects.
///
/// Pure RustCrypto (p256 + the rand OsRng already in the ssr tree), so it
/// adds no new dependency and pulls no C crypto backend. ssr-only; never
/// runs in the WASM bundle.
pub fn generate_vapid_keypair(
    private_path: &std::path::Path,
) -> std::result::Result<String, String> {
    use p256::elliptic_curve::Generate;
    use p256::pkcs8::{EncodePrivateKey, LineEnding};
    use p256::SecretKey;

    // try_generate draws directly from OS entropy (p256 getrandom feature);
    // fallible by design, so surface the error instead of unwrapping.
    let secret = SecretKey::try_generate().map_err(|e| format!("generate p256 key: {e}"))?;

    // Private key as PKCS#8 PEM (`-----BEGIN PRIVATE KEY-----`).
    let pem = secret
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|e| format!("encode pkcs8 pem: {e}"))?;

    if let Some(parent) = private_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create key dir: {e}"))?;
    }
    // Written beside its place and moved there whole: half a key would keep
    // push alerts off for good. Nobody else may read it at any moment.
    let half_done = private_path.with_extension("pem.new");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&half_done)
        .and_then(|mut file| {
            std::io::Write::write_all(&mut file, pem.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&half_done, private_path))
        .map_err(|e| format!("write key: {e}"))?;

    Ok(message::public_half(&secret))
}

/// The public key browsers connect with. An installation without a key makes
/// its own here, the first time a page asks. The demo sends nothing and makes
/// none.
pub fn vapid_public_key() -> Option<String> {
    let path = config_path();
    let settings = settings_key(&path);
    let pair = if crate::auth::demo_guard::is_demo() {
        VapidConfig::find(settings.as_ref(), &environment_key(), &path).ok()
    } else {
        VapidConfig::find_or_make(settings.as_ref(), &environment_key(), &path)
    };
    pair.map(|pair| pair.public_key_b64u)
}

pub(crate) fn mask_endpoint(endpoint: &str) -> String {
    // Endpoints contain a unique device-bound id; logging the full URL
    // is a privacy footgun. Show only the host for debug.
    if let Some(rest) = endpoint.strip_prefix("https://") {
        if let Some(host) = rest.split('/').next() {
            return format!("https://{host}/...");
        }
    }
    endpoint.chars().take(40).collect::<String>() + "..."
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    /// A browser as its push service knows it: a key pair and a secret.
    struct Browser {
        key: p256::SecretKey,
        auth: [u8; 16],
    }

    impl Browser {
        fn new() -> Self {
            use p256::elliptic_curve::Generate;
            Self {
                key: p256::SecretKey::generate(),
                auth: Generate::generate(),
            }
        }

        fn at(&self, endpoint: String) -> StoredSubscription {
            use p256::elliptic_curve::sec1::ToSec1Point;
            let public = self.key.public_key().to_sec1_point(false);
            let text =
                |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
            StoredSubscription {
                endpoint,
                p256dh: text(public.as_bytes()),
                auth: text(&self.auth),
                preferences: Default::default(),
            }
        }

        /// Open a message the way a browser does (RFC 8291 and RFC 8188),
        /// written out here and not borrowed from the sender.
        fn open(&self, sealed: &[u8]) -> Vec<u8> {
            use aes_gcm::aead::{Aead, KeyInit};
            use p256::elliptic_curve::sec1::ToSec1Point;
            fn hkdf(salt: &[u8], secret: &[u8], info: &[u8]) -> Vec<u8> {
                use hmac::digest::{KeyInit, Mac};
                let mac = |key: &[u8], text: &[u8]| {
                    hmac::Hmac::<sha2::Sha256>::new_from_slice(key)
                        .unwrap()
                        .chain_update(text)
                        .finalize()
                        .into_bytes()
                        .to_vec()
                };
                mac(&mac(salt, secret), &[info, &[1]].concat())
            }
            let (salt, rest) = sealed.split_at(16);
            assert_eq!(rest[..5], [0, 0, 16, 0, 65], "4096 byte records, one key");
            let (sender, record) = rest[5..].split_at(65);
            let shared = self
                .key
                .diffie_hellman(&p256::PublicKey::from_sec1_bytes(sender).unwrap());
            let own = self.key.public_key().to_sec1_point(false);
            let secret = hkdf(
                &self.auth,
                shared.raw_secret_bytes(),
                &[&b"WebPush: info\0"[..], own.as_bytes(), sender].concat(),
            );
            let key = hkdf(salt, &secret, b"Content-Encoding: aes128gcm\0");
            let nonce = hkdf(salt, &secret, b"Content-Encoding: nonce\0");
            let nonce: [u8; 12] = nonce[..12].try_into().unwrap();
            let mut message = aes_gcm::Aes128Gcm::new_from_slice(&key[..16])
                .unwrap()
                .decrypt(&nonce.into(), record)
                .expect("sealed for this browser");
            assert_eq!(message.len() % 128, 0, "the length does not tell the text");
            while message.pop_if(|last| *last == 0).is_some() {}
            assert_eq!(message.pop(), Some(2), "the last record");
            message
        }
    }

    fn signing(home: &Installation) -> VapidConfig {
        generate_vapid_keypair(&home.own()).unwrap();
        VapidConfig::read(&home.own(), "mailto:owner@example.com").unwrap()
    }

    /// What the push service of a browser is handed: a message only that
    /// browser can open, and a token signed for that service.
    #[tokio::test]
    async fn a_push_is_sealed_for_its_browser_and_signed_for_its_service() {
        use p256::ecdsa::{signature::Verifier, Signature, VerifyingKey};
        let service = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(201))
            .mount(&service)
            .await;
        let home = Installation::new("sealed");
        let cfg = signing(&home);
        let browser = Browser::new();
        let sub = browser.at(format!("{}/send/device-id", service.uri()));
        let client = push_client(&Default::default(), SEND_TIMEOUT);

        // Its padding takes a whole block for a text that fills one.
        for text in ["{\"title\":\"Back Yard started\"}", &"x".repeat(128)] {
            send_one(&client, &cfg, &sub, Class::Urgent, text.as_bytes())
                .await
                .expect("the service took it");
            let sent = service.received_requests().await.unwrap().pop().unwrap();
            assert_eq!(sent.method.as_str(), "POST");
            assert_eq!(sent.url.path(), "/send/device-id");
            let header = |name: &str| sent.headers[name].to_str().unwrap();
            assert_eq!(header("ttl"), "86400");
            assert_eq!(header("urgency"), "high");
            assert_eq!(header("content-encoding"), "aes128gcm");
            assert_eq!(header("content-type"), "application/octet-stream");
            assert_eq!(header("content-length"), sent.body.len().to_string());
            assert_eq!(header("user-agent"), "LocalSky");
            assert_eq!(browser.open(&sent.body), text.as_bytes());

            let (token, key) = header("authorization")
                .strip_prefix("vapid t=")
                .and_then(|rest| rest.split_once(", k="))
                .expect("RFC 8292, section 3");
            assert_eq!(key, cfg.public_key_b64u, "the key the browser trusts");
            let read = |text: &str| {
                base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(text)
                    .unwrap()
            };
            let (signed, signature) = token.rsplit_once('.').unwrap();
            VerifyingKey::from_sec1_bytes(&read(key))
                .unwrap()
                .verify(
                    signed.as_bytes(),
                    &Signature::from_slice(&read(signature)).unwrap(),
                )
                .expect("signed with that key");
            let (head, claims) = signed.split_once('.').unwrap();
            let head: serde_json::Value = serde_json::from_slice(&read(head)).unwrap();
            assert_eq!(head, serde_json::json!({ "alg": "ES256", "typ": "JWT" }));
            let claims: serde_json::Value = serde_json::from_slice(&read(claims)).unwrap();
            let made = claims["iat"].as_i64().unwrap();
            assert!((chrono::Utc::now().timestamp() - made).abs() <= 60);
            assert_eq!(
                claims,
                serde_json::json!({
                    "aud": service.uri(),
                    "sub": "mailto:owner@example.com",
                    "iat": made,
                    "nbf": made,
                    "exp": made + 12 * 3600,
                })
            );
        }
    }

    /// A device goes when its push service says it is gone, and only then, not
    /// when it does not answer in time.
    #[tokio::test]
    async fn only_a_device_its_service_no_longer_knows_is_forgotten() {
        let service = wiremock::MockServer::start().await;
        for (path, status) in [
            ("/taken", 201),
            ("/gone", 410),
            ("/missing", 404),
            ("/refused", 403),
            ("/busy", 503),
        ] {
            wiremock::Mock::given(wiremock::matchers::path(path))
                .respond_with(wiremock::ResponseTemplate::new(status))
                .expect(1)
                .mount(&service)
                .await;
        }
        // Connections to it are made and never answered.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let silent = format!("http://{}/silent", silent.local_addr().unwrap());

        let mut db = Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut db).unwrap();
        let db = Arc::new(Mutex::new(db));
        let home = Installation::new("forgotten");
        let message = Message::new(may_be_open("Front"), signing(&home));
        let browser = Browser::new();
        let at = |path: &str| format!("{}{path}", service.uri());
        for endpoint in [
            silent.clone(),
            at("/gone"),
            at("/missing"),
            at("/refused"),
            at("/busy"),
            at("/taken"),
        ] {
            let sub = browser.at(endpoint);
            store::upsert(db.clone(), sub.clone()).await.unwrap();
            let patience = Duration::from_millis(if sub.endpoint == silent { 200 } else { 10_000 });
            let client = push_client(&Default::default(), patience);
            deliver(&client, &db, sub, &message).await;
        }
        let mut kept: Vec<String> = store::list_all(db)
            .await
            .unwrap()
            .into_iter()
            .map(|sub| sub.endpoint)
            .collect();
        kept.sort();
        let mut expected = [silent, at("/refused"), at("/busy"), at("/taken")];
        expected.sort();
        assert_eq!(kept, expected);
    }

    /// A push service that takes every message.
    async fn taking() -> wiremock::MockServer {
        let service = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(201))
            .mount(&service)
            .await;
        service
    }

    /// A push service that takes connections and never answers one.
    struct Silent {
        listener: std::net::TcpListener,
        connections: Vec<std::net::TcpStream>,
    }

    impl Silent {
        fn new() -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            Self {
                listener,
                connections: Vec::new(),
            }
        }

        fn at(&self, path: &str) -> String {
            format!("http://{}{path}", self.listener.local_addr().unwrap())
        }

        /// How many messages somebody has tried to send here until now.
        fn tried(&mut self) -> usize {
            while let Ok((connection, _)) = self.listener.accept() {
                self.connections.push(connection);
            }
            self.connections.len()
        }
    }

    /// Stop the clock that time limits go by. It then moves only with
    /// `tokio::time::advance`: while a blocking task runs, it does not run ahead
    /// by itself. This one runs until what is returned is dropped.
    fn stop_the_clock() -> std::sync::mpsc::Sender<()> {
        tokio::time::pause();
        let (stopped, wait) = std::sync::mpsc::channel();
        tokio::task::spawn_blocking(move || wait.recv());
        stopped
    }

    /// Give the other tasks and the servers time until `done`.
    macro_rules! until {
        ($done:expr) => {{
            let began = std::time::Instant::now();
            loop {
                let done = $done;
                if done {
                    break;
                }
                assert!(began.elapsed() < Duration::from_secs(20), "it never came");
                tokio::task::yield_now().await;
            }
        }};
    }

    /// The first `count` messages that come in at this path.
    async fn arrived(
        service: &wiremock::MockServer,
        path: &str,
        count: usize,
    ) -> Vec<wiremock::Request> {
        let mut got;
        until!({
            got = service.received_requests().await.unwrap();
            got.retain(|sent| sent.url.path() == path);
            got.len() >= count
        });
        got
    }

    /// The dispatcher as the app runs it, with these settings, for these
    /// devices. Each wants to hear everything at any hour.
    async fn dispatching(
        name: &str,
        devices: &[StoredSubscription],
        settings: Notifications,
    ) -> (PushDispatcher, Arc<Mutex<Connection>>) {
        use crate::notification_preferences::{PushPreferences, QuietHours};
        let mut db = Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut db).unwrap();
        let db = Arc::new(Mutex::new(db));
        for sub in devices.iter().cloned() {
            store::upsert(db.clone(), sub.clone()).await.unwrap();
            let everything = PushPreferences {
                events: EventKind::ALL.into(),
                quiet_hours: QuietHours {
                    enabled: false,
                    ..Default::default()
                },
                ..Default::default()
            };
            store::preferences(
                db.clone(),
                sub.endpoint,
                sub.p256dh,
                sub.auth,
                Some(everything),
            )
            .await
            .unwrap()
            .expect("the device is in the list");
        }
        let cfg = signing(&Installation::new(name));
        let push = start_dispatcher(
            &Tasks::new(),
            Some(db.clone()),
            move || settings.clone(),
            move || Some(cfg.clone()),
        );
        (push, db)
    }

    fn may_be_open(zone: &str) -> PushEvent {
        PushEvent::ValveUnclosed {
            zone_name: zone.into(),
            zone_slug: zone.to_lowercase(),
            controller_id: "controller".into(),
            overdue_s: 120,
        }
    }

    /// The title a browser reads in each of these messages.
    fn titles(browser: &Browser, sent: &[wiremock::Request]) -> Vec<String> {
        let title = |sent: &wiremock::Request| {
            let text: serde_json::Value =
                serde_json::from_slice(&browser.open(&sent.body)).unwrap();
            text["title"].as_str().unwrap().to_string()
        };
        sent.iter().map(title).collect()
    }

    /// The first device's push service takes the message and says nothing. The
    /// clock stands still, so its time limit never comes: whatever waited for
    /// it would wait for good.
    #[tokio::test]
    async fn one_silent_service_holds_up_no_other_device_and_no_channel() {
        use crate::config::schema::{NtfyConfig, SlackConfig};
        let (mut silent, service) = (Silent::new(), taking().await);
        let browser = Browser::new();
        let devices = [
            browser.at(silent.at("/silent")),
            browser.at(format!("{}/phone", service.uri())),
        ];
        let settings = Notifications {
            ntfy: Some(NtfyConfig {
                base_url: service.uri(),
                topic: "lawn".into(),
                auth_token: None,
            }),
            slack: Some(SlackConfig {
                webhook_url: format!("{}/slack", service.uri()),
            }),
            ..Default::default()
        };
        let (push, db) = dispatching("silent", &devices, settings).await;
        let _stopped = stop_the_clock();

        push.emit(may_be_open("Front"));
        until!(silent.tried() == 1);
        for channel in ["/phone", "/lawn", "/slack"] {
            arrived(&service, channel, 1).await;
        }
        // Nor does a later event wait, and it does not overtake an earlier one.
        push.emit(may_be_open("Back"));
        push.emit(may_be_open("Side"));
        for channel in ["/lawn", "/slack"] {
            arrived(&service, channel, 3).await;
        }
        assert_eq!(
            titles(&browser, &arrived(&service, "/phone", 3).await),
            [
                "Front may still be open",
                "Back may still be open",
                "Side may still be open"
            ]
        );
        // The silent one has its first message still, and gets the next after
        // the time limit.
        assert_eq!(silent.tried(), 1);
        tokio::time::advance(SEND_TIMEOUT + Duration::from_secs(1)).await;
        until!(silent.tried() == 2);
        assert_eq!(store::list_all(db).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn at_most_eight_devices_are_sent_to_at_once() {
        let mut silent = Silent::new();
        let browser = Browser::new();
        let devices: Vec<_> = (0..AT_ONCE + 2)
            .map(|n| browser.at(silent.at(&format!("/{n}"))))
            .collect();
        let (push, _) = dispatching("eight", &devices, Default::default()).await;
        let _stopped = stop_the_clock();
        push.emit(may_be_open("Front"));
        until!(silent.tried() == 8);
        for _ in 0..1000 {
            tokio::task::yield_now().await;
        }
        assert_eq!(silent.tried(), 8, "the others wait for a free place");
        tokio::time::advance(SEND_TIMEOUT + Duration::from_secs(1)).await;
        until!(silent.tried() == 10);
    }

    /// A damaged row of the list, or a text no push service takes, comes to
    /// nothing: nothing is sent, the device is kept, and the next device and
    /// the next message are not touched by it.
    #[tokio::test]
    async fn what_cannot_be_sent_costs_only_itself() {
        let service = taking().await;
        let browser = Browser::new();
        let phone = browser.at(format!("{}/phone", service.uri()));
        // As long as a real key, and no point of the curve.
        let mut off_the_curve = browser.at(format!("{}/off-the-curve", service.uri()));
        let mut point = [1; 65];
        point[0] = 4;
        assert!(p256::PublicKey::from_sec1_bytes(&point).is_err());
        off_the_curve.p256dh = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(point);
        let no_scheme = browser.at("push.example/device".into());

        let cfg = signing(&Installation::new("unsendable"));
        let client = push_client(&Default::default(), SEND_TIMEOUT);
        let too_long = "x".repeat(4000);
        for (sub, text, step) in [
            (&off_the_curve, "{}", "seal: "),
            (&phone, too_long.as_str(), "seal: "),
            (&no_scheme, "{}", "address: "),
        ] {
            let unsent = send_one(&client, &cfg, sub, Class::Urgent, text.as_bytes()).await;
            assert!(
                matches!(&unsent, Err(SendErr::Failed { why, .. }) if why.starts_with(step)),
                "{unsent:?}"
            );
        }
        assert!(service.received_requests().await.unwrap().is_empty());

        let devices = [off_the_curve, no_scheme, phone];
        let (push, db) = dispatching("unsendable-list", &devices, Default::default()).await;
        push.emit(may_be_open("Front"));
        push.emit(PushEvent::DispatchFailed {
            zone_name: "Side".into(),
            zone_slug: "side".into(),
            controller_id: "controller".into(),
            error: too_long,
        });
        push.emit(may_be_open("Back"));
        let sent = arrived(&service, "/phone", 2).await;
        assert_eq!(
            titles(&browser, &sent),
            ["Front may still be open", "Back may still be open"]
        );
        assert_eq!(service.received_requests().await.unwrap().len(), 2);
        let mut kept: Vec<_> = store::list_all(db).await.unwrap();
        kept.sort_by(|a, b| a.endpoint.cmp(&b.endpoint));
        let mut stored: Vec<_> = devices.iter().map(|sub| &sub.endpoint).collect();
        stored.sort();
        assert_eq!(
            kept.iter().map(|sub| &sub.endpoint).collect::<Vec<_>>(),
            stored
        );
    }

    /// What the push service is told of each of these messages, in order.
    async fn told(name: &str, events: Vec<PushEvent>) -> Vec<String> {
        let service = taking().await;
        let phone = Browser::new().at(format!("{}/phone", service.uri()));
        let (push, _) = dispatching(name, &[phone], Default::default()).await;
        let count = events.len();
        for event in events {
            push.emit(event);
        }
        waits(&arrived(&service, "/phone", count).await)
    }

    fn waits(sent: &[wiremock::Request]) -> Vec<String> {
        let header =
            |sent: &wiremock::Request, name: &str| sent.headers[name].to_str().unwrap().to_string();
        sent.iter()
            .map(|sent| format!("{} s, {}", header(sent, "ttl"), header(sent, "urgency")))
            .collect()
    }

    /// Each of the four classes, with every kind of message in it, as it
    /// reaches the push service. The first is the one that must not get lost.
    #[tokio::test]
    async fn an_alert_about_a_valve_waits_a_day_for_a_phone_and_is_urgent() {
        let (zone_name, zone_slug) = ("Front".to_string(), "front".to_string());
        let controller_id = "controller".to_string();
        let urgent = vec![
            may_be_open("Front"),
            PushEvent::FlowWithoutCommand {
                gpm: 2.0,
                units: Default::default(),
            },
            PushEvent::DispatchFailed {
                zone_name,
                zone_slug,
                controller_id: controller_id.clone(),
                error: "refused".into(),
            },
            PushEvent::ControllerOffline {
                controller_id,
                error: "no answer".into(),
            },
        ];
        assert_eq!(told("urgent", urgent).await, ["86400 s, high"; 4]);
    }

    #[tokio::test]
    async fn news_of_a_run_or_of_the_weather_is_dropped_after_an_hour() {
        let mut timely = vec![
            PushEvent::ZoneStarted {
                name: "Front".into(),
                slug: "front".into(),
                stop: None,
            },
            PushEvent::ZoneStopped {
                name: "Front".into(),
                slug: "front".into(),
                duration_min: 12,
            },
        ];
        for kind in EventKind::ALL {
            if kind.group() == "Weather" {
                let body = "Measured at your station.".into();
                timely.push(PushEvent::Weather { kind, body });
            }
        }
        assert_eq!(told("timely", timely).await, ["3600 s, normal"; 7]);
        // A device gets its outlook only at its own time of the day, and the
        // outlook of the household goes to ntfy and Slack alone.
        for outlook in [
            PushEvent::DeviceOutlook {
                endpoint: "phone".into(),
                date_local: "2026-10-05".into(),
                reason: "plan".into(),
            },
            PushEvent::DailyVerdict {
                verdict: "run".into(),
                reason: "plan".into(),
            },
        ] {
            assert_eq!(Class::of(&outlook), Class::Timely);
        }
    }

    #[tokio::test]
    async fn what_still_holds_tomorrow_waits_a_day_without_urgency() {
        let (zone_name, zone_slug) = ("Front".to_string(), "front".to_string());
        let standing = vec![
            PushEvent::SourceOffline {
                source_id: "station".into(),
                silent_s: 3600,
            },
            PushEvent::SoilProbeFault {
                zone_name: zone_name.clone(),
                zone_slug: zone_slug.clone(),
                since_epoch: None,
            },
            PushEvent::SoilProbeSuspect {
                zone_name: zone_name.clone(),
                zone_slug: zone_slug.clone(),
                raw_pct: None,
                yard_pct: 30.0,
            },
            PushEvent::TuningReportReady {
                recommendation_count: 2,
            },
            PushEvent::RunCapRaised {
                zone_name: zone_name.clone(),
                zone_slug,
                minutes: 90,
            },
            PushEvent::InferredTargetsPlanned {
                zones: vec![zone_name],
            },
        ];
        assert_eq!(told("standing", standing).await, ["86400 s, normal"; 6]);
    }

    #[tokio::test]
    async fn a_test_message_is_urgent_and_dropped_after_a_minute() {
        let service = taking().await;
        let browser = Browser::new();
        let phone = browser.at(format!("{}/phone", service.uri()));
        let cfg = signing(&Installation::new("test-message"));
        send_test_from(&cfg, &phone, SEND_TIMEOUT)
            .await
            .expect("the service took it");
        let sent = service.received_requests().await.unwrap();
        assert_eq!(waits(&sent), ["60 s, high"]);
        assert_eq!(titles(&browser, &sent), ["LocalSky test"]);
    }

    /// The operator's authorities count for a push as for every connection.
    /// Apple's verifier refuses these fixtures, see `net::extra_ca`.
    #[tokio::test]
    async fn a_push_trusts_the_extra_authorities() {
        use crate::net::{extra_ca::ExtraCa, tls_server};
        if cfg!(target_vendor = "apple") {
            return;
        }
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tls");
        let extra = ExtraCa::load(&fixtures.join("private-ca.crt").to_string_lossy());
        let server = tls_server::serve(
            include_str!("../../tests/fixtures/tls/private-server.crt"),
            include_str!("../../tests/fixtures/tls/private-server.key"),
        );
        let home = Installation::new("authorities");
        let cfg = signing(&home);
        let browser = Browser::new();
        let to = |path: &str| browser.at(format!("{server}{path}"));

        let trusting = push_client(&extra, SEND_TIMEOUT);
        send_one(&trusting, &cfg, &to("/"), Class::Urgent, b"{}")
            .await
            .expect("the extra root signs it");
        // The answers that end a subscription, and a redirect to a page that
        // answers 200: the message was not delivered there.
        assert!(matches!(
            send_one(&trusting, &cfg, &to("/gone"), Class::Urgent, b"{}").await,
            Err(SendErr::Gone)
        ));
        assert!(matches!(
            send_one(&trusting, &cfg, &to("/missing"), Class::Urgent, b"{}").await,
            Err(SendErr::NotFound)
        ));
        let moved = send_one(&trusting, &cfg, &to("/moved"), Class::Urgent, b"{}").await;
        assert!(
            matches!(&moved, Err(SendErr::Failed { failure, .. }) if failure.http_status == Some(302)),
            "{moved:?}"
        );

        // Without the file the certificate is refused, and the failure says so.
        let without = push_client(&ExtraCa::default(), SEND_TIMEOUT);
        let refused = send_one(&without, &cfg, &to("/"), Class::Urgent, b"{}").await;
        assert!(
            matches!(&refused, Err(SendErr::Failed { failure, .. })
                if failure.code == FailureCode::Connection
                    && failure.causes.iter().any(|c| c.tls_reason == Some("unknown_issuer"))),
            "{refused:?}"
        );
    }

    #[test]
    fn delivery_filters_target_device_date_quiet_hours_and_explicit_opt_out() {
        use chrono::TimeZone;
        let tz = chrono::FixedOffset::west_opt(4 * 3600).unwrap();
        let morning = tz.with_ymd_and_hms(2026, 10, 5, 9, 0, 0).unwrap();
        let midnight = tz.with_ymd_and_hms(2026, 10, 5, 0, 0, 0).unwrap();
        let mut sub = StoredSubscription {
            endpoint: "phone".into(),
            p256dh: "key".into(),
            auth: "auth".into(),
            preferences: Default::default(),
        };
        let event = PushEvent::DeviceOutlook {
            endpoint: "phone".into(),
            date_local: "2026-10-05".into(),
            reason: "plan".into(),
        };
        assert!(!allowed_for_device(&event, &sub, morning));
        sub.preferences.daily_outlook.enabled = true;
        assert!(allowed_for_device(&event, &sub, morning));
        assert!(!allowed_for_device(&event, &sub, midnight));
        assert!(!allowed_for_device(
            &event,
            &sub,
            morning + chrono::Duration::days(1)
        ));
        sub.endpoint = "tablet".into();
        assert!(!allowed_for_device(&event, &sub, morning));
        assert!(!allowed_for_device(
            &PushEvent::DailyVerdict {
                verdict: "run".into(),
                reason: "plan".into()
            },
            &sub,
            morning
        ));
        let urgent = PushEvent::FlowWithoutCommand {
            gpm: 1.0,
            units: Default::default(),
        };
        assert!(allowed_for_device(&urgent, &sub, midnight));
        sub.preferences.quiet_hours.allow_urgent = false;
        assert!(!allowed_for_device(&urgent, &sub, midnight));
        sub.preferences.enabled = false;
        assert!(!allowed_for_device(&urgent, &sub, morning));
        assert!(crate::notifications::from_push_event(&event, morning.timestamp()).is_none());
    }

    #[test]
    fn inferred_targets_payload_names_the_zones_and_the_fields() {
        let p = render_payload(&PushEvent::InferredTargetsPlanned {
            zones: vec!["Back Yard".into(), "Side Bed".into()],
        });
        assert_eq!(p.title, "2 zones water on inferred targets");
        assert!(p.body.starts_with("Back Yard, Side Bed:"), "{}", p.body);
        assert!(
            p.body.contains("Weekly target and Sessions per week"),
            "{}",
            p.body
        );
        assert_eq!(p.url, "/settings/zones");
        let one = render_payload(&PushEvent::InferredTargetsPlanned {
            zones: vec!["Back Yard".into()],
        });
        assert_eq!(one.title, "1 zone waters on an inferred target");
    }

    #[test]
    fn run_cap_raised_payload_names_the_zone_and_deep_links_it() {
        let p = render_payload(&PushEvent::RunCapRaised {
            zone_name: "Back Yard".into(),
            zone_slug: "back_yard".into(),
            minutes: 116,
        });
        assert_eq!(p.title, "Back Yard run limit raised to 116 minutes");
        assert!(p.body.contains("116 minutes"), "{}", p.body);
        assert_eq!(
            p.tag, "cap-raised-back_yard",
            "per-zone tag so repeats replace, never stack"
        );
        assert_eq!(p.url, "/zones/back_yard");
    }

    #[test]
    fn generate_vapid_keypair_writes_loadable_pem_and_browser_public_key() {
        let dir = std::env::temp_dir().join(format!(
            "ls-vapid-gen-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let priv_path = dir.join("keys").join("vapid-private.pem");

        let public_b64u = generate_vapid_keypair(&priv_path).expect("keypair generation");

        // The PEM exists, is PKCS#8, and the sender reads the same key from it.
        let pem = std::fs::read_to_string(&priv_path).expect("private pem written");
        assert!(
            pem.contains("BEGIN PRIVATE KEY"),
            "private key must be PKCS#8 PEM"
        );
        let read = message::read_key(&pem).expect("a key the sender can read");
        assert_eq!(message::public_half(&read), public_b64u);

        // The base64url we return (the applicationServerKey the browser
        // subscribes with) must be a valid raw uncompressed P-256 point.
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&public_b64u)
            .expect("returned public key must be valid base64url");
        assert_eq!(bytes.len(), 65, "uncompressed P-256 point is 65 bytes");
        assert_eq!(bytes[0], 0x04, "uncompressed point prefix");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder of its own for one installation: `localsky.toml` and `keys`.
    struct Installation(std::path::PathBuf);

    impl Installation {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ls-vapid-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn config(&self) -> std::path::PathBuf {
            self.0.join("localsky.toml")
        }
        fn own(&self) -> std::path::PathBuf {
            own_key_path(&self.config())
        }
        fn find(
            &self,
            settings: Option<&WebPushConfig>,
            environment: &WebPushConfig,
        ) -> std::result::Result<String, NoKey> {
            VapidConfig::find(settings, environment, &self.config())
                .map(|pair| pair.public_key_b64u)
        }
        fn ask(
            &self,
            settings: Option<&WebPushConfig>,
            environment: &WebPushConfig,
        ) -> Option<String> {
            VapidConfig::find_or_make(settings, environment, &self.config())
                .map(|pair| pair.public_key_b64u)
        }
    }

    impl Drop for Installation {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn named(public: &str, path: &std::path::Path) -> WebPushConfig {
        WebPushConfig {
            vapid_public: public.into(),
            vapid_private_path: path.to_string_lossy().into_owned(),
            vapid_subject: String::new(),
        }
    }

    fn nothing() -> WebPushConfig {
        named("", std::path::Path::new(""))
    }

    #[test]
    fn an_installation_makes_one_key_and_keeps_it() {
        let home = Installation::new("own");
        assert_eq!(home.find(None, &nothing()), Err(NoKey::NotMade));
        let key = home.ask(None, &nothing()).expect("a key");
        assert_eq!(home.ask(None, &nothing()).as_ref(), Some(&key));
        assert_eq!(home.find(None, &nothing()).as_ref(), Ok(&key));
        assert!(!home.own().with_extension("pem.new").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(home.own()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // The entry setup wrote with its switch, and before 1.2.5 with the key.
        for entry in [nothing(), named(&key, &home.own())] {
            assert_eq!(home.ask(Some(&entry), &nothing()).as_ref(), Some(&key));
        }
    }

    /// An owner's key file as `openssl ecparam -genkey` lays it out (SEC1): with
    /// a block before the key that names the curve, or without it (`-noout`),
    /// which is what `.env.example` tells owners to make. The text is put
    /// together here, from a key made for the test.
    #[test]
    fn an_owners_key_is_read_with_and_without_the_block_that_names_its_curve() {
        use p256::elliptic_curve::{sec1::ToSec1Point, Generate};
        let key = p256::SecretKey::generate();
        // Version 1, the private key, the name of the curve, the public key.
        let der = [
            &[0x30, 0x77, 0x02, 0x01, 0x01, 0x04, 0x20][..],
            key.to_bytes().as_slice(),
            &[0xa0, 0x0a, 0x06, 0x08],
            &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07],
            &[0xa1, 0x44, 0x03, 0x42, 0x00],
            key.public_key().to_sec1_point(false).as_bytes(),
        ]
        .concat();
        let text = base64::engine::general_purpose::STANDARD.encode(der);
        let mut noout = "-----BEGIN EC PRIVATE KEY-----\n".to_string();
        for line in text.as_bytes().chunks(64) {
            noout += std::str::from_utf8(line).unwrap();
            noout += "\n";
        }
        noout += "-----END EC PRIVATE KEY-----\n";
        let curve =
            "-----BEGIN EC PARAMETERS-----\nBggqhkjOPQMBBw==\n-----END EC PARAMETERS-----\n";

        let home = Installation::new("sec1");
        let file = home.0.join("openssl.pem");
        for (form, text) in [
            ("without the block", noout.clone()),
            ("with the block", format!("{curve}{noout}")),
            ("saved on Windows", noout.replace('\n', "\r\n")),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(
                home.ask(Some(&named("", &file)), &nothing()),
                Some(message::public_half(&key)),
                "{form}"
            );
        }
    }

    #[test]
    fn a_file_that_is_no_key_is_left_alone() {
        let home = Installation::new("broken");
        std::fs::create_dir_all(home.own().parent().unwrap()).unwrap();
        std::fs::write(home.own(), "not a key").unwrap();
        assert_eq!(home.ask(None, &nothing()), None);
        assert_eq!(std::fs::read_to_string(home.own()).unwrap(), "not a key");
    }

    /// Settings from a backup name a key the backup leaves out.
    #[test]
    fn a_restored_backup_goes_on_with_the_key_of_its_new_home() {
        let old = Installation::new("old-home");
        let old_key = old.ask(None, &nothing()).unwrap();
        for made_before in [false, true] {
            let new = Installation::new(&format!("new-home-{made_before}"));
            let own = made_before.then(|| new.ask(None, &nothing()).unwrap());
            let restored = named(&old_key, &new.own());
            let key = new.ask(Some(&restored), &nothing()).expect("a key");
            assert_ne!(key, old_key);
            if let Some(own) = own {
                assert_eq!(key, own, "devices connected here stay connected");
            }
            // What browsers get is the half of the key that signs.
            let signs = VapidConfig::find(Some(&restored), &nothing(), &new.config()).unwrap();
            assert_eq!(signs.public_key_b64u, key);
            assert_eq!(message::public_half(&signs.key), key);
        }
    }

    /// Devices trust the owner's key. While its file is away nothing takes its
    /// place, and when it is back they get their alerts again.
    #[test]
    fn an_owners_key_that_cannot_be_read_is_not_replaced() {
        let home = Installation::new("owner");
        let file = home.0.join("elsewhere.pem");
        let key = generate_vapid_keypair(&file).unwrap();
        let away = home.0.join("away.pem");
        let owners = named(&key, &file);
        for (settings, environment) in [(Some(&owners), nothing()), (None, owners.clone())] {
            assert_eq!(home.ask(settings, &environment).as_ref(), Some(&key));
            std::fs::rename(&file, &away).unwrap();
            assert_eq!(home.find(settings, &environment), Err(NoKey::Unusable));
            assert_eq!(home.ask(settings, &environment), None);
            assert!(!home.own().exists(), "no key of its own meanwhile");
            std::fs::rename(&away, &file).unwrap();
            assert_eq!(home.ask(settings, &environment).as_ref(), Some(&key));
        }
        // The settings go before the environment, and either names the contact.
        let other = home.0.join("other.pem");
        let mut second = named(&generate_vapid_keypair(&other).unwrap(), &other);
        second.vapid_subject = "mailto:owner@example.com".into();
        let pair = VapidConfig::find(Some(&owners), &second, &home.config()).unwrap();
        assert_eq!(pair.public_key_b64u, key);
        assert_eq!(pair.subject, "mailto:owner@example.com");
    }

    #[test]
    fn finished_push_names_a_short_run_honestly() {
        let short = render_payload(&PushEvent::ZoneStopped {
            name: "Back Yard Shrubs".into(),
            slug: "back_yard_shrubs".into(),
            duration_min: 0,
        });
        assert_eq!(short.title, "Back Yard Shrubs done");
        assert_eq!(short.body, "Ran for less than a minute.");
    }
}
