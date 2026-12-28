//! The controller conformance harness.
//!
//! Offline-only by necessity: `safe_fetch::build_safe_client` forbids loopback,
//! so the HTTP adapters (OpenSprinkler direct / Rachio / RainBird / B-hyve /
//! Hydrawise / http_generic / ha_service_call) cannot be pointed at a local mock
//! server. Their wire methods stay covered by the per-adapter response-parsing
//! unit tests, not here. This harness pins the `IrrigationController` trait
//! CONTRACT end-to-end for adapters that operate with no network
//! (`DryRunController`) or with a peer inside the test (`EsphomeNative`).
//!
//! To make the HTTP adapters conformance-testable, the codebase needs a transport
//! seam: an injectable `reqwest::Client` / request trait, or a test-only loopback
//! exemption on `safe_fetch::build_safe_client`. Recorded here so the gap is
//! visible rather than silently uncovered.

use crate::ports::irrigation_controller::{ControllerError, IrrigationController};

/// A run that fails says whether its command went out. Nobody listens, or the
/// connection never finishes opening: it did not. The connection is open and
/// nobody answers: it may have. `at` builds the adapter for a server's address.
/// The caller pauses the clock.
pub(super) async fn assert_a_run_says_whether_it_was_sent<C, F>(
    at: impl Fn(String) -> F,
    zone: &str,
) where
    C: IrrigationController,
    F: std::future::Future<Output = C>,
{
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let nobody = gone.local_addr().unwrap();
    let silence = silent.local_addr().unwrap();
    drop(gone);
    for (base, connects, sent) in [
        (format!("http://{nobody}"), false, false),
        (format!("https://{silence}"), true, false),
        (format!("http://{silence}"), true, true),
    ] {
        let controller = at(base.clone()).await;
        // The clock jumps to the next time limit as soon as every task waits,
        // also for a connection that is still opening. It stands still while a
        // blocking task runs, and this one ends with the open connection.
        let _open = connects.then(|| {
            let server = silent.try_clone().unwrap();
            tokio::task::spawn_blocking(move || accepted(&server))
        });
        let error = controller.run_zone(zone, 60).await.unwrap_err();
        assert_eq!(
            super::dispatch::valve_may_have_opened(&error),
            sent,
            "{base}: {error:?}"
        );
    }
}

/// The next connection, which stays open while it is held.
fn accepted(server: &std::net::TcpListener) -> std::net::TcpStream {
    server.set_nonblocking(true).unwrap();
    let began = std::time::Instant::now();
    loop {
        if let Ok((connection, _)) = server.accept() {
            return connection;
        }
        assert!(began.elapsed().as_secs() < 20, "nobody connected");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Drive the offline trait contract against an operable controller.
/// `live_zone` is a slug the controller accepts. When `expects_zone_unknown` is
/// true, `bad_zone` must be one it rejects with `ZoneUnknown` (adapters that hold
/// a zone map); adapters that accept any slug pass `false`.
async fn assert_conformant(
    c: &dyn IrrigationController,
    live_zone: &str,
    expects_zone_unknown: bool,
    bad_zone: &str,
) {
    // id(): non-empty and stable across calls.
    let id = c.id().to_string();
    assert!(!id.is_empty(), "id() empty");
    assert_eq!(c.id(), id, "id() not stable across calls");

    // caps consistency: no history_query => run_history must be empty.
    let caps = c.supports();
    if !caps.history_query {
        assert!(
            c.run_history(0).await.unwrap().is_empty(),
            "history_query=false must yield an empty run_history"
        );
    }

    // run_zone(): the RunHandle echoes the inputs and stamps a start.
    let h = c.run_zone(live_zone, 120).await.expect("run_zone Ok");
    assert_eq!(h.controller_id, id, "RunHandle.controller_id mismatch");
    assert_eq!(h.zone_slug, live_zone, "RunHandle.zone_slug mismatch");
    assert_eq!(
        h.planned_duration_s, 120,
        "RunHandle.planned_duration_s mismatch"
    );
    assert!(h.started_epoch > 0, "RunHandle.started_epoch must be set");

    // status(): flow_connected must never be true when the flow_meter cap is off.
    let st = c.status().await.expect("status Ok");
    if !caps.flow_meter {
        assert!(
            !st.flow_connected,
            "flow_connected true but the flow_meter cap is false"
        );
    }

    // stop contract: stop_zone / stop_all are Ok and stop_all is idempotent.
    //
    // SCOPE of stop_zone is a caps-declared contract, not an assertion this
    // offline harness can make: with `caps.per_zone_stop == true` stop_zone
    // affects ONLY the named zone; with `false` (Rachio-class clouds whose
    // only stop is device-wide) stop_zone MAY stop every running zone on
    // the device, and consumers (reaper, manual Stop paths) must treat it
    // as a device-wide stop and say so. An adapter must never claim `true`
    // while implementing stop_zone as a whole-device stop.
    c.stop_zone(live_zone).await.expect("stop_zone Ok");
    c.stop_all().await.expect("stop_all Ok");
    c.stop_all().await.expect("stop_all must be idempotent");

    // ZoneUnknown for an unmapped slug (adapters that hold a zone map only).
    if expects_zone_unknown {
        match c.run_zone(bad_zone, 60).await {
            Err(ControllerError::ZoneUnknown(_)) => {}
            other => panic!("expected ZoneUnknown for {bad_zone}, got {other:?}"),
        }
    }

    // discover_zones(): either Ok with valid stations, or Unsupported.
    match c.discover_zones().await {
        Ok(zs) => {
            for z in &zs {
                assert!(!z.station_id.is_empty(), "discovered station_id empty");
                assert!(!z.name.is_empty(), "discovered name empty");
            }
        }
        Err(ControllerError::Unsupported(_)) => {}
        Err(e) => panic!("discover_zones must be Ok or Unsupported, got {e:?}"),
    }
}

#[tokio::test]
async fn dry_run_is_conformant() {
    use crate::config::schema::DryRunConfig;
    use crate::controllers::dry_run::DryRunController;
    // DryRunController accepts any slug (no zone map) -> no ZoneUnknown path, so
    // expects_zone_unknown = false. discover_zones returns sample stations (Ok).
    let c = DryRunController::new(
        "dry_run_conf",
        DryRunConfig {
            simulate_runs: false,
        },
        None,
    );
    assert_conformant(&c, "front_yard", false, "ghost_zone_xyz").await;
    // DryRun's stop_zone is genuinely per-zone; the cap must say so.
    assert!(c.supports().per_zone_stop);
}

#[tokio::test(start_paused = true)]
async fn esphome_native_is_conformant() {
    use crate::controllers::esphome_native::tests::{Node, KEY};
    let node = Node::start(Some(KEY)).await;
    let c = node.controller(Some(KEY));
    c.status().await.expect("connected");
    assert_conformant(&c, "front", true, "ghost_zone_xyz").await;
    assert!(c.supports().per_zone_stop);
}
