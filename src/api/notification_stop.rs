//! A notification may stop only its original, still-current watering episode.
use super::irrigation::DispatchState;
use crate::{
    controllers::{dispatch::Dispatcher, notification_runs::NotificationRun},
    refresher::IrrigationStore,
};
use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Clone)]
struct StopState {
    store: Arc<IrrigationStore>,
    dispatch: Option<DispatchState>,
}

pub fn router(store: Arc<IrrigationStore>, dispatch: Option<DispatchState>) -> Router {
    Router::new()
        .route("/notification-stop", post(stop))
        .with_state(StopState { store, dispatch })
}

/// In a task of its own: a phone that goes back to sleep drops the request,
/// and the stop must still reach the valve and the ledger.
async fn stop(
    State(state): State<StopState>,
    Json(request): Json<NotificationRun>,
) -> (StatusCode, Json<Value>) {
    let gate = crate::scheduler::dispatch_gate::StopToken::capture();
    tokio::spawn(stop_now(state, request, gate))
        .await
        .unwrap_or_else(|e| {
            tracing::error!(error = %e, "notification stop task failed");
            unconfirmed()
        })
}

fn unconfirmed() -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_GATEWAY,
        Json(json!({"error":"Stop wasn't confirmed. Open LocalSky to retry."})),
    )
}

async fn stop_now(
    state: StopState,
    request: NotificationRun,
    gate: crate::scheduler::dispatch_gate::StopToken,
) -> (StatusCode, Json<Value>) {
    let Some(dispatch) = state.dispatch else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"Open LocalSky to stop watering."})),
        );
    };
    let locks = dispatch.registry.zone_locks();
    let issued_for = locks
        .notification_runs
        .controller(&request, chrono::Utc::now().timestamp());
    let order = locks.controller_order(issued_for.as_deref().unwrap_or_default());
    let _alone = order.write().await;
    // Judged again with the lock held: a run that was in flight has retired it.
    let now = chrono::Utc::now().timestamp();
    let snapshot = state.store.snapshot();
    let controller_id = locks
        .notification_runs
        .controller(&request, now)
        .filter(|id| Some(id) == issued_for.as_ref());
    let zone = snapshot.zones.iter().find(|z| z.slug == request.zone);
    let valid = zone.is_some_and(|z| {
        z.is_running_or_unconfirmed() && z.controller_id.as_ref() == controller_id.as_ref()
    }) && (0..=120).contains(&(now - snapshot.last_refresh_epoch));
    let controller = controller_id
        .as_deref()
        .and_then(|id| dispatch.registry.get(id));
    let Some(controller) = controller.filter(|_| valid) else {
        return (
            StatusCode::CONFLICT,
            Json(
                json!({"error":"This notification is no longer current. Open LocalSky to check watering."}),
            ),
        );
    };
    // Only a current, authorized action cancels the scheduler/Quick Run queue.
    gate.request();
    let dispatcher = Dispatcher::new(locks, dispatch.runs.as_ref(), dispatch.active_runs.as_ref());
    let stopped = tokio::time::timeout(
        std::time::Duration::from_secs(25),
        dispatcher.stop_locked(&controller, &request.zone, now),
    )
    .await;
    let (status, Json(mut answer)) = match stopped {
        Ok(Ok(scope)) => (
            StatusCode::OK,
            Json(
                json!({"ok":true, "scope":if matches!(scope, crate::controllers::dispatch::StopScope::Device) { "device" } else { "zone" }, "message":"Stop sent. Remaining queued zones were cancelled."}),
            ),
        ),
        _ => unconfirmed(),
    };
    let runs = dispatch.runs.as_ref();
    if let Some(unsaved) = crate::scheduler::smart_morning::call_off(runs).await {
        let sentence = if status.is_success() {
            "message"
        } else {
            "error"
        };
        let said = answer[sentence].as_str().unwrap_or_default();
        answer[sentence] = json!(format!("{said} {unsaved}"));
    }
    (status, Json(answer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        controllers::ControllerRegistry,
        model::{IrrigationSnapshot, ZoneState},
        ports::irrigation_controller::*,
        refresher::WateringPolicy,
        scheduler::dispatch_gate,
    };
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[derive(Default)]
    struct Probe {
        stops: AtomicUsize,
        fail: AtomicBool,
        /// Set, `stop_zone` waits for `release` before it answers.
        slow: AtomicBool,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
        closed: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl IrrigationController for Probe {
        fn id(&self) -> &str {
            "probe"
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
        async fn run_zone(&self, zone: &str, duration: u32) -> ControllerResult<RunHandle> {
            Ok(RunHandle {
                controller_id: "probe".into(),
                zone_slug: zone.into(),
                started_epoch: chrono::Utc::now().timestamp(),
                planned_duration_s: duration,
                provider_ref: None,
            })
        }
        async fn stop_zone(&self, _: &str) -> ControllerResult<()> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            if self.slow.load(Ordering::SeqCst) {
                self.entered.notify_one();
                self.release.notified().await;
            }
            if self.fail.load(Ordering::SeqCst) {
                Err(ControllerError::Offline)
            } else {
                self.closed.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }
        async fn stop_all(&self) -> ControllerResult<()> {
            self.stop_zone("all").await
        }
        async fn status(&self) -> ControllerResult<ControllerStatus> {
            Err(ControllerError::Unsupported("No readback".into()))
        }
        async fn run_history(&self, _: i64) -> ControllerResult<Vec<RunRecord>> {
            Ok(vec![])
        }
    }
    fn fixture() -> (StopState, NotificationRun, Arc<Probe>) {
        let probe = Arc::new(Probe::default());
        let registry = ControllerRegistry::new();
        registry.set(vec![(probe.clone(), true)]);
        let now = chrono::Utc::now().timestamp();
        let request = registry
            .zone_locks()
            .notification_runs
            .issue("lawn", "probe", now + 1, now)
            .unwrap();
        let store = Arc::new(IrrigationStore::new());
        store.store(IrrigationSnapshot {
            last_refresh_epoch: now,
            zones: vec![ZoneState {
                slug: "lawn".into(),
                name: "Lawn".into(),
                running: true,
                running_known: true,
                controller_id: Some("probe".into()),
                ..Default::default()
            }],
            ..Default::default()
        });
        (
            StopState {
                store,
                dispatch: Some(DispatchState {
                    registry,
                    runs: None,
                    active_runs: None,
                    policy: Arc::new(arc_swap::ArcSwap::from_pointee(WateringPolicy::default())),
                }),
            },
            request,
            probe,
        )
    }

    #[tokio::test]
    async fn current_notification_stops_and_cancels_remaining_queue_once() {
        dispatch_gate::isolated(async {
            let (state, request, probe) = fixture();
            let reservation = state
                .dispatch
                .as_ref()
                .unwrap()
                .registry
                .zone_locks()
                .manual_session
                .reserve("queue".into())
                .unwrap();
            assert_eq!(
                stop(State(state.clone()), Json(request.clone())).await.0,
                StatusCode::OK
            );
            assert!(reservation.session.cancelled());
            assert_eq!(probe.stops.load(Ordering::SeqCst), 1);
            assert_eq!(
                stop(State(state), Json(request)).await.0,
                StatusCode::CONFLICT
            );
            assert_eq!(probe.stops.load(Ordering::SeqCst), 1);
        })
        .await;
    }

    /// A later start must not take the morning up again, whether the controller
    /// confirmed the stop or not. The answer says when that is not certain.
    #[tokio::test]
    async fn a_stop_closes_the_plan_of_the_morning() {
        use crate::persistence::morning_plan::{tests::plan, PlanState};
        let day = "2026-06-25";
        for (controller_fails, disk_full) in [(false, false), (true, false), (false, true)] {
            let (mut state, request, probe) = fixture();
            let mut conn = rusqlite::Connection::open_in_memory().unwrap();
            crate::persistence::run_migrations(&mut conn).unwrap();
            if disk_full {
                let trigger = "CREATE TRIGGER full BEFORE UPDATE ON morning_plans
                               BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END";
                conn.execute_batch(trigger).unwrap();
            }
            let conn = Arc::new(tokio::sync::Mutex::new(conn));
            let runs = crate::persistence::RunsStore::new(conn);
            let plans = runs.morning_plans();
            assert!(plans.create(plan(day, &["lawn", "back"])).await.unwrap());
            state.dispatch.as_mut().unwrap().runs = Some(runs);
            probe.fail.store(controller_fails, Ordering::SeqCst);

            let stopped = dispatch_gate::isolated(stop(State(state), Json(request)));
            let (status, Json(answer)) = stopped.await;
            assert_eq!(status.is_success(), !controller_fails, "{answer}");
            assert_eq!(probe.stops.load(Ordering::SeqCst), 1);
            let said = answer.to_string().contains("could not save");
            assert_eq!(said, disk_full, "{answer}");
            let closed = plans.up_to(day).await.unwrap()[0].state == PlanState::Closed;
            assert_eq!(closed, !disk_full);
        }
    }

    #[tokio::test]
    async fn a_dropped_request_still_sees_the_stop_through() {
        dispatch_gate::isolated(async {
            let (state, request, probe) = fixture();
            probe.slow.store(true, Ordering::SeqCst);
            tokio::select! {
                _ = stop(State(state), Json(request)) => panic!("the controller has not answered"),
                _ = probe.entered.notified() => {}
            }
            probe.release.notify_one();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while probe.closed.load(Ordering::SeqCst) == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the stop is seen through after the request is gone");
        })
        .await;
    }

    #[tokio::test]
    async fn outdated_notification_never_changes_current_watering_or_stop_gate() {
        dispatch_gate::isolated(async {
            for case in [
                "new_command",
                "finished",
                "changed_controller",
                "stale_snapshot",
                "unknown_id",
            ] {
                let (state, mut request, probe) = fixture();
                let gate = dispatch_gate::generation();
                let registry = &state.dispatch.as_ref().unwrap().registry;
                let mut snapshot = (*state.store.snapshot()).clone();
                match case {
                    "new_command" => registry
                        .zone_locks()
                        .notification_runs
                        .clear_controller("probe"),
                    "finished" => snapshot.zones[0].running = false,
                    "changed_controller" => registry.set(vec![]),
                    "stale_snapshot" => snapshot.last_refresh_epoch -= 121,
                    _ => request.run_id = "wrong-id".into(),
                }
                state.store.store(snapshot);
                assert_eq!(
                    stop(State(state), Json(request)).await.0,
                    StatusCode::CONFLICT,
                    "{case}"
                );
                assert_eq!(probe.stops.load(Ordering::SeqCst), 0, "{case}");
                assert_eq!(dispatch_gate::generation(), gate, "{case}");
            }
        })
        .await;
    }

    #[tokio::test]
    async fn failed_stop_remains_retryable_and_cancels_the_queue() {
        dispatch_gate::isolated(async {
            let (state, request, probe) = fixture();
            let reservation = state
                .dispatch
                .as_ref()
                .unwrap()
                .registry
                .zone_locks()
                .manual_session
                .reserve("queue".into())
                .unwrap();
            probe.fail.store(true, Ordering::SeqCst);
            assert_eq!(
                stop(State(state.clone()), Json(request.clone())).await.0,
                StatusCode::BAD_GATEWAY
            );
            assert!(reservation.session.cancelled());
            probe.fail.store(false, Ordering::SeqCst);
            assert_eq!(stop(State(state), Json(request)).await.0, StatusCode::OK);
            assert_eq!(probe.stops.load(Ordering::SeqCst), 2);
        })
        .await;
    }

    #[tokio::test]
    async fn a_later_dispatched_run_invalidates_the_notification_before_hardware() {
        dispatch_gate::isolated(async {
            let (state, request, probe) = fixture();
            let d = state.dispatch.as_ref().unwrap();
            let controller = d.registry.get("probe").unwrap();
            let executor = Dispatcher::new(d.registry.zone_locks(), None, None);
            let result = executor
                .run(crate::controllers::dispatch::RunRequest {
                    session_id: "new-run".into(),
                    zone: "lawn",
                    zone_name: "Lawn",
                    controller: &controller,
                    seconds: 60,
                    source: crate::controllers::dispatch::Source::Manual,
                    ceiling_s: None,
                    arm: crate::controllers::dispatch::Arm::None,
                    record_row: false,
                    cycle: None,
                    push: None,
                    now_epoch: chrono::Utc::now().timestamp(),
                })
                .await;
            assert!(matches!(
                result,
                crate::controllers::dispatch::RunOutcome::Dispatched { .. }
            ));
            assert_eq!(
                stop(State(state), Json(request)).await.0,
                StatusCode::CONFLICT
            );
            assert_eq!(probe.stops.load(Ordering::SeqCst), 0);
        })
        .await;
    }
}
