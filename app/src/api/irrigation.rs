// Irrigation API endpoints. Mirrors the Tempest API exactly for reads:
// a JSON snapshot and an SSE stream. Adds POST /action for the
// dashboard's interactive controls (zone runs, stops, threshold edits,
// vacation pause).
//
// Zone Run/Stop/StopAll dispatch through the ControllerRegistry (the
// same adapters the scheduler uses) whenever the deploy is native OR a
// default controller is configured; only legacy HA deploys with no
// configured controllers fall back to HA service calls against the
// public opensprinkler integration (prefix-driven, no private scripts).
//
// Mounted at /api/irrigation/* by api::router.

use crate::controllers::registry::ControllerRegistry;
use crate::integrations::home_assistant::rest::HaClient;
use crate::llm::{AdvisorError, AdvisorState};
use crate::measure::{Sentences, Text};
use crate::persistence::runs::RunsStore;
use crate::persistence::{Database, IrrigationControlStore};
use crate::ports::irrigation_controller::ControllerError;
use crate::refresher::{IrrigationStore, SnapshotSource};
use crate::scheduler::{dispatch_gate, smart_morning};
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Json,
    },
    routing::{get, post},
    Router,
};
use futures::stream::Stream;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{convert::Infallible, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tokio_stream::wrappers::WatchStream;
use tokio_stream::StreamExt;

/// Dispatch plumbing for POST /action zone controls: the controller
/// registry (hot-swappable; the same instance the schedulers use), the
/// runs store for recording manual runs, the deadline ledger a manual
/// Run arms so the reaper closes the valve even if this process dies
/// before its timer, and the live policy for the zone -> controller
/// binding. Part of the router's state; absent (demo mode) the zone
/// actions answer 503 rather than guessing at HA scripts.
#[derive(Clone)]
pub struct DispatchState {
    pub registry: ControllerRegistry,
    pub runs: Option<RunsStore>,
    pub active_runs: Option<crate::persistence::ActiveRunsStore>,
    pub policy: std::sync::Arc<arc_swap::ArcSwap<crate::refresher::WateringPolicy>>,
}

/// The What-If simulator's state: the live snapshot for the baseline and
/// the hot policy handle for the thresholds, so a saved skip-rule change
/// reaches the simulator with no restart.
#[derive(Clone)]
struct SimulateState {
    store: Arc<IrrigationStore>,
    policy: Arc<arc_swap::ArcSwap<crate::refresher::WateringPolicy>>,
}

/// The history database, and the policy for the household's units: the plain
/// sentences of the history leave in those.
#[derive(Clone)]
struct HistoryState {
    conn: Database,
    policy: Arc<arc_swap::ArcSwap<crate::refresher::WateringPolicy>>,
}

impl axum::extract::FromRef<HistoryState> for Database {
    fn from_ref(state: &HistoryState) -> Self {
        state.conn.clone()
    }
}

pub fn router(
    store: Arc<IrrigationStore>,
    advisor: AdvisorState,
    history: Option<Database>,
    source: SnapshotSource,
    sprinkler_prefix: String,
    cfg_store: Arc<crate::config_files::FileConfigStore>,
    watering_policy: Arc<arc_swap::ArcSwap<crate::refresher::WateringPolicy>>,
    dispatch: Option<DispatchState>,
    tuning: Option<Arc<crate::tuning::TuningHandles>>,
) -> Router {
    // POST /action needs the snapshot source, the local control store, and
    // the adoption markers that say where each control's value lives, so it
    // lives in its own sub-router with that state.
    let watering_policy_for_invite = watering_policy.clone();
    // What commands a valve or holds one back reads on the connection that
    // writes; the history routes below have the readers too.
    let writer = history.as_ref().map(Database::writer);
    let quick_run_routes =
        super::quick_run::router(store.clone(), dispatch.clone(), writer.clone());
    let notification_routes = super::notification_stop::router(store.clone(), dispatch.clone());
    let action_router = Router::new()
        .route("/action", post(action))
        .with_state(ActionState {
            source,
            control: writer.map(IrrigationControlStore::new),
            sprinkler_prefix,
            cfg_store,
            watering_policy,
            dispatch,
        });

    let simulate_routes =
        Router::new()
            .route("/simulate", post(simulate))
            .with_state(SimulateState {
                store: store.clone(),
                policy: watering_policy_for_invite.clone(),
            });

    let read_routes = Router::new()
        .route("/snapshot", get(snapshot))
        .route("/stream", get(stream))
        // DEPRECATED (0.9.0): shadow mode is gone; both answer disabled.
        .route("/shadow/snapshot", get(shadow_snapshot))
        .route("/shadow/diff", get(shadow_diff))
        .with_state(store.clone())
        .merge(simulate_routes);

    let advisor_routes = Router::new()
        .route("/explanation", get(explanation))
        .route("/anomalies", get(anomalies))
        .with_state(AdvisorRouterState {
            store: store.clone(),
            advisor,
        });

    let merged = read_routes
        .merge(advisor_routes)
        .merge(action_router)
        .merge(notification_routes)
        .merge(quick_run_routes);

    if let Some(h) = history {
        let history_state = HistoryState {
            conn: h.clone(),
            policy: watering_policy_for_invite.clone(),
        };
        // The soil opt-in offer exists only where a dismissal can land
        // somewhere durable: with no history database the promise "dismiss
        // and it will not return" cannot be kept, so the routes are simply
        // not registered and the popup never fires there.
        let invite_router = Router::new()
            .route("/soil-invite", get(soil_invite))
            // Mutating: privileged like tuning/dismiss (the auth
            // middleware lists the path).
            .route("/soil-invite/dismiss", post(soil_invite_dismiss))
            .with_state(SoilInviteApiState {
                history: h.writer(),
                store,
                watering_policy: watering_policy_for_invite,
            });
        let tuning_router = Router::new()
            .route("/tuning", get(tuning_report))
            .with_state(tuning);
        merged.merge(invite_router).merge(tuning_router).merge(
            Router::new()
                .route("/history", get(history_window))
                .route("/decisions", get(decisions_window))
                .route("/export", get(export))
                .route("/accuracy", get(accuracy))
                // Mutating: privileged + CSRF like zones/apply (the auth
                // middleware lists both paths).
                .route("/tuning/dismiss", post(tuning_dismiss))
                .route("/tuning/undismiss", post(tuning_undismiss))
                .with_state(history_state),
        )
    } else {
        merged
    }
}

/// State for the soil opt-in offer's two routes: the snapshot (whose
/// budget rows carry the shadow soil blocks), the live watering policy
/// (whose `scheduling_model` is the RESOLVED engine default), and the
/// history connection the dismissal record lives in.
#[derive(Clone)]
struct SoilInviteApiState {
    history: Arc<Mutex<Connection>>,
    store: Arc<IrrigationStore>,
    watering_policy: Arc<arc_swap::ArcSwap<crate::refresher::WateringPolicy>>,
}

/// What the offer names about this yard, derived from the budget rows.
/// `None` means the install is not offered at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SoilInviteFacts {
    /// Weekly-governed zones whose shadow plan resolved (soil block
    /// present, i.e. not evidence-starved and not a degraded tick).
    pub shadow_zones: u32,
    /// Of those, zones carrying a live deficit right now.
    pub deficit_zones: u32,
    /// Of those, zones where the soil plan and the weekly plan disagree
    /// about watering today (either direction).
    pub differs_today: u32,
}

/// Whether this install is offered the soil model, and what the offer
/// can say about the yard. The offer exists for installs the WEEKLY
/// default governs (an engine default of soil IS the opt-in, so those
/// installs are retired with no record needed), and it needs at least
/// one weekly-governed zone whose shadow plan resolved: a yard with
/// every zone pinned to soil has nothing left to offer, and a yard
/// whose shadow is evidence-starved everywhere has nothing to show yet.
/// The starved case clears itself within the first few mornings as
/// evidence lands, so the offer simply waits rather than firing empty.
pub(crate) fn soil_invite_facts(
    engine_default_weekly: bool,
    budgets: &[crate::model::WaterBudget],
) -> Option<SoilInviteFacts> {
    if !engine_default_weekly {
        return None;
    }
    let shadow: Vec<&crate::model::WaterBudget> = budgets
        .iter()
        .filter(|b| b.scheduling_model == "weekly" && b.soil_depletion_mm.is_some())
        .collect();
    if shadow.is_empty() {
        return None;
    }
    let deficit_zones = shadow
        .iter()
        .filter(|b| b.soil_depletion_mm.unwrap_or(0.0) > 0.0)
        .count() as u32;
    let differs_today = shadow
        .iter()
        .filter(|b| (b.soil_planned_seconds > 0) != (b.today_seconds > 0))
        .count() as u32;
    Some(SoilInviteFacts {
        shadow_zones: shadow.len() as u32,
        deficit_zones,
        differs_today,
    })
}

/// GET /api/v1/irrigation/soil-invite: whether the soil opt-in offer
/// shows here, what it says, and where its dismissal stands. One read,
/// answered from the live snapshot + policy + the server-side record,
/// so the popup has no second source to race and a dismissal from any
/// device holds on every other one.
async fn soil_invite(State(st): State<SoilInviteApiState>) -> impl IntoResponse {
    use crate::config::schema::SchedulingModel;
    // A demo instance never makes the offer: its database reseeds, so a
    // dismissal could not keep its word, and a popup would cover every
    // showcase surface. Same flag /api/v1/info reports as `demo`.
    if std::env::var("LOCALSKY_DEMO").ok().as_deref() == Some("1") {
        return (StatusCode::OK, Json(json!({ "eligible": false })));
    }
    let weekly_default = st.watering_policy.load().scheduling_model == SchedulingModel::Weekly;
    let snap = st.store.snapshot();
    let Some(facts) = soil_invite_facts(weekly_default, &snap.water_budgets) else {
        return (StatusCode::OK, Json(json!({ "eligible": false })));
    };
    let store = crate::persistence::TuningDismissalsStore::new(st.history.clone());
    let now = chrono::Utc::now().timestamp();
    match store.soil_invite_state(now).await {
        Ok(state) => {
            use crate::persistence::InviteState;
            let (state_str, until) = match state {
                InviteState::Open => ("open", None),
                InviteState::Snoozed { until_epoch } => ("snoozed", Some(until_epoch)),
                InviteState::Dismissed => ("dismissed", None),
            };
            (
                StatusCode::OK,
                Json(json!({
                    "eligible": true,
                    "state": state_str,
                    "until_epoch": until,
                    "shadow_zones": facts.shadow_zones,
                    "deficit_zones": facts.deficit_zones,
                    "differs_today": facts.differs_today,
                })),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(operation_error(&e, "irrigation.soil_invite")),
        ),
    }
}

/// Body for POST /soil-invite/dismiss: "snooze" (the offer returns
/// after 30 days, the tuning precedent) or "permanent" (it never does).
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "SoilInviteDismissal"))]
pub(super) struct SoilInviteDismissBody {
    kind: String,
}

/// POST /api/v1/irrigation/soil-invite/dismiss. Privileged (same
/// posture as tuning/dismiss); records the choice server side so it
/// survives restarts, other browsers, and other devices.
async fn soil_invite_dismiss(
    State(st): State<SoilInviteApiState>,
    Json(body): Json<SoilInviteDismissBody>,
) -> impl IntoResponse {
    use crate::persistence::InviteState;
    let permanent = match body.kind.as_str() {
        "snooze" => false,
        "permanent" => true,
        other => {
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "error": format!("unknown dismissal kind: {other}") })),
            );
        }
    };
    let store = crate::persistence::TuningDismissalsStore::new(st.history.clone());
    let now = chrono::Utc::now().timestamp();
    // The store keeps permanent final (a stale tab's snooze never
    // resurrects the offer) and hands back the state it actually holds,
    // so the response is a read, not an assumption.
    match store.record_soil_invite_choice(permanent, now).await {
        Ok(state) => {
            let (state_str, until) = match state {
                InviteState::Dismissed => ("dismissed", Value::Null),
                InviteState::Snoozed { until_epoch } => ("snoozed", json!(until_epoch)),
                InviteState::Open => ("open", Value::Null),
            };
            (
                StatusCode::OK,
                Json(json!({ "state": state_str, "until_epoch": until })),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(operation_error(&e, "irrigation.soil_invite_dismiss")),
        ),
    }
}

/// Body for POST /tuning/dismiss. `kind` decides the key: a snooze
/// silences the exact `recommendation_id` for 30 days; a permanent
/// dismissal silences (zone_slug, field) forever, surviving value
/// drift.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "TuningDismissal"))]
pub(super) struct TuningDismissBody {
    zone_slug: String,
    field: String,
    #[serde(default)]
    recommendation_id: Option<String>,
    kind: String,
}

/// Body for POST /tuning/undismiss: clears every dismissal for the
/// (zone, field) pair.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "TuningReminder"))]
pub(super) struct TuningUndismissBody {
    zone_slug: String,
    field: String,
}

/// POST /api/v1/irrigation/tuning/dismiss. Privileged (same posture as
/// zones/apply); records the dismissal and answers with the state the
/// UI needs to update in place.
async fn tuning_dismiss(
    State(h): State<Database>,
    Json(body): Json<TuningDismissBody>,
) -> impl IntoResponse {
    if body.zone_slug.trim().is_empty() || body.field.trim().is_empty() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": "zone_slug and field are required" })),
        );
    }
    match body.kind.as_str() {
        "snooze" => {
            if body.recommendation_id.as_deref().unwrap_or("").is_empty() {
                return (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({ "error": "a snooze keys the exact recommendation_id" })),
                );
            }
        }
        "permanent" => {}
        other => {
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "error": format!("unknown dismissal kind: {other}") })),
            );
        }
    }
    let store = crate::persistence::TuningDismissalsStore::new(h.writer());
    let now = chrono::Utc::now().timestamp();
    match store
        .dismiss(
            &body.zone_slug,
            &body.field,
            body.recommendation_id.as_deref(),
            &body.kind,
            now,
        )
        .await
    {
        Ok(()) => {
            let until =
                (body.kind == "snooze").then(|| now + crate::persistence::SNOOZE_DAYS * 86_400);
            (
                StatusCode::OK,
                Json(json!({
                    "dismissed": true,
                    "kind": body.kind,
                    "until_epoch": until,
                })),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(operation_error(&e, "irrigation.tuning_dismiss")),
        ),
    }
}

/// POST /api/v1/irrigation/tuning/undismiss. Privileged; clears the
/// (zone, field) silencing so the recommendation may derive again on
/// the next report.
async fn tuning_undismiss(
    State(h): State<Database>,
    Json(body): Json<TuningUndismissBody>,
) -> impl IntoResponse {
    if body.zone_slug.trim().is_empty() || body.field.trim().is_empty() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": "zone_slug and field are required" })),
        );
    }
    let store = crate::persistence::TuningDismissalsStore::new(h.writer());
    match store.undismiss(&body.zone_slug, &body.field).await {
        Ok(removed) => (StatusCode::OK, Json(json!({ "removed": removed }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(operation_error(&e, "irrigation.tuning_undismiss")),
        ),
    }
}

/// GET /api/v1/irrigation/tuning?days=N (clamp 7..=30, default 14): the
/// per-zone results-based tuning report plus the install-wide
/// forecast-skip scorecard. Read-only and unprivileged like the other
/// history GETs; generation reads the boot-registered tuning handles
/// (config store + live stores), so the route just carries the days knob.
async fn tuning_report(
    State(tuning): State<Option<Arc<crate::tuning::TuningHandles>>>,
    Query(q): Query<TuningQuery>,
) -> impl IntoResponse {
    let report = match tuning.as_deref() {
        Some(handles) => crate::tuning::generate_report(handles, q.days).await,
        None => Err(crate::tuning::TuningError::NotConfigured),
    };
    match report {
        Ok(report) => (
            StatusCode::OK,
            Json(serde_json::to_value(report).unwrap_or_default()),
        ),
        Err(crate::tuning::TuningError::NotConfigured) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "tuning report requires the history database" })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(operation_error(&e, "irrigation.tuning_report")),
        ),
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub(super) struct TuningQuery {
    /// How many days to look at, 7 to 30.
    #[serde(default = "default_tuning_days")]
    days: u32,
}

fn default_tuning_days() -> u32 {
    crate::engine::tuning::DEFAULT_WINDOW_DAYS
}

/// Advisor endpoints need both the IrrigationStore (for the live
/// snapshot we hand to the LLM) and the AdvisorState (client +
/// caches). Bundle them so axum's typed-state extraction works.
#[derive(Clone)]
struct AdvisorRouterState {
    store: Arc<IrrigationStore>,
    advisor: AdvisorState,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "Advice_{T}"))]
pub(super) struct AdvisorEnvelope<T: Serialize> {
    /// "ok" / "offline" / "disabled".
    status: &'static str,
    /// Present when status == "ok".
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
    /// Coarse error tag when not ok. Surfaces in the dashboard so the
    /// tile can render the right "advisor offline" copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<Box<crate::failure::FailureRecord>>,
}

impl<T: Serialize> AdvisorEnvelope<T> {
    fn ok(data: T) -> Self {
        Self {
            status: "ok",
            data: Some(data),
            error: None,
            diagnostic: None,
        }
    }
    fn from_err(e: AdvisorError) -> Self {
        let (status, error, diagnostic) = match e {
            AdvisorError::Disabled => ("disabled", "disabled", None),
            AdvisorError::Offline(record) => ("offline", "offline", Some(record)),
        };
        Self {
            status,
            data: None,
            error: Some(error),
            diagnostic,
        }
    }
}

async fn explanation(State(state): State<AdvisorRouterState>) -> impl IntoResponse {
    let snap = (*state.store.snapshot()).clone();
    match state.advisor.explain_today(&snap).await {
        Ok(text) => (
            StatusCode::OK,
            Json(serde_json::to_value(AdvisorEnvelope::ok(text)).unwrap()),
        ),
        Err(e) => (
            StatusCode::OK, // 200 with envelope so dashboard fetch succeeds
            Json(serde_json::to_value(AdvisorEnvelope::<String>::from_err(e)).unwrap()),
        ),
    }
}

async fn anomalies(State(state): State<AdvisorRouterState>) -> impl IntoResponse {
    let snap = (*state.store.snapshot()).clone();
    match state.advisor.detect_anomalies(&snap).await {
        Ok(list) => (
            StatusCode::OK,
            Json(serde_json::to_value(AdvisorEnvelope::ok(list)).unwrap()),
        ),
        Err(e) => (
            StatusCode::OK,
            Json(
                serde_json::to_value(AdvisorEnvelope::<Vec<crate::llm::Anomaly>>::from_err(e))
                    .unwrap(),
            ),
        ),
    }
}

async fn snapshot(
    State(store): State<Arc<IrrigationStore>>,
) -> Json<crate::model::IrrigationSnapshot> {
    let s = store.snapshot();
    Json((*s).clone().for_the_household())
}

/// DEPRECATED (0.9.0): shadow-native mode is gone (native is the default
/// path); the route keeps its v1 shape and always answers disabled.
async fn shadow_snapshot() -> Json<Value> {
    Json(json!({ "shadow": "disabled" }))
}

/// DEPRECATED (0.9.0): see `shadow_snapshot`.
async fn shadow_diff() -> Json<Value> {
    Json(json!({ "shadow": "disabled" }))
}

/// What-If: seed engine Inputs from the live SkipCheck, override the
/// Some fields from the request, re-run the EXACT production ladder
/// (`decide_traced`) on baseline + hypothetical, return both traces.
/// Pure read, writes nothing.
async fn simulate(
    State(st): State<SimulateState>,
    Json(req): Json<crate::model::SimRequest>,
) -> Json<crate::model::SimResult> {
    use crate::engine::skip_rules::{decide_traced, inputs_from_skipcheck};

    let snap = st.store.snapshot();
    let base = inputs_from_skipcheck(&snap.skip_check);
    let mut hypo = base.clone();
    if let Some(v) = req.temp_now_f {
        hypo.temp_now_f = v;
    }
    if let Some(v) = req.humidity_now_pct {
        hypo.humidity_now_pct = v;
    }
    if let Some(v) = req.wind_now_mph {
        hypo.wind_now_mph = v;
    }
    if let Some(v) = req.rain_today_in {
        hypo.rain_today_in = v;
    }
    if let Some(v) = req.rain_intensity_now_in_hr {
        hypo.rain_intensity_now_in_hr = Some(v);
    }
    if let Some(v) = req.forecast_in {
        hypo.forecast_in = Some(v);
    }
    if let Some(v) = req.rain_tomorrow_prob_pct {
        hypo.rain_tomorrow_prob_pct = Some(v);
    }
    if let Some(v) = req.rain_next_4h_in {
        hypo.rain_next_4h_in = Some(v);
    }
    if let Some(v) = req.wind_max_today_mph {
        hypo.wind_max_today_mph = v;
    }
    if let Some(v) = req.temp_max_3day_f {
        hypo.temp_max_3day_f = v;
    }
    if let Some(v) = req.rain_3day_weighted_in {
        hypo.rain_3day_weighted_in = Some(v);
    }

    // The operator's configured skip thresholds, read from the hot policy
    // so the What-If traces match the production ladder as of the last
    // save, not as of boot.
    let policy = st.policy.load_full();
    let p = policy.skip_rules.clone();
    let baseline = decide_traced(&base, &p);
    let mut hypothetical = decide_traced(&hypo, &p);

    // Optional ad-hoc script test: augment-only, same boundary as the
    // live engine, consulted for both normal and heat-extended runs.
    if let Some(src) = req.test_script.as_ref().filter(|s| !s.trim().is_empty()) {
        if matches!(hypothetical.verdict.as_str(), "run" | "run_extended") {
            use crate::config::schema::ScriptRule;
            use crate::engine::scripting::CompiledScripts;
            let scripts = CompiledScripts::compile(&[ScriptRule {
                id: "test".into(),
                name: "Custom rule".into(),
                enabled: true,
                script: src.clone(),
            }]);
            if let Some(us) = scripts.apply_user_skip(&hypo) {
                hypothetical.verdict = "skip".into();
                (hypothetical.reason, hypothetical.reason_text) =
                    Text::from(us.reason.as_str()).fields();
                // P1: this custom test rule decided the hypothetical; mirror its id
                // into the trace's reason_code. The metric is user-defined, so no
                // canonical engine operands (value/threshold/unit_kind stay None).
                hypothetical.reason_code = us.id.clone();
                // An earlier heat/override rung may have shaped a run, but
                // the script now decides the hold. The trace has one winner.
                for rule in &mut hypothetical.rules {
                    if rule.outcome == "fired" && rule.overridden_by.is_none() {
                        rule.overridden_by = Some(us.id.clone());
                        rule.overridden_detail = Some(hypothetical.reason.clone());
                        rule.overridden_text = hypothetical.reason_text.clone();
                        Text::add(
                            &mut rule.detail,
                            &mut rule.detail_text,
                            "; watering skipped by test script",
                        );
                    }
                }
                hypothetical.rules.push(crate::model::RuleEval {
                    id: us.id,
                    label: us.name,
                    category: "script".into(),
                    detail: "your test rule".into(),
                    outcome: "fired".into(),
                    verdict: Some("skip".into()),
                    ..Default::default()
                });
            }
        }
    }

    let result = crate::model::SimResult {
        baseline,
        hypothetical,
    };
    Json(result.for_household(policy.units))
}

/// Live count of non-browser consumers on the irrigation stream plus
/// the epoch of the most recent connect. The Home Assistant integration
/// is the only steady-state non-Mozilla SSE client, so this doubles as
/// its liveness signal in /api/v1/health's `ha` block.
pub static INTEGRATION_STREAMS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
pub static LAST_INTEGRATION_STREAM_EPOCH: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(0);

/// Decrements the live-stream gauge when the SSE connection drops (the
/// stream and its closures are dropped by axum on disconnect).
struct IntegrationStreamGuard;
impl Drop for IntegrationStreamGuard {
    fn drop(&mut self) {
        INTEGRATION_STREAMS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

async fn stream(
    State(store): State<Arc<IrrigationStore>>,
    headers: axum::http::HeaderMap,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let is_integration = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|ua| !ua.starts_with("Mozilla"))
        .unwrap_or(true);
    let guard = is_integration.then(|| {
        INTEGRATION_STREAMS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        LAST_INTEGRATION_STREAM_EPOCH.store(
            chrono::Utc::now().timestamp(),
            std::sync::atomic::Ordering::Relaxed,
        );
        IntegrationStreamGuard
    });
    let rx = store.subscribe();
    let s = WatchStream::new(rx).map(move |snap| {
        let _hold = &guard;
        let payload = serde_json::to_string(&(*snap).clone().for_the_household())
            .unwrap_or_else(|_| "{}".into());
        Ok(Event::default().event("snapshot").data(payload))
    });
    Sse::new(s).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

/// What to do, named by `kind`. Tagged enum keeps the JSON
/// payload self-describing and lets the handler route via match.
#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "WateringAction"))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    /// Run one zone. Dispatches through the
    /// ControllerRegistry's default controller (native deploys, or any
    /// deploy with configured controllers); legacy HA-only deploys fall
    /// back to the opensprinkler integration's `run` service. Server
    /// clamps to <=7200s (2 hours) defensively; the mobile UI also caps
    /// at 120 min, but a buggy client or a hostile request shouldn't be
    /// able to leak large durations into the lawn.
    Run {
        /// The `slug` of the zone.
        zone: String,
        /// How long; more than 7200 counts as 7200.
        seconds: u32,
    },
    /// Stop one zone now.
    Stop {
        /// The `slug` of the zone.
        zone: String,
    },
    /// Stop every zone.
    StopAll,
    /// Change a limit of the skip rules.
    /// Writes `engine.skip_rules`, the same field Settings > Skip rules
    /// writes. On a Home Assistant deployment whose matching `input_number`
    /// helper has not been adopted yet it still writes that helper, because
    /// until then that is what the engine reads.
    SetThreshold {
        /// `max_wind_mph`, `min_temp_f` or `rain_skip_in`.
        key: String,
        /// 0 to 50 for the wind, 20 to 70 for the temperature, 0 to 10 for the rain.
        value: f64,
    },
    /// Switch the pause or the dry run. Writes LocalSky's own
    /// control store, or the matching `input_boolean` on a Home Assistant
    /// deployment that has not adopted it yet.
    Toggle {
        /// `irrigation_pause` or `irrigation_dry_run`.
        key: String,
        on: bool,
    },
    /// Pause the watering until this time; 0 ends the pause. Honored by
    /// skip_logic::evaluate as a hard skip until the timestamp passes.
    /// Pass 0 to clear (or use ClearPauseUntil). Requires a persistence DB,
    /// or, before adoption on a Home Assistant deployment, the
    /// input_datetime.irrigation_pause_until helper.
    SetPauseUntil {
        /// Unix seconds.
        epoch: i64,
    },
    /// End the pause.
    ClearPauseUntil,
    /// Decide tomorrow by hand.
    /// "none" returns to skip_logic auto. LocalSky expires it at local
    /// midnight itself; the Home Assistant midnight automation that used to
    /// reset the input_select is no longer part of it.
    SetOverrideTomorrow {
        /// `run`, `skip`, or `none` to let the rules decide.
        mode: String,
    },
    /// Decide every day by hand, until this is changed. No nightly reset.
    /// "run" forces watering past the skip conditions; "skip" force-skips;
    /// "auto" follows the engine.
    SetGlobalOverride {
        /// `run`, `skip`, or `auto` to let the rules decide.
        mode: String,
    },
    /// Decide every day for one zone, which goes before the setting for all zones.
    /// A zone override beats the global one; "auto" clears it so the zone
    /// falls back to the global override / engine verdict.
    SetZoneOverride {
        /// The `slug` of the zone.
        zone: String,
        /// `run`, `skip`, or `auto` to clear it, so that the setting for all zones
        /// counts again.
        mode: String,
    },
}

/// Map a zone slug to the binary_sensor.*_station_running entity ID
/// that opensprinkler / script.os_zone_toggle expects. Anchored to
/// the four physical stations; unknown slugs return None and the
/// handler returns 400.
fn running_sensor(zone: &str, prefix: &str) -> Option<String> {
    // Accept any safe slug (lowercase alnum + underscore) so the endpoint
    // works for any configured zone set, while still rejecting arbitrary
    // entity-id injection. `prefix` is the operator's controller entity
    // prefix (config-driven; default "opensprinkler").
    if zone.is_empty()
        || !zone
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return None;
    }
    Some(format!("binary_sensor.{prefix}_{zone}_station_running"))
}

/// Defensive cap on Action::Run duration. The mobile UI caps at 120 min;
/// the server clamps at the same level so a buggy client or hostile
/// request can't drown the lawn.
use crate::controllers::dispatch::{
    self, Arm, Dispatcher, RunOutcome, RunRequest, Source, StopScope,
};
use crate::controllers::guard::RUN_SECONDS_MAX;

/// State for the POST /action handler.
///
/// Every control write lands in LocalSky's own store, the one the engine
/// reads it back from, on both deployment paths. The Home Assistant helpers
/// that once held these values are neither read nor written (0.9.0).
#[derive(Clone)]
struct ActionState {
    source: SnapshotSource,
    /// Native control store. `None` when no persistence DB is mounted; a
    /// native pause/override write then returns 503 rather than silently
    /// dropping (a dropped pause = unexpected watering).
    control: Option<IrrigationControlStore>,
    /// HA controller entity prefix (config-driven; default "opensprinkler").
    sprinkler_prefix: String,
    /// Sink for an adopted threshold: `engine.skip_rules` is where the value
    /// lives once the matching `input_number` is retired.
    cfg_store: Arc<crate::config_files::FileConfigStore>,
    /// The live policy, for swapping a rebuilt one in after a threshold
    /// write so the change is live on the next tick.
    watering_policy: Arc<arc_swap::ArcSwap<crate::refresher::WateringPolicy>>,
    /// Zone dispatch through the controller registry; None in demo mode.
    dispatch: Option<DispatchState>,
}

/// Write one adopted threshold into `engine.skip_rules` and make it live.
///
/// Held under the config store's read-modify-write guard, the same one PUT
/// /api/config and the tuning apply take, so a slider and a settings save
/// cannot clobber each other. The rebuilt policy is swapped in on success so
/// the new threshold decides on the next tick rather than after a restart.
async fn config_threshold_action(
    st: &ActionState,
    key: &str,
    value: f64,
) -> (StatusCode, Json<Value>) {
    let Some((lo, hi)) = crate::ha_adopt::threshold_range(key) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("unknown threshold: {key}") })),
        );
    };
    if !value.is_finite() || value < lo || value > hi {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("{key} must be between {lo} and {hi}"),
            })),
        );
    }
    let _guard = st.cfg_store.begin_write().await;
    let mut cfg = match crate::ports::config_store::ConfigStore::load(&*st.cfg_store).await {
        Ok(c) => c,
        Err(e) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": format!("config unavailable: {e}") })),
            );
        }
    };
    match key {
        "max_wind_mph" => cfg.engine.skip_rules.max_wind_mph = value,
        "min_temp_f" => cfg.engine.skip_rules.min_temp_f = value,
        "rain_skip_in" => cfg.engine.skip_rules.rain_skip_in = value,
        _ => unreachable!("threshold_range gates the key"),
    }
    if let Err(e) = crate::ports::config_store::ConfigStore::save(&*st.cfg_store, &cfg).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("config save failed: {e}") })),
        );
    }
    st.watering_policy.store(Arc::new(
        crate::refresher::WateringPolicy::from_config(&cfg).with_ledger(&st.cfg_store.ledger()),
    ));
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "source": "config", "key": key, "value": value })),
    )
}

/// Write one adopted toggle (pause / dry-run) into LocalSky's control store.
async fn control_toggle_action(
    control: &Option<IrrigationControlStore>,
    key: &str,
    on: bool,
) -> (StatusCode, Json<Value>) {
    let Some(cs) = control else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "control state unavailable (no persistence DB mounted)" })),
        );
    };
    let res = match key {
        "irrigation_pause" => cs.set_paused(on).await,
        "irrigation_dry_run" => cs.set_dry_run(on).await,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("unknown toggle: {key}") })),
            );
        }
    };
    match res {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "source": "native", "key": key, "on": on })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(operation_error(&e, "irrigation.control_toggle_action")),
        ),
    }
}

/// Handle the native (no-HA) vacation pause + one-day override by writing
/// local persisted state instead of calling HA helpers. Only reached for
/// the three control actions on a native deploy; all other actions stay on
/// the HA path.
async fn native_control_action(
    control: &Option<IrrigationControlStore>,
    body: Action,
) -> (StatusCode, Json<Value>) {
    let Some(cs) = control else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "control state unavailable (no persistence DB mounted)" })),
        );
    };
    let result: Result<Value, String> = match body {
        Action::SetPauseUntil { epoch } => {
            let epoch = epoch.max(0);
            cs.set_pause_until(epoch)
                .await
                .map(|_| json!({ "ok": true, "source": "native", "pause_until_epoch": epoch }))
                .map_err(|e| e.to_string())
        }
        Action::ClearPauseUntil => cs
            .set_pause_until(0)
            .await
            .map(|_| json!({ "ok": true, "source": "native", "cleared": true }))
            .map_err(|e| e.to_string()),
        Action::SetOverrideTomorrow { mode } => match mode.as_str() {
            "none" | "skip" | "run" => cs
                .set_override_tomorrow(mode.clone())
                .await
                .map(|_| json!({ "ok": true, "source": "native", "mode": mode }))
                .map_err(|e| e.to_string()),
            _ => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("invalid override mode: {mode}") })),
                );
            }
        },
        Action::SetGlobalOverride { mode } => match mode.as_str() {
            "auto" | "skip" | "run" => cs
                .set_global_override(mode.clone())
                .await
                .map(|_| json!({ "ok": true, "source": "native", "mode": mode }))
                .map_err(|e| e.to_string()),
            _ => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("invalid override mode: {mode}") })),
                );
            }
        },
        Action::SetZoneOverride { zone, mode } => {
            // Same slug allow-list as running_sensor: reject entity-id injection.
            let safe = !zone.is_empty()
                && zone
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            if !safe {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("invalid zone slug: {zone}") })),
                );
            }
            match mode.as_str() {
                "auto" | "skip" | "run" => cs
                    .set_zone_override(zone.clone(), mode.clone())
                    .await
                    .map(|_| json!({ "ok": true, "source": "native", "zone": zone, "mode": mode }))
                    .map_err(|e| e.to_string()),
                _ => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": format!("invalid override mode: {mode}") })),
                    );
                }
            }
        }
        // native_control_action is only called for the control variants; any
        // other variant is a programming error.
        _ => unreachable!("native_control_action called with non-control action"),
    };
    match result {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e })),
        ),
    }
}

/// Routing decision for zone Run/Stop/StopAll: dispatch through the
/// ControllerRegistry whenever the deploy is native OR a default
/// controller is configured (the registry adapters are what the
/// schedulers use, so manual taps behave exactly like scheduled runs).
/// Only legacy HA deploys with no configured controllers fall back to
/// HA service calls. Pure so the decision is unit-testable.
fn route_via_registry(source: SnapshotSource, has_default_controller: bool) -> bool {
    source == SnapshotSource::Native || has_default_controller
}

/// Safe error payload shared by history, control and tuning boundaries.
fn operation_error(error: &(dyn std::error::Error + 'static), operation: &'static str) -> Value {
    let failure = crate::diagnostics::from_error(error, operation);
    tracing::error!(%failure, operation, "irrigation API operation failed");
    json!({ "error": failure.message, "diagnostic": crate::failure::FailureRecord::now(failure) })
}

fn controller_context(
    mut response: (StatusCode, Json<Value>),
    controller: &str,
    zone: &str,
) -> (StatusCode, Json<Value>) {
    response.1 .0["controller_id"] = json!(controller);
    response.1 .0["zone"] = json!(zone);
    tracing::warn!(controller, zone, diagnostic = %response.1.0["diagnostic"], "controller action failed");
    response
}

/// Map a ControllerError to an HTTP response for the action endpoint.
///
/// Every failure except an unknown zone and an unsupported operation used
/// to collapse into one 502, so a revoked vendor credential, an exhausted
/// daily request budget, and a vendor rejecting the zone id were a single
/// indistinguishable status with no way to tell them apart from the
/// client. Each class now carries its own status, and the body carries a
/// stable `code` so a client never has to key on the status at all.
///
/// A vendor credential failure answers 424, NOT 401. 401 on any LocalSky
/// endpoint is the deploy's OWN auth outcome, and the shipped Home
/// Assistant integration reacts to one by invalidating its stored LocalSky
/// token and starting a reauthentication flow. Answering 401 because a
/// Rachio key was revoked would send that integration into a reauth loop
/// against a token that was never the problem.
///
/// `rate_limit_remaining` is what the controller's LAST RESPONSE reported,
/// from `IrrigationController::rate_limit_remaining`; null when that
/// response carried no number (never a zero sentinel). `mapped_zone_slugs`
/// is the controller's zone map keys, from
/// `IrrigationController::mapped_zone_slugs`, which the unknown-zone body
/// carries so a slug mismatch is visible from the error alone.
fn controller_error_response(
    e: ControllerError,
    rate_limit_remaining: Option<String>,
    mapped_zone_slugs: Vec<String>,
) -> (StatusCode, Json<Value>) {
    let status = match &e {
        ControllerError::Held(_) => StatusCode::SERVICE_UNAVAILABLE,
        ControllerError::ZoneUnknown(_) => StatusCode::BAD_REQUEST,
        ControllerError::Unsupported(_) => StatusCode::NOT_IMPLEMENTED,
        ControllerError::AuthFailed(_) => StatusCode::FAILED_DEPENDENCY,
        ControllerError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
        ControllerError::Offline
        | ControllerError::Remote(_)
        | ControllerError::Transport(_)
        | ControllerError::Init(_) => StatusCode::BAD_GATEWAY,
    };
    // Stable discriminator so a client branches on this rather than on the
    // status, which is what made the old 502 collapse unreadable and what
    // makes 401-vs-424 a trap for anyone who guesses.
    let code = match &e {
        ControllerError::Held(_) => "watering_held",
        ControllerError::ZoneUnknown(_) => "zone_unknown",
        ControllerError::Unsupported(_) => "controller_unsupported",
        ControllerError::AuthFailed(_) => "controller_auth_failed",
        ControllerError::RateLimited(_) => "controller_rate_limited",
        ControllerError::Offline
        | ControllerError::Remote(_)
        | ControllerError::Transport(_)
        | ControllerError::Init(_) => "controller_unreachable",
    };
    // "zone unknown: front_yard" named the zone but never said what the
    // miss MEANS or what fixes it, and it is the next-most-likely failure
    // once a bad station value stops overwriting a scanned zone map.
    let message = match &e {
        ControllerError::ZoneUnknown(zone) => {
            format!("zone \"{zone}\" is not mapped to a zone on this controller")
        }
        other => other.to_string(),
    };
    let mut body = json!({ "error": message, "code": code,
        "diagnostic": { "at_epoch": chrono::Utc::now().timestamp(), "failure": e.diagnostic() }
    });
    match &e {
        ControllerError::ZoneUnknown(zone) => {
            // Nothing on this controller is wired to this zone. The one
            // remedy is to say which of the controller's zones it is;
            // the editor's station field is where that lives, and it now
            // lists them for the kinds that can be asked. The old advice to
            // RENAME the zone until its slug matched a vendor-named map key
            // is gone: the slug is a permanent key (history, entity ids,
            // retained MQTT topics), so renaming to fix a binding trades one
            // broken thing for a worse one. Deliberately no fuzzy name
            // matching in the lookup itself: guessing which valve the user
            // meant risks opening the wrong one.
            let hint = if mapped_zone_slugs.is_empty() {
                format!(
                    "Nothing on this controller is bound to \"{zone}\" yet. Open Settings, \
                     then Zones, edit this zone, and set Controller station to the \
                     controller's own zone. Where the controller can be asked, that field \
                     lists its zones by name."
                )
            } else {
                format!(
                    "This controller can currently fire: {}. Your zone's slug is \"{zone}\", \
                     which is not one of them, and the lookup is exact. Open Settings, then \
                     Zones, edit this zone, and set Controller station to the controller's \
                     own zone; where the controller can be asked, that field lists them by \
                     name. Do not rename the zone to match: a zone's slug is permanent \
                     because its history and its Home Assistant entities are stored under it.",
                    mapped_zone_slugs.join(", ")
                )
            };
            body["mapped_zones"] = json!(mapped_zone_slugs);
            body["hint"] = json!(hint);
        }
        ControllerError::RateLimited(_) => {
            let hint = match rate_limit_remaining.as_deref() {
                Some(n) => format!(
                    "The controller's cloud last reported {n} API requests left for today. \
                     A longer poll interval on the controller spends fewer of them."
                ),
                None => "The controller's cloud is refusing further requests for now. \
                         A longer poll interval on the controller spends fewer of them."
                    .to_string(),
            };
            body["rate_limit_remaining"] = json!(rate_limit_remaining);
            body["hint"] = json!(hint);
        }
        ControllerError::AuthFailed(_) => {
            body["hint"] = json!(
                "The controller rejected the credential. This is the controller's own \
                 credential, not your LocalSky login. Re-enter it under Settings, then \
                 Devices: open the controller with Edit, and use Scan zones to check it."
            );
        }
        _ => {}
    }
    (status, Json(body))
}

fn no_controller() -> (StatusCode, Json<Value>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(
            json!({ "error": "no irrigation controller configured; add one in Settings (or localsky.toml [controllers]) to run zones" }),
        ),
    )
}

/// Stop one zone, wherever `Dispatcher::stop_zone` finds it open.
async fn stop_zone(d: &DispatchState, zone: &str) -> (StatusCode, Json<Value>) {
    // On a controller with no per-zone stop (Rachio-class clouds)
    // this zone-stop is a DEVICE-WIDE stop: every running zone on
    // the device stops. The response carries the scope so the
    // client's toast can say what really happened.
    let dispatcher = Dispatcher::new(
        d.registry.zone_locks(),
        d.runs.as_ref(),
        d.active_runs.as_ref(),
    );
    let policy = d.policy.load_full();
    let configured = policy.controller_id_for(zone);
    let now = chrono::Utc::now().timestamp();
    let mut stopped = Vec::new();
    for (controller, answer) in dispatcher
        .stop_zone(&d.registry, configured, zone, now)
        .await
    {
        match answer {
            Ok(scope) => stopped.push((controller, scope)),
            // A valve that may be open is what the person has to know.
            Err(e) => {
                return controller_context(
                    controller_error_response(
                        e,
                        controller.rate_limit_remaining(),
                        controller.mapped_zone_slugs(),
                    ),
                    controller.id(),
                    zone,
                )
            }
        }
    }
    if stopped.is_empty() {
        return no_controller();
    }
    let ids: Vec<&str> = stopped.iter().map(|(c, _)| c.id()).collect();
    let device_wide = stopped.iter().any(|(_, scope)| *scope == StopScope::Device);
    let mut body = json!({
        "ok": true,
        "dispatched": format!("controller:{}", ids.join(",")),
        "stopped": zone,
        "scope": if device_wide { "device" } else { "zone" },
        // Same readback lag as Run: a stop is accepted long
        // before a throttled cloud poll reports it.
        "confirm_within_s": stopped.iter().filter_map(|(c, _)| c.status_poll_interval_s()).max(),
    });
    if device_wide {
        body["note"] = json!(
            "This controller cannot stop a single zone; all watering on the device was stopped."
        );
    }
    (StatusCode::OK, Json(body))
}

async fn registry_zone_action(
    dispatch: Option<&DispatchState>,
    body: Action,
) -> (StatusCode, Json<Value>) {
    let Some(d) = dispatch else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(
                json!({ "error": "controller dispatch unavailable (controller registry not initialized; is the persistence DB mounted?)" }),
            ),
        );
    };
    // The zone's own controller for a run; any controller at all for Stop
    // All, which stops every registered one below.
    let controller = match &body {
        Action::Run { zone, .. } => d.registry.for_zone(d.policy.load().controller_id_for(zone)),
        Action::Stop { zone } => return stop_zone(d, zone).await,
        _ => d.registry.default(),
    };
    let Some(controller) = controller else {
        return no_controller();
    };
    match body {
        Action::Run { zone, seconds } => {
            let now_epoch = chrono::Utc::now().timestamp();
            let dispatcher = Dispatcher::new(
                d.registry.zone_locks(),
                d.runs.as_ref(),
                d.active_runs.as_ref(),
            );
            let cap_s = dispatch::ceiling_for_zone(&d.policy.load(), &zone);
            match dispatcher
                .run(RunRequest {
                    session_id: crate::persistence::watering_commands::new_session_id(),
                    zone: &zone,
                    zone_name: &zone,
                    controller: &controller,
                    seconds,
                    source: Source::Manual,
                    ceiling_s: Some(cap_s),
                    arm: Arm::ThisRun,
                    record_row: true,
                    cycle: None,
                    // The caller sees the error in the response.
                    push: None,
                    now_epoch,
                })
                .await
            {
                RunOutcome::Dispatched {
                    handle, seconds, ..
                } => (
                    StatusCode::OK,
                    Json(json!({
                        "ok": true,
                        "dispatched": format!("controller:{}", handle.controller_id),
                        "zone": zone,
                        "seconds": seconds,
                        // How long this controller can take to REPORT the
                        // change (null when it reads state on demand). The
                        // UI's confirm window is shorter than a throttled
                        // cloud poll, so without this a perfectly accepted
                        // run reads as a controller that never answered.
                        "confirm_within_s": controller.status_poll_interval_s(),
                    })),
                ),
                RunOutcome::Refused(usage) => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({
                        "error": crate::controllers::ceiling::refusal_reason(usage),
                        "used_s": usage.used_s,
                        "cap_s": usage.cap_s,
                    })),
                ),
                RunOutcome::Failed { error, .. } => controller_context(
                    controller_error_response(
                        error,
                        controller.rate_limit_remaining(),
                        controller.mapped_zone_slugs(),
                    ),
                    controller.id(),
                    &zone,
                ),
            }
        }
        Action::StopAll => {
            let now = chrono::Utc::now().timestamp();
            let report = Dispatcher::new(
                d.registry.zone_locks(),
                d.runs.as_ref(),
                d.active_runs.as_ref(),
            )
            .stop_all(&d.registry, now)
            .await;
            if report.none_confirmed() {
                let detail = report
                    .failed
                    .iter()
                    .map(|(id, e)| format!("{id}: {e}"))
                    .collect::<Vec<_>>()
                    .join("; ");
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({
                        "error": format!("no controller confirmed the stop ({detail}); their shutoff deadlines stay armed and the reaper keeps retrying"),
                        "failed": report.failed.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                    })),
                );
            }
            (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "dispatched": format!("controller:{}", report.confirmed.join(",")),
                    "stopped": "all",
                    "confirmed": report.confirmed,
                    "failed": report.failed.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                    "confirm_within_s": controller.status_poll_interval_s(),
                })),
            )
        }
        // Only the three zone-action variants reach this fn, and Stop has
        // been answered above.
        _ => unreachable!("registry_zone_action called with non-zone action"),
    }
}

/// Stop, Stop All and a pause end a morning under way as well.
fn ends_the_morning(body: &Action) -> bool {
    match body {
        Action::Stop { .. } | Action::StopAll => true,
        Action::SetPauseUntil { epoch } => *epoch > chrono::Utc::now().timestamp(),
        Action::Toggle { key, on } => key == "irrigation_pause" && *on,
        _ => false,
    }
}

async fn action(
    State(st): State<ActionState>,
    Json(body): Json<Action>,
) -> (StatusCode, Json<Value>) {
    if !ends_the_morning(&body) {
        return carry_out(st, body).await;
    }
    // Flag the dispatch gate before routing, so the scheduler abandons
    // remaining segments regardless of which backend executes the stop.
    dispatch_gate::request_stop();
    // In a task of its own: a browser that goes away drops this handler, and
    // the plan of the morning must be closed after the valves all the same.
    let task = tokio::spawn(async move {
        let runs = st.dispatch.as_ref().and_then(|d| d.runs.clone());
        let (status, Json(mut answer)) = carry_out(st, body).await;
        if let Some(unsaved) = smart_morning::call_off(runs.as_ref()).await {
            let note = match answer["note"].as_str() {
                Some(note) => format!("{note} {unsaved}"),
                None => unsaved.to_string(),
            };
            answer["note"] = json!(note);
        }
        (status, Json(answer))
    });
    task.await.unwrap_or_else(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(operation_error(&e, "irrigation stop")),
        )
    })
}

async fn carry_out(st: ActionState, body: Action) -> (StatusCode, Json<Value>) {
    // Zone run/stop dispatch through the controller registry (native
    // deploys, or any deploy with configured controllers).
    if matches!(
        body,
        Action::Run { .. } | Action::Stop { .. } | Action::StopAll
    ) {
        let has_default = st
            .dispatch
            .as_ref()
            .map(|d| d.registry.default().is_some())
            .unwrap_or(false);
        if route_via_registry(st.source, has_default) {
            // In a task of its own: a browser that goes away drops this
            // handler, and a valve command must not end halfway with it.
            let dispatch = st.dispatch.clone();
            let task =
                tokio::spawn(async move { registry_zone_action(dispatch.as_ref(), body).await });
            return task.await.unwrap_or_else(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(operation_error(&e, "irrigation zone action")),
                )
            });
        }
    }

    // Sticky global/zone overrides are always LocalSky-native (their own
    // sqlite), independent of source: route them to local state whenever a
    // store is mounted (standalone, or HA mode with a persistence DB). This
    // is what makes the new override surface work even on an HA-source deploy.
    if st.control.is_some()
        && matches!(
            body,
            Action::SetGlobalOverride { .. } | Action::SetZoneOverride { .. }
        )
    {
        return native_control_action(&st.control, body).await;
    }

    // The pause, the one-day override, the two toggles and the three
    // thresholds are LocalSky's own on every deployment path (0.9.0 removed
    // the Home Assistant helpers behind them). A control with no persistence
    // database mounted answers 503 rather than dropping the write.
    match &body {
        Action::SetPauseUntil { .. }
        | Action::ClearPauseUntil
        | Action::SetOverrideTomorrow { .. } => {
            return native_control_action(&st.control, body).await;
        }
        Action::Toggle { key, on } => {
            return control_toggle_action(&st.control, key, *on).await;
        }
        Action::SetThreshold { key, value } => {
            return config_threshold_action(&st, key, *value).await;
        }
        _ => {}
    }

    let client = match HaClient::from_env() {
        Ok(c) => c,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("ha client init failed: {e}") })),
            );
        }
    };

    let result: Result<Value, String> = match body {
        Action::Run { zone, seconds } => {
            let Some(eid) = running_sensor(&zone, &st.sprinkler_prefix) else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("unknown zone: {zone}") })),
                );
            };
            let clamped = seconds.min(RUN_SECONDS_MAX).max(1);
            if clamped != seconds {
                tracing::warn!(
                    "irrigation::Run clamped seconds {} -> {} (max {})",
                    seconds,
                    clamped,
                    RUN_SECONDS_MAX
                );
            }
            // Public opensprinkler integration service (prefix-driven
            // entity), replacing the old private script.os_zone_toggle.
            client
                .call_service(
                    "opensprinkler",
                    "run",
                    &json!({ "entity_id": eid, "run_seconds": clamped }),
                )
                .await
                .map(|_| json!({ "ok": true, "fired": "opensprinkler.run", "zone": zone, "seconds": clamped }))
                .map_err(|e| e.to_string())
        }
        Action::Stop { zone } => {
            let Some(eid) = running_sensor(&zone, &st.sprinkler_prefix) else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("unknown zone: {zone}") })),
                );
            };
            client
                .call_service("opensprinkler", "stop", &json!({ "entity_id": eid }))
                .await
                .map(|_| json!({ "ok": true, "fired": "opensprinkler.stop", "zone": zone }))
                .map_err(|e| e.to_string())
        }
        Action::StopAll => {
            // The opensprinkler integration stops ALL stations when its
            // stop service targets the controller-level switch (the same
            // `switch.<prefix>_enabled` entity the refresher reads for
            // master enable). Replaces the old private script.os_stop_all.
            let eid = format!("switch.{}_enabled", st.sprinkler_prefix);
            client
                .call_service("opensprinkler", "stop", &json!({ "entity_id": eid }))
                .await
                .map(|_| json!({ "ok": true, "fired": "opensprinkler.stop", "stopped": "all" }))
                .map_err(|e| e.to_string())
        }
        // Sticky overrides are native-only; they route to native_control_action
        // above whenever a store is mounted. Reaching the HA path means there's
        // no persistence DB to hold them.
        Action::SetGlobalOverride { .. } | Action::SetZoneOverride { .. } => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": "sticky override requires a persistence DB (none mounted)"
                })),
            );
        }
        // Answered before the Home Assistant path above.
        Action::SetThreshold { .. }
        | Action::Toggle { .. }
        | Action::SetPauseUntil { .. }
        | Action::ClearPauseUntil
        | Action::SetOverrideTomorrow { .. } => {
            unreachable!("control writes are answered natively before the HA path")
        }
    };

    match result {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": e }))),
    }
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct HistoryQuery {
    /// How many days back.
    /// Window size in days. History accepts 0 for all retained records;
    /// chart/accuracy readers retain their own bounded windows.
    #[serde(default = "default_days")]
    days: u32,
    /// `/history` only: leave out the rows from this second on. A page that
    /// has the newest rows asks for the older ones with it.
    before: Option<i64>,
}

fn default_days() -> u32 {
    30
}

/// The most days the history goes back, about a hundred years.
pub(super) const HISTORY_MAX_DAYS: u32 = 36_500;
/// The most days of decisions, and of the count of the right ones.
pub(super) const DECISIONS_MAX_DAYS: u32 = 365;

/// The rows of the last `days` days, 0 for all. `/history` answers with them,
/// and the first frame of the History page is drawn from them. `decisions`
/// reads the daily decisions as well, which only the daily log shows. Without
/// a run they are read too: they decide whether anything was ever recorded.
/// The plain reasons are in the household's `units`.
pub(crate) async fn read_history(
    conn: Database,
    days: u32,
    decisions: bool,
    units: crate::model::Units,
) -> Result<crate::history::types::HistoryWindow, Box<crate::failure::Failure>> {
    let now = chrono::Utc::now().timestamp();
    let from = if days == 0 {
        0
    } else {
        now.saturating_sub(i64::from(days.min(HISTORY_MAX_DAYS)) * 86400)
    };
    let rows = RunsStore::new(conn.clone())
        .window(from, now)
        .await
        .map_err(|e| {
            Box::new(crate::diagnostics::from_error(
                &e,
                "irrigation history window",
            ))
        })?;
    let listed = decisions || rows.is_empty();
    let mut runs: Vec<crate::history::types::RunRecord> =
        rows.into_iter().map(Into::into).collect();
    let mut daily = decisions_behind(&conn, &runs, listed, from, now).await?;
    if listed {
        let verdicts = crate::persistence::VerdictHistoryStore::new(conn)
            .window(from, now)
            .await
            .map_err(|e| {
                Box::new(crate::diagnostics::from_error(
                    &e,
                    "irrigation history window",
                ))
            })?;
        daily = crate::persistence::daily_irrigation::with_legacy_decisions(daily, verdicts);
    }
    take_reasons(&mut runs, &daily);
    if !listed {
        daily.clear();
    }
    Ok(crate::history::types::HistoryWindow {
        from_epoch: from,
        to_epoch: now,
        runs,
        daily,
    }
    .for_household(units))
}

/// The mornings' decisions of a window: all of them where they are listed, and
/// otherwise only when a skipped run names a value they may know more about.
async fn decisions_behind(
    conn: &Database,
    runs: &[crate::history::types::RunRecord],
    listed: bool,
    from: i64,
    now: i64,
) -> Result<Vec<crate::history::types::DailyDecision>, Box<crate::failure::Failure>> {
    let names_a_value = |run: &crate::history::types::RunRecord| {
        let reason = run.skip_reason.as_deref().unwrap_or_default();
        !Text::from_record(reason).beside().is_empty()
    };
    if !listed && !runs.iter().any(names_a_value) {
        return Ok(Vec::new());
    }
    crate::persistence::daily_irrigation::DailyIrrigationStore::new(conn.clone())
        .window(from, now)
        .await
}

/// A skipped run stores the words of the morning's decision. That decision
/// knows their values, and whether they are the owner's own.
fn take_reasons(
    runs: &mut [crate::history::types::RunRecord],
    daily: &[crate::history::types::DailyDecision],
) {
    let texts: std::collections::HashMap<&str, &Text> = daily
        .iter()
        .flat_map(|day| &day.zones)
        .filter(|zone| !zone.reason_text.is_empty())
        .map(|zone| (zone.reason.as_str(), &zone.reason_text))
        .collect();
    for run in runs {
        let text = run.skip_reason.as_deref().and_then(|r| texts.get(r));
        if let Some(text) = text {
            run.skip_reason_text = (*text).clone();
        }
    }
}

async fn history_window(
    State(state): State<HistoryState>,
    Query(q): Query<HistoryQuery>,
) -> impl IntoResponse {
    let units = state.policy.load().units;
    match read_history(state.conn, q.days, true, units).await {
        Ok(mut window) => {
            if let Some(before) = q.before {
                window.to_epoch = window.to_epoch.min(before);
                window.runs.retain(|r| r.start_epoch < before);
                window.daily.retain(|d| d.epoch < before);
            }
            (
                StatusCode::OK,
                Json(serde_json::to_value(window).unwrap_or_default()),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(
                json!({ "error": e.message, "diagnostic": crate::failure::FailureRecord::now(*e) }),
            ),
        ),
    }
}

async fn decisions_window(
    State(state): State<HistoryState>,
    Query(q): Query<HistoryQuery>,
) -> impl IntoResponse {
    let days = q.days.clamp(1, DECISIONS_MAX_DAYS);
    let now = chrono::Utc::now().timestamp();
    let from = now - (days as i64) * 86400;
    match crate::persistence::VerdictHistoryStore::new(state.conn)
        .window(from, now)
        .await
    {
        Ok(rows) => (
            StatusCode::OK,
            Json(
                serde_json::to_value(crate::history::types::DecisionWindow {
                    from_epoch: from,
                    to_epoch: now,
                    decisions: household_decisions(rows, state.policy.load().units),
                })
                .unwrap_or_default(),
            ),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(operation_error(&e, "irrigation.decisions_window")),
        ),
    }
}

/// Stored decisions with their sentences in the household's units.
pub(crate) fn household_decisions(
    rows: Vec<crate::persistence::verdict_history::VerdictRow>,
    units: crate::model::Units,
) -> Vec<crate::history::types::DecisionRecord> {
    let records: Vec<crate::history::types::DecisionRecord> =
        rows.into_iter().map(Into::into).collect();
    records.for_household(units)
}

/// The forecast-accuracy scoreboard for the last `?days=N` (default 30,
/// cap 365). One row per local day pairing the morning verdict with the rain
/// that actually fell, plus the honest matched/scored tally.
async fn accuracy(
    State(state): State<HistoryState>,
    Query(q): Query<HistoryQuery>,
) -> impl IntoResponse {
    let days = q.days.clamp(1, DECISIONS_MAX_DAYS);
    let now = chrono::Utc::now().timestamp();
    let from = now - (days as i64) * 86400;
    let store = crate::persistence::verdict_history::VerdictHistoryStore::new(state.conn);
    match store.accuracy_window(from, now).await {
        Ok(res) => (
            StatusCode::OK,
            Json(
                serde_json::to_value(res.for_household(state.policy.load().units))
                    .unwrap_or_default(),
            ),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(operation_error(&e, "irrigation.accuracy")),
        ),
    }
}

/// What to export.
/// `?format=csv` (default) streams the run/skip events as CSV; `?format=json`
/// returns the full `{runs, decisions}` structured export. `?days=N` bounds the
/// window (default 365, max `EXPORT_MAX_DAYS`). Served under the same gated history routes.
#[derive(Debug, serde::Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub(super) struct ExportQuery {
    /// How many days back.
    #[serde(default = "default_export_days")]
    days: u32,
    /// `csv` or `json`.
    #[serde(default = "default_export_format")]
    format: String,
}
fn default_export_days() -> u32 {
    365
}
fn default_export_format() -> String {
    "csv".to_string()
}

/// Minimal RFC 4180 CSV field escaping: quote when the value contains a comma,
/// quote, or newline, doubling embedded quotes.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// The run/skip events as CSV: enough columns to explain a water bill.
/// Who commanded the run, through which controller, which segment of a
/// cycle it was, how deep it went and how much the meter saw.
fn runs_csv(runs: &[crate::history::types::RunRecord]) -> String {
    // Enough columns to explain a water bill: who commanded the run,
    // through which controller, which segment of a cycle it was, how deep
    // it went and how much the meter saw.
    let mut out = String::from(
        "timestamp_utc,zone,event,duration_s,reason,source,controller,status,cycle_index,cycle_count,applied_mm,volume_gal,note\n",
    );
    for r in runs {
        let ts = chrono::DateTime::from_timestamp(r.start_epoch, 0)
            .map(|d| d.to_rfc3339())
            .unwrap_or_default();
        let (event, reason) = match &r.skip_reason {
            Some(reason) => ("skip", reason.as_str()),
            None => ("run", ""),
        };
        let opt_u = |v: Option<u32>| v.map(|n| n.to_string()).unwrap_or_default();
        let opt_f = |v: Option<f64>| v.map(|n| format!("{n:.2}")).unwrap_or_default();
        out.push_str(&format!(
            "{ts},{},{event},{},{},{},{},{},{},{},{},{},{}\n",
            csv_field(&r.zone),
            r.duration_s,
            csv_field(reason),
            csv_field(&r.source),
            csv_field(r.controller_id.as_deref().unwrap_or("")),
            csv_field(&r.status),
            opt_u(r.cycle_index),
            opt_u(r.cycle_count),
            opt_f(r.applied_mm),
            opt_f(r.volume_gal),
            csv_field(r.note.as_deref().unwrap_or("")),
        ));
    }
    out
}

/// The history as a file. History's download carries the units the device chose
/// for itself, like the page it is on; any other caller gets the household's.
async fn export(
    State(state): State<HistoryState>,
    headers: HeaderMap,
    Query(q): Query<ExportQuery>,
) -> impl IntoResponse {
    let (conn, units) = (state.conn, state.policy.load().units);
    let days = q.days.clamp(1, crate::history::types::EXPORT_MAX_DAYS);
    let now = chrono::Utc::now().timestamp();
    let from = now - (days as i64) * 86400;
    // JSON error envelope like every other API error path (an integrator's
    // resp.json() error handler must never hit bare text here).
    let mut runs: Vec<crate::history::types::RunRecord> =
        match RunsStore::new(conn.clone()).window(from, now).await {
            Ok(rows) => rows.into_iter().map(Into::into).collect(),
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(operation_error(&e, "irrigation.export")),
                )
                    .into_response();
            }
        };
    match decisions_behind(&conn, &runs, false, from, now).await {
        Ok(daily) => take_reasons(&mut runs, &daily),
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(operation_error(&e, "irrigation.export")),
            )
                .into_response();
        }
    }
    let mut runs = runs.for_household(units);
    let decisions: Vec<crate::history::types::DecisionRecord> =
        match crate::persistence::VerdictHistoryStore::new(conn)
            .window(from, now)
            .await
        {
            Ok(rows) => household_decisions(rows, units),
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(operation_error(&e, "irrigation.export")),
                )
                    .into_response();
            }
        };

    if q.format.eq_ignore_ascii_case("json") {
        return (
            StatusCode::OK,
            [(
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"localsky-history.json\"",
            )],
            Json(json!({
                "from_epoch": from,
                "to_epoch": now,
                "runs": runs,
                "decisions": decisions,
            })),
        )
            .into_response();
    }

    // CSV of run/skip events: the portable "what watered when, and what got
    // skipped and why" log.
    if let Some(own) = crate::page_data::device_units(&headers).own {
        for run in &mut runs {
            if let Some(reason) = &mut run.skip_reason {
                *reason = Text::of(reason, &run.skip_reason_text).show(own);
            }
        }
    }
    let out = runs_csv(&runs);
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"localsky-history.csv\"",
            ),
        ],
        out,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_field_escapes_per_rfc4180() {
        assert_eq!(csv_field("back_yard"), "back_yard");
        // Comma -> quoted.
        assert_eq!(csv_field("Rain, then freeze"), "\"Rain, then freeze\"");
        // Embedded quote -> doubled + quoted.
        assert_eq!(csv_field("said \"skip\""), "\"said \"\"skip\"\"\"");
        // Newline -> quoted.
        assert_eq!(csv_field("a\nb"), "\"a\nb\"");
        assert_eq!(csv_field(""), "");
    }

    #[test]
    fn native_deploy_always_routes_registry() {
        // Even with no controller configured the native deploy must NOT
        // fall through to HA scripts (that's the every-tap-500s bug);
        // the registry path answers 503 with a clear message instead.
        assert!(route_via_registry(SnapshotSource::Native, false));
        assert!(route_via_registry(SnapshotSource::Native, true));
    }

    #[test]
    fn ha_deploy_with_controller_routes_registry() {
        assert!(route_via_registry(SnapshotSource::HomeAssistant, true));
    }

    #[test]
    fn legacy_ha_deploy_without_controller_keeps_ha_path() {
        assert!(!route_via_registry(SnapshotSource::HomeAssistant, false));
    }

    /// No zone map, the shape every non-cloud adapter reports.
    fn no_zones() -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn controller_errors_map_to_sensible_status() {
        let (s, _) =
            controller_error_response(ControllerError::ZoneUnknown("x".into()), None, no_zones());
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let (s, _) =
            controller_error_response(ControllerError::Unsupported("y".into()), None, no_zones());
        assert_eq!(s, StatusCode::NOT_IMPLEMENTED);
        // A VENDOR credential failure must never answer 401: that status is
        // this deploy's own auth outcome, and the Home Assistant integration
        // reacts to one by invalidating its LocalSky token and starting a
        // reauth loop over a token that was never at fault.
        let (s, Json(body)) = controller_error_response(
            ControllerError::http(401, None, "test controller authentication"),
            None,
            no_zones(),
        );
        assert_eq!(s, StatusCode::FAILED_DEPENDENCY);
        assert_ne!(s, StatusCode::UNAUTHORIZED);
        assert_eq!(body["code"], json!("controller_auth_failed"));
        let (s, _) = controller_error_response(
            ControllerError::http(429, None, "test controller request"),
            None,
            no_zones(),
        );
        assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
        // 502 stays for the failures that really are upstream or transport.
        for e in [
            ControllerError::Offline,
            ControllerError::http(500, Some("HTML"), "test controller request"),
            ControllerError::transport(crate::failure::Failure::new(
                crate::failure::FailureCode::Connection,
                "test controller connection",
            )),
            ControllerError::init(crate::failure::Failure::new(
                crate::failure::FailureCode::ClientBuild,
                "test controller initialization",
            )),
        ] {
            let (s, Json(body)) = controller_error_response(e, None, no_zones());
            assert_eq!(s, StatusCode::BAD_GATEWAY);
            assert_eq!(body["code"], json!("controller_unreachable"));
        }
    }

    /// Every error body carries a stable `code`, so a client branches on
    /// that rather than guessing which status a failure class maps to.
    #[test]
    fn every_error_body_carries_a_stable_code() {
        for (e, want) in [
            (
                ControllerError::Held("Restart required".into()),
                "watering_held",
            ),
            (ControllerError::ZoneUnknown("z".into()), "zone_unknown"),
            (
                ControllerError::Unsupported("op".into()),
                "controller_unsupported",
            ),
            (
                ControllerError::http(401, None, "test controller authentication"),
                "controller_auth_failed",
            ),
            (
                ControllerError::http(429, None, "test controller request"),
                "controller_rate_limited",
            ),
            (ControllerError::Offline, "controller_unreachable"),
        ] {
            let (_, Json(body)) = controller_error_response(e, None, no_zones());
            assert_eq!(body["code"], json!(want));
        }
    }

    /// The reporter's most likely remaining failure. The 400 has to show
    /// what the controller CAN fire, name the slug that missed, and point at
    /// the one field that binds it. It must NOT suggest renaming the zone:
    /// that was the old remedy and it trades a binding problem for a
    /// permanent-key problem.
    #[test]
    fn zone_unknown_body_shows_what_the_controller_can_fire_and_the_one_remedy() {
        let (s, Json(body)) = controller_error_response(
            ControllerError::ZoneUnknown("front_yard".into()),
            None,
            vec!["front_lawn".to_string(), "back_lawn".to_string()],
        );
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let err = body["error"].as_str().unwrap();
        assert!(err.contains("front_yard"), "must name the zone: {err}");
        assert!(
            err.contains("not mapped"),
            "must say the zone is not mapped to a controller zone: {err}"
        );
        // The keys ride the body as data, not only inside the prose.
        assert_eq!(body["mapped_zones"], json!(["front_lawn", "back_lawn"]));
        let hint = body["hint"].as_str().unwrap();
        assert!(
            hint.contains("front_lawn") && hint.contains("back_lawn"),
            "the hint must show what the map actually has: {hint}"
        );
        assert!(
            hint.contains("front_yard"),
            "the hint must name the slug that missed: {hint}"
        );
        // The remedy that actually binds, and where to do it.
        assert!(
            hint.contains("Controller station"),
            "name the field that binds the zone: {hint}"
        );
        assert!(
            hint.contains("Do not rename the zone"),
            "the old remedy was to rename until the names matched; say plainly \
             that it is not the fix: {hint}"
        );
        assert!(
            hint.contains("permanent"),
            "and say why renaming is not the fix: {hint}"
        );
        assert!(
            !hint.contains("blank"),
            "must not tell a mismatched zone to blank the one field that binds it: {hint}"
        );
    }

    /// With nothing mapped at all there is no key list to show, so the hint
    /// is just the remedy. It must point at the ZONE editor, not at the
    /// controller's Scan zones button: six of the ten kinds cannot scan, and
    /// for the four that can, scanning alone never bound anything.
    #[test]
    fn zone_unknown_with_nothing_bound_points_at_the_zone_editor() {
        let (_, Json(body)) = controller_error_response(
            ControllerError::ZoneUnknown("front_yard".into()),
            None,
            no_zones(),
        );
        assert_eq!(body["mapped_zones"], json!([]));
        let hint = body["hint"].as_str().unwrap();
        assert!(hint.contains("front_yard"), "{hint}");
        assert!(hint.contains("Settings"), "{hint}");
        assert!(hint.contains("Zones"), "{hint}");
        assert!(hint.contains("Controller station"), "{hint}");
    }

    #[test]
    fn upstream_auth_keeps_local_auth_valid_and_exposes_original_status() {
        let (status, Json(body)) = controller_error_response(
            ControllerError::http(403, Some("HTML"), "controller status"),
            None,
            no_zones(),
        );
        assert_eq!(status, StatusCode::FAILED_DEPENDENCY);
        assert_eq!(body["code"], "controller_auth_failed");
        assert_eq!(body["diagnostic"]["failure"]["code"], "LS_HTTP_403");
        assert_eq!(body["diagnostic"]["failure"]["http_status"], 403);
        assert_eq!(
            body["diagnostic"]["failure"]["operation"],
            "controller status"
        );
        assert!(body["diagnostic"]["at_epoch"].as_i64().is_some());
    }

    /// The server's error body and the client's reader are two ends of one
    /// contract, and the break was on the client end: it printed the bare
    /// status and discarded the body. Lock them together so whatever
    /// `controller_error_response` writes still reaches the user through
    /// `load_error_message`, which is what both action call sites now use.
    #[test]
    fn the_client_reader_surfaces_the_controller_reason_from_the_error_body() {
        use crate::components::settings_ui::load_error_message;
        // Typed upstream evidence reaches the UI without reflecting raw
        // vendor bodies, which may contain credentials or proxy login pages.
        let (status, Json(body)) = controller_error_response(
            ControllerError::http(400, None, "test controller zone start"),
            None,
            no_zones(),
        );
        let msg = load_error_message(status.as_u16(), &body.to_string());
        assert!(
            msg.contains("LS_HTTP_REJECTED") && msg.contains("HTTP 400"),
            "the observed failure must survive to the user: {msg}"
        );
        assert!(msg.contains("502"), "the status stays visible: {msg}");

        let (status, Json(body)) = controller_error_response(
            ControllerError::http(429, None, "test controller request"),
            Some("0".into()),
            no_zones(),
        );
        let msg = load_error_message(status.as_u16(), &body.to_string());
        assert!(msg.contains("rate limited"), "{msg}");
        assert!(
            msg.contains('0'),
            "the remaining allowance must reach the user: {msg}"
        );

        // An empty body still degrades to the bare status, the old behavior,
        // rather than to a blank message.
        assert_eq!(load_error_message(502, ""), "HTTP 502");
    }

    #[test]
    fn rate_limited_body_carries_the_remaining_allowance_when_known() {
        let (s, Json(body)) = controller_error_response(
            ControllerError::http(429, None, "test controller request"),
            Some("0".into()),
            no_zones(),
        );
        assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(body["rate_limit_remaining"], json!("0"));
        let hint = body["hint"].as_str().unwrap();
        assert!(hint.contains('0'));
        // The number is what the controller's LAST RESPONSE reported, which
        // is not necessarily what it would report now. Say "last reported",
        // never a present-tense claim about a live allowance.
        assert!(
            hint.contains("last reported"),
            "the hint must not assert a live allowance: {hint}"
        );
        // Unknown stays null, never a zero that reads as "exhausted".
        let (_, Json(body)) = controller_error_response(
            ControllerError::http(429, None, "test controller request"),
            None,
            no_zones(),
        );
        assert!(
            body["rate_limit_remaining"].is_null(),
            "an unknown allowance must be null, not a sentinel"
        );
        assert!(body["hint"].as_str().is_some());
    }

    // The manual API Run arms its shutoff deadline with the shared grace:
    // base 30s, widened to 90s for device-wide-stop clouds. Zero grace here
    // made the reaper device-stop a sibling the moment a run's planned end
    // passed.
    /// A saved skip-rule change reaches the What-If simulator on the next
    /// request: the handler reads the hot policy handle, not a boot copy.
    #[tokio::test]
    async fn the_simulator_reads_the_live_thresholds() {
        use axum::body::Body;
        use axum::http::{Method, Request};
        use tower::ServiceExt;

        let store = Arc::new(IrrigationStore::new());
        // A dry, calm, freezing baseline: only the freeze gate fires.
        let mut snap = crate::model::IrrigationSnapshot::default();
        snap.skip_check.days_since_significant_rain = 10;
        snap.skip_check.rain_skip_in = 0.5;
        snap.skip_check.min_temp_f = 38.0;
        snap.skip_check.temp_now_f = 30.0;
        snap.skip_check.temp_min_24h_f = 30.0;
        snap.skip_check.temp_max_3day_f = 60.0;
        snap.skip_check.humidity_now_pct = 50.0;
        // This test models reported dry weather, not a precipitation outage.
        snap.skip_check.rain_intensity_now_in_hr = Some(0.0);
        snap.skip_check.rain_today_forecast_in = Some(0.0);
        snap.skip_check.rain_next_4h_in = Some(0.0);
        snap.skip_check.forecast_in = Some(0.0);
        snap.skip_check.rain_3day_weighted_in = Some(0.0);
        snap.skip_check.rain_7day_weighted_in = Some(0.0);
        store.store(snap);
        let policy = Arc::new(arc_swap::ArcSwap::from_pointee(
            crate::refresher::WateringPolicy::default(),
        ));
        let app = Router::new()
            .route("/simulate", post(simulate))
            .with_state(SimulateState {
                store,
                policy: policy.clone(),
            });
        let ask = |app: Router| async move {
            let req = Request::builder()
                .method(Method::POST)
                .uri("/simulate")
                .header("content-type", "application/json")
                .body(Body::from(r#"{}"#))
                .unwrap();
            let resp = app.oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<crate::model::SimResult>(&bytes).unwrap()
        };
        let first = ask(app.clone()).await;
        assert_eq!(
            first.baseline.reason_code, "freeze_now",
            "{}",
            first.baseline.reason
        );
        // The operator disables the freeze rule and saves: no restart.
        let mut p = crate::refresher::WateringPolicy::default();
        p.skip_rules.disabled_rules = vec!["freeze_now".into()];
        policy.store(Arc::new(p));
        let second = ask(app).await;
        assert_ne!(
            second.baseline.reason_code, "freeze_now",
            "the saved rule set applies without a restart: {}",
            second.baseline.reason
        );
    }

    #[tokio::test]
    async fn simulator_scripts_hold_heat_runs_and_keep_a_single_trace_winner() {
        use axum::body::Body;
        use axum::http::{Method, Request};
        use tower::ServiceExt;
        let store = Arc::new(IrrigationStore::new());
        let mut snap = crate::model::IrrigationSnapshot::default();
        snap.skip_check.temp_now_f = 80.0;
        snap.skip_check.temp_min_24h_f = 65.0;
        snap.skip_check.temp_min_24h_valid = true;
        snap.skip_check.temp_max_3day_f = 110.0;
        snap.skip_check.humidity_now_pct = 75.0;
        snap.skip_check.days_since_significant_rain = 10;
        snap.skip_check.rain_skip_in = 0.5;
        snap.skip_check.min_temp_f = 38.0;
        snap.skip_check.max_wind_mph = 15.0;
        // This test models reported dry weather, not a precipitation outage.
        snap.skip_check.rain_intensity_now_in_hr = Some(0.0);
        snap.skip_check.rain_today_forecast_in = Some(0.0);
        snap.skip_check.rain_next_4h_in = Some(0.0);
        snap.skip_check.forecast_in = Some(0.0);
        snap.skip_check.rain_3day_weighted_in = Some(0.0);
        snap.skip_check.rain_7day_weighted_in = Some(0.0);
        store.store(snap);
        let app = Router::new()
            .route("/simulate", post(simulate))
            .with_state(SimulateState {
                store,
                policy: Arc::new(arc_swap::ArcSwap::from_pointee(
                    crate::refresher::WateringPolicy::default(),
                )),
            });
        for humidity in [12.0, 75.0] {
            for (script, holds) in [
                ("true", true),
                ("bad syntax (", true),
                ("missing_function()", true),
                ("42", true),
                ("false", false),
                ("\"\"", false),
            ] {
                let req = Request::builder().method(Method::POST).uri("/simulate")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&serde_json::json!({"test_script": script, "humidity_now_pct": humidity})).unwrap())).unwrap();
                let resp = app.clone().oneshot(req).await.unwrap();
                assert_eq!(resp.status(), StatusCode::OK);
                let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
                    .await
                    .unwrap();
                let result: crate::model::SimResult = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(result.baseline.verdict, "run_extended");
                assert_eq!(
                    result.hypothetical.verdict,
                    if holds { "skip" } else { "run_extended" },
                    "{script:?}"
                );
                // One WINNER, not one fired row: a gate the script set aside
                // keeps outcome "fired" and carries `overridden_by`, so the
                // trace still records that it tripped.
                assert_eq!(
                    result
                        .hypothetical
                        .rules
                        .iter()
                        .filter(|r| r.decided())
                        .count(),
                    1
                );
                if holds {
                    // Whatever set a gate aside is the decision that won the
                    // trace, so it matches the trace's own reason_code.
                    let winner = result.hypothetical.reason_code.clone();
                    assert!(
                        result
                            .hypothetical
                            .rules
                            .iter()
                            .filter(|r| r.overridden())
                            .all(|r| r.overridden_by.as_deref() == Some(winner.as_str())),
                        "a set-aside gate must name the script that did it; got {:?}",
                        result
                            .hypothetical
                            .rules
                            .iter()
                            .filter(|r| r.overridden())
                            .map(|r| (r.id.clone(), r.overridden_by.clone()))
                            .collect::<Vec<_>>()
                    );
                }
                assert_eq!(
                    result.hypothetical.reason_code,
                    if holds { "test" } else { "heat_advisory" }
                );
            }
        }
    }

    #[test]
    fn manual_run_deadline_carries_the_shared_grace() {
        assert_eq!(dispatch::run_deadline(1000, 600, true), 1000 + 600 + 30);
        assert_eq!(dispatch::run_deadline(1000, 600, false), 1000 + 600 + 90);
    }

    fn mem_stores() -> (crate::persistence::ActiveRunsStore, RunsStore) {
        let mut c = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut c).unwrap();
        let conn = std::sync::Arc::new(tokio::sync::Mutex::new(c));
        (
            crate::persistence::ActiveRunsStore::new(conn.clone()),
            RunsStore::new(conn),
        )
    }

    fn manual_row(zone: &str, controller: &str, start: i64) -> crate::persistence::runs::NewRun {
        crate::persistence::runs::NewRun {
            session_id: None,
            zone_slug: zone.into(),
            start_epoch: start,
            source: "manual".into(),
            controller_id: controller.into(),
            planned_duration_s: 1200,
            skip_reason: None,
            et0_mm: None,
            etc_mm: None,
            cycle_index: None,
            cycle_count: None,
        }
    }

    /// The export carries the columns a water bill needs: source,
    /// controller, cycle position, applied depth, metered volume, note.
    #[test]
    fn the_export_explains_a_run() {
        let rows = vec![crate::history::types::RunRecord {
            session_id: None,
            zone: "front".into(),
            start_epoch: 1_788_600_000,
            duration_s: 900,
            source: "smart_morning".into(),
            status: "aborted".into(),
            controller_id: Some("os_main".into()),
            applied_mm: Some(3.75),
            volume_gal: Some(41.2),
            note: Some("ended by restart".into()),
            cycle_index: Some(1),
            cycle_count: Some(3),
            ..Default::default()
        }];
        let csv = runs_csv(&rows);
        let mut lines = csv.lines();
        assert_eq!(
            lines.next().unwrap(),
            "timestamp_utc,zone,event,duration_s,reason,source,controller,status,cycle_index,cycle_count,applied_mm,volume_gal,note"
        );
        let row = lines.next().unwrap();
        assert!(
            row.ends_with(
                ",front,run,900,,smart_morning,os_main,aborted,1,3,3.75,41.20,ended by restart"
            ),
            "{row}"
        );
    }

    /// The owner's own words keep the number they typed; the engine's are read
    /// in the household's units.
    #[test]
    fn a_skipped_run_keeps_the_owners_words() {
        use crate::history::types::{DailyDecision, DailyZoneDecision, RunRecord};
        let run = |reason: &str| RunRecord {
            skip_reason: Some(reason.into()),
            ..Default::default()
        };
        let theirs = "No spray above 85\u{b0}F, town rule";
        let mut runs = vec![run(theirs), run("Freeze risk now (30\u{b0}F < 38\u{b0}F)")];
        let daily = [DailyDecision {
            zones: vec![DailyZoneDecision {
                reason_code: "restrictions".into(),
                reason: theirs.into(),
                reason_text: Text::from(theirs).beside(),
                ..Default::default()
            }],
            ..Default::default()
        }];
        take_reasons(&mut runs, &daily);
        let said: Vec<_> = runs
            .for_household(crate::model::Units::Metric)
            .into_iter()
            .filter_map(|run| run.skip_reason)
            .collect();
        assert_eq!(said, [theirs, "Freeze risk now (-1\u{b0}C < 3\u{b0}C)"]);
    }

    /// A save has moved the zone to another controller while it waters on the
    /// first. Stop closes the valve that is open.
    #[tokio::test]
    async fn a_stop_reaches_the_controller_the_run_was_sent_to() {
        use crate::config::schema::DryRunConfig;
        use crate::controllers::dry_run::DryRunController;
        use crate::ports::irrigation_controller::IrrigationController;

        let dry = |id: &str| -> Arc<dyn IrrigationController> {
            Arc::new(DryRunController::new(id, DryRunConfig::default(), None))
        };
        let registry = ControllerRegistry::new();
        registry.set(vec![(dry("a"), true), (dry("b"), false)]);
        let (active_runs, runs) = mem_stores();
        let bound_to = |id: &str| crate::refresher::WateringPolicy {
            zone_controller: [("front".to_string(), id.to_string())].into(),
            ..Default::default()
        };
        let policy = Arc::new(arc_swap::ArcSwap::from_pointee(bound_to("a")));
        let state = DispatchState {
            registry: registry.clone(),
            runs: Some(runs),
            active_runs: Some(active_runs.clone()),
            policy: policy.clone(),
        };
        let runs_on = async |id: &str| {
            let status = registry.get(id).unwrap().status().await.unwrap();
            status.zone_states.iter().any(|z| z.running)
        };
        let run = Action::Run {
            zone: "front".into(),
            seconds: 600,
        };
        let (status, _) = registry_zone_action(Some(&state), run).await;
        assert_eq!(status, StatusCode::OK);
        assert!(runs_on("a").await);

        policy.store(Arc::new(bound_to("b")));
        let stop = Action::Stop {
            zone: "front".into(),
        };
        let (status, Json(body)) = registry_zone_action(Some(&state), stop).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["dispatched"], "controller:a");
        assert!(!runs_on("a").await);
        assert!(active_runs.armed().await.unwrap().is_empty());
    }

    /// Two controllers armed, the second unreachable: Stop All stops the
    /// first, clears only its rows, and keeps the second's deadline armed
    /// for the reaper. Clearing the whole ledger here would have removed
    /// the one backstop that closes the valve nobody could reach.
    #[tokio::test]
    async fn stop_all_keeps_an_unreachable_controllers_rows_armed() {
        use crate::config::schema::DryRunConfig;
        use crate::controllers::dry_run::DryRunController;
        use crate::ports::irrigation_controller::{
            ControllerCaps, ControllerError, ControllerResult, ControllerStatus,
            IrrigationController, RunHandle, RunRecord,
        };

        struct Unreachable;
        #[async_trait::async_trait]
        impl IrrigationController for Unreachable {
            fn id(&self) -> &str {
                "b"
            }
            fn supports(&self) -> ControllerCaps {
                ControllerCaps {
                    flow_meter: false,
                    rain_sensor: false,
                    master_valve: false,
                    multi_zone_parallel: false,
                    history_query: false,
                    remote_program_upload: false,
                    water_level: false,
                    per_zone_stop: true,
                    duration_quantum_s: 1,
                }
            }
            async fn run_zone(&self, _slug: &str, _duration_s: u32) -> ControllerResult<RunHandle> {
                Err(ControllerError::Offline)
            }
            async fn stop_zone(&self, _slug: &str) -> ControllerResult<()> {
                Err(ControllerError::Offline)
            }
            async fn stop_all(&self) -> ControllerResult<()> {
                Err(ControllerError::Offline)
            }
            async fn status(&self) -> ControllerResult<ControllerStatus> {
                Err(ControllerError::Offline)
            }
            async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
                Ok(vec![])
            }
        }

        let registry = ControllerRegistry::new();
        let a: std::sync::Arc<dyn IrrigationController> =
            std::sync::Arc::new(DryRunController::new("a", DryRunConfig::default(), None));
        let b: std::sync::Arc<dyn IrrigationController> = std::sync::Arc::new(Unreachable);
        registry.set(vec![(a, true), (b, false)]);
        let (active_runs, runs) = mem_stores();
        active_runs
            .arm("front".into(), "a".into(), 1000, 2000)
            .await
            .unwrap();
        active_runs
            .arm("back".into(), "b".into(), 1000, 2000)
            .await
            .unwrap();

        let report = Dispatcher::new(registry.zone_locks(), Some(&runs), Some(&active_runs))
            .stop_all(&registry, 1500)
            .await;
        assert_eq!(report.confirmed, vec!["a".to_string()]);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, "b");

        let armed = active_runs.due(i64::MAX / 2).await.unwrap();
        let slugs: Vec<&str> = armed.iter().map(|r| r.zone_slug.as_str()).collect();
        assert_eq!(slugs, vec!["back"], "b's row stays armed for the reaper");
    }

    /// Every stop of a person ends the morning in the database as well, or a
    /// restart would take it up again. When that cannot be saved, the valves are
    /// closed all the same and the answer says so.
    #[tokio::test]
    async fn every_stop_closes_the_plan_of_the_morning() {
        use crate::config::schema::DryRunConfig;
        use crate::controllers::dry_run::DryRunController;
        use crate::persistence::morning_plan::{tests::plan, PlanState};
        use crate::ports::irrigation_controller::IrrigationController;

        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut conn).unwrap();
        let conn = Arc::new(Mutex::new(conn));
        let runs = RunsStore::new(conn.clone());
        let active_runs = crate::persistence::ActiveRunsStore::new(conn.clone());
        let registry = ControllerRegistry::new();
        let controller: Arc<dyn IrrigationController> =
            Arc::new(DryRunController::new("a", DryRunConfig::default(), None));
        registry.set(vec![(controller, true)]);
        let policy = Arc::new(arc_swap::ArcSwap::from_pointee(
            crate::refresher::WateringPolicy::default(),
        ));
        let state = ActionState {
            source: SnapshotSource::Native,
            control: Some(IrrigationControlStore::new(conn.clone())),
            sprinkler_prefix: "opensprinkler".into(),
            cfg_store: Arc::new(crate::config_files::FileConfigStore::new(
                std::env::temp_dir().join("localsky-stop-closes-plan.toml"),
            )),
            watering_policy: policy.clone(),
            dispatch: Some(DispatchState {
                registry,
                runs: Some(runs.clone()),
                active_runs: Some(active_runs.clone()),
                policy,
            }),
        };
        let plans = runs.morning_plans();
        let now = chrono::Utc::now().timestamp();
        let zone = "front".to_string();
        let pause = |on| Action::Toggle {
            key: "irrigation_pause".into(),
            on,
        };
        let cases = [
            (Action::Stop { zone }, true),
            (Action::StopAll, true),
            (Action::SetPauseUntil { epoch: now + 3600 }, true),
            (pause(true), true),
            (pause(false), false),
            (Action::ClearPauseUntil, false),
        ];
        dispatch_gate::isolated(async {
            for (n, (body, ends)) in (10..).zip(cases) {
                let day = format!("2026-06-{n}");
                assert!(plans.create(plan(&day, &["front"])).await.unwrap());
                let (status, Json(answer)) = action(State(state.clone()), Json(body)).await;
                assert_eq!(status, StatusCode::OK, "{answer}");
                assert!(answer.get("note").is_none(), "{answer}");
                let plan = plans.up_to(&day).await.unwrap().pop().unwrap();
                let want = if ends {
                    PlanState::Closed
                } else {
                    PlanState::Open
                };
                assert_eq!(plan.state, want, "{answer}");
            }

            let trigger = "CREATE TRIGGER full BEFORE UPDATE ON morning_plans
                           BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END";
            conn.lock().await.execute_batch(trigger).unwrap();
            let armed = active_runs.arm("front".into(), "a".into(), now, now + 600);
            armed.await.unwrap();
            let (status, Json(answer)) = action(State(state), Json(Action::StopAll)).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
            let note = answer["note"].as_str().unwrap();
            assert!(note.contains("could not save"), "{note}");
            let armed = active_runs.armed().await.unwrap();
            assert!(armed.is_empty(), "the valves were closed: {armed:?}");
        })
        .await;
    }

    /// The browser goes away while the controller still has the Run command:
    /// the command is seen through, with its deadline and its history row.
    #[tokio::test]
    async fn a_dropped_run_request_still_leaves_an_armed_valve() {
        use crate::ports::irrigation_controller::{
            ControllerCaps, ControllerResult, ControllerStatus, IrrigationController, RunHandle,
            RunRecord,
        };
        #[derive(Default)]
        struct Slow {
            entered: tokio::sync::Notify,
            release: tokio::sync::Notify,
        }
        #[async_trait::async_trait]
        impl IrrigationController for Slow {
            fn id(&self) -> &str {
                "slow"
            }
            fn supports(&self) -> ControllerCaps {
                ControllerCaps {
                    flow_meter: false,
                    rain_sensor: false,
                    master_valve: false,
                    multi_zone_parallel: false,
                    history_query: false,
                    remote_program_upload: false,
                    water_level: false,
                    per_zone_stop: true,
                    duration_quantum_s: 1,
                }
            }
            async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
                self.entered.notify_one();
                self.release.notified().await;
                Ok(RunHandle {
                    controller_id: "slow".into(),
                    zone_slug: slug.into(),
                    started_epoch: chrono::Utc::now().timestamp(),
                    planned_duration_s: duration_s,
                    provider_ref: None,
                })
            }
            async fn stop_zone(&self, _slug: &str) -> ControllerResult<()> {
                Ok(())
            }
            async fn stop_all(&self) -> ControllerResult<()> {
                Ok(())
            }
            async fn status(&self) -> ControllerResult<ControllerStatus> {
                Err(ControllerError::Offline)
            }
            async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
                Ok(vec![])
            }
        }

        let slow = std::sync::Arc::new(Slow::default());
        let registry = ControllerRegistry::new();
        registry.set(vec![(slow.clone(), true)]);
        let (active_runs, runs) = mem_stores();
        let policy = std::sync::Arc::new(arc_swap::ArcSwap::from_pointee(
            crate::refresher::WateringPolicy::default(),
        ));
        let state = ActionState {
            source: SnapshotSource::Native,
            control: None,
            sprinkler_prefix: "opensprinkler".into(),
            cfg_store: std::sync::Arc::new(crate::config_files::FileConfigStore::new(
                std::env::temp_dir().join("localsky-dropped-run.toml"),
            )),
            watering_policy: policy.clone(),
            dispatch: Some(DispatchState {
                registry,
                runs: Some(runs.clone()),
                active_runs: Some(active_runs.clone()),
                policy,
            }),
        };
        let request = Action::Run {
            zone: "front".into(),
            seconds: 600,
        };
        tokio::select! {
            _ = action(State(state), Json(request)) => panic!("the controller has not answered"),
            _ = slow.entered.notified() => {}
        }
        // The handler is dropped here, with the command on the wire.
        assert_eq!(active_runs.armed().await.unwrap().len(), 1);
        slow.release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            while runs.window(0, i64::MAX / 2).await.unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the run is seen through after the request is gone");
        assert_eq!(active_runs.armed().await.unwrap().len(), 1);
    }

    // Finding-7 scenario: front is running a manual 20 minute run on the
    // cloud device; the user stops BACK (a sibling zone). The device-wide
    // stop halted front too, so front's pre-written full-duration row must
    // truncate and every armed deadline on that device must clear, while
    // another controller's open run keeps its credit and its backstop.
    #[tokio::test]
    async fn device_wide_stop_bookkeeping_covers_the_whole_device() {
        let (ar, rs) = mem_stores();
        ar.arm("front".into(), "rachio_main".into(), 1000, 2290)
            .await
            .unwrap();
        ar.arm("back".into(), "rachio_main".into(), 1000, 2290)
            .await
            .unwrap();
        ar.arm("garden".into(), "os_main".into(), 1000, 2230)
            .await
            .unwrap();
        rs.insert_completed(manual_row("front", "rachio_main", 1000), 2200, 1200, None)
            .await
            .unwrap();
        rs.insert_completed(manual_row("garden", "os_main", 1000), 2200, 1200, None)
            .await
            .unwrap();

        Dispatcher::new(
            crate::controllers::ZoneLocks::default(),
            Some(&rs),
            Some(&ar),
        )
        .stop_bookkeeping("rachio_main", "back", StopScope::Device, 1300)
        .await;

        let left = ar.due(10_000).await.unwrap();
        assert_eq!(left.len(), 1, "only the other controller's row survives");
        assert_eq!(left[0].zone_slug, "garden");
        let rows = rs.window(0, 10_000).await.unwrap();
        let front = rows.iter().find(|r| r.zone_slug == "front").unwrap();
        assert_eq!(
            front.duration_s,
            Some(300),
            "the sibling's open manual row shrinks to the real span"
        );
        let garden = rows.iter().find(|r| r.zone_slug == "garden").unwrap();
        assert_eq!(garden.duration_s, Some(1200), "other controller untouched");
    }

    // Per-zone-stop controllers keep the zone-scoped bookkeeping.
    #[tokio::test]
    async fn zone_scoped_stop_bookkeeping_touches_only_the_stopped_zone() {
        let (ar, rs) = mem_stores();
        ar.arm("front".into(), "os_main".into(), 1000, 2230)
            .await
            .unwrap();
        ar.arm("back".into(), "os_main".into(), 1000, 2230)
            .await
            .unwrap();
        rs.insert_completed(manual_row("front", "os_main", 1000), 2200, 1200, None)
            .await
            .unwrap();
        rs.insert_completed(manual_row("back", "os_main", 1000), 2200, 1200, None)
            .await
            .unwrap();

        Dispatcher::new(
            crate::controllers::ZoneLocks::default(),
            Some(&rs),
            Some(&ar),
        )
        .stop_bookkeeping("os_main", "back", StopScope::Zone, 1300)
        .await;

        let left = ar.due(10_000).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].zone_slug, "front", "front's deadline stays armed");
        let rows = rs.window(0, 10_000).await.unwrap();
        let back = rows.iter().find(|r| r.zone_slug == "back").unwrap();
        assert_eq!(back.duration_s, Some(300));
        let front = rows.iter().find(|r| r.zone_slug == "front").unwrap();
        assert_eq!(front.duration_s, Some(1200), "front's run keeps its span");
    }

    // ---- The soil opt-in offer's eligibility ----

    /// A budget row as the refresher publishes it: `model` is the
    /// resolved per-zone tag, `depletion` present only when the shadow
    /// plan resolved (not starved, not a degraded tick).
    fn invite_row(
        slug: &str,
        model: &str,
        depletion: Option<f64>,
        soil_planned: u32,
        today: u32,
    ) -> crate::model::WaterBudget {
        crate::model::WaterBudget {
            zone_slug: slug.into(),
            zone_name: slug.into(),
            scheduling_model: model.into(),
            soil_depletion_mm: depletion,
            soil_planned_seconds: soil_planned,
            today_seconds: today,
            ..Default::default()
        }
    }

    /// The install the offer exists for: weekly engine default, at
    /// least one weekly-governed zone with a resolved shadow plan. The
    /// counts are what the popup names: live deficits, and zones where
    /// the two models disagree about watering today, both directions.
    #[test]
    fn weekly_default_with_a_resolved_shadow_is_offered_with_counts() {
        let budgets = vec![
            // Deficit, and soil would water where weekly does not.
            invite_row("back", "weekly", Some(6.0), 900, 0),
            // Deficit, both models agree (both water).
            invite_row("front", "weekly", Some(3.0), 600, 600),
            // No deficit, weekly waters where soil would not: disagrees.
            invite_row("side", "weekly", Some(0.0), 0, 300),
            // Pinned to soil already: not part of the offer's counts.
            invite_row("beds", "soil", Some(8.0), 700, 700),
            // Starved shadow: no block, contributes nothing.
            invite_row("strip", "weekly", None, 0, 0),
        ];
        let facts = soil_invite_facts(true, &budgets).expect("offered");
        assert_eq!(
            facts,
            SoilInviteFacts {
                shadow_zones: 3,
                deficit_zones: 2,
                differs_today: 2,
            }
        );
    }

    /// An engine default of soil IS the opt-in: the offer retires with
    /// no record needed, whatever the rows say.
    #[test]
    fn a_soil_engine_default_is_never_offered() {
        let budgets = vec![invite_row("back", "weekly", Some(6.0), 900, 0)];
        assert_eq!(soil_invite_facts(false, &budgets), None);
    }

    /// Every zone pinned to soil individually: nothing left to offer,
    /// again with no record needed.
    #[test]
    fn every_zone_pinned_to_soil_is_never_offered() {
        let budgets = vec![
            invite_row("back", "soil", Some(6.0), 900, 900),
            invite_row("front", "soil", Some(3.0), 600, 600),
        ];
        assert_eq!(soil_invite_facts(true, &budgets), None);
    }

    /// Evidence-starved everywhere (every weekly row publishes absence):
    /// the offer has nothing to show yet, so it waits rather than
    /// firing empty. Same shape covers the no-zones install.
    #[test]
    fn a_shadow_starved_everywhere_is_not_offered_yet() {
        let budgets = vec![
            invite_row("back", "weekly", None, 0, 0),
            invite_row("front", "weekly", None, 0, 900),
        ];
        assert_eq!(soil_invite_facts(true, &budgets), None);
        assert_eq!(soil_invite_facts(true, &[]), None);
    }
}
