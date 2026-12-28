// /api/system: process-level operations. One route today:
//
//   POST /system/restart -> restart LocalSky from inside the app, so a
//   "restart required" config change never sends the user off to manage the
//   container by hand.
//
// LocalSky starts again in place: the process replaces itself with the same
// program, arguments and environment (`execve`). The process id stays, also
// as process 1 of a container, so nothing outside sees a stop and nothing has
// to bring LocalSky back: no restart policy, no service manager, no
// Supervisor. It takes about a second.
//
// What the old start had open does not reach the new one. The listener, the
// stations' UDP sockets, the mDNS sockets and SQLite's files are all opened
// close-on-exec (std, tokio, socket2 and SQLite do that themselves), so
// the ports are free and SQLite's file locks are gone with their files.
// `tests/restart.rs` checks that on the real binary.
//
// Where a program cannot replace itself, or the system refuses, the restart is
// the one from before: the Supervisor's own restart in the Home Assistant app,
// and elsewhere an exit that a restart policy answers.
//
// Safety: the route sits behind the privileged gate (same bar as a config
// write; see auth::middleware::is_privileged_path), and it REFUSES while any
// zone is actively watering unless `force: true` (the shut-off backstops +
// boot valve reconciliation make even a forced restart safe, but nobody
// should interrupt a running cycle by accident).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::{extract::State, http::StatusCode, response::IntoResponse, routing::post, Json, Router};
use rusqlite::Connection;
use tokio::sync::{Mutex, Notify};

use crate::persistence::active_runs::ActiveRunsStore;

/// Exit code of the fallback. Non-zero on purpose: it also satisfies
/// `on-failure` restart policies, while `always`/`unless-stopped` (the
/// documented defaults) restart regardless.
const RESTART_EXIT_CODE: i32 = 64;

/// How the route asks `main` for a restart. `main` owns the listener, so it is
/// the one to close it and start again.
#[derive(Clone, Default)]
pub struct RestartSignal(Arc<Notify>);

impl RestartSignal {
    /// Resolves once a restart has been asked for.
    pub async fn asked(&self) {
        self.0.notified().await;
    }
}

pub fn router(db: Option<Arc<Mutex<Connection>>>, restart: RestartSignal) -> Router {
    Router::new()
        .route("/restart", post(ask_for_restart))
        .with_state((db, restart))
}

#[derive(serde::Deserialize, Default)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "Restart"))]
pub(super) struct RestartReq {
    /// Restart even while a zone is actively watering. The backstops close
    /// valves across restarts, but this is never the default.
    #[serde(default)]
    force: bool,
}

#[derive(serde::Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "Restarting"))]
pub(super) struct RestartResp {
    /// Always "in_place" since 1.2.4: the process replaces itself.
    mode: &'static str,
}

async fn ask_for_restart(
    State((db, restart)): State<(Option<Arc<Mutex<Connection>>>, RestartSignal)>,
    body: Option<Json<RestartReq>>,
) -> impl IntoResponse {
    let req = body.map(|Json(b)| b).unwrap_or_default();

    // Active-watering guard: interrupting a commanded-on zone needs intent.
    if !req.force {
        if let Some(db) = db.as_ref() {
            // due(i64::MAX) = every armed run regardless of deadline: the
            // store has no plain list, and "armed at all" is the guard's
            // question, not "overdue".
            let running = ActiveRunsStore::new(db.clone())
                .due(i64::MAX)
                .await
                .unwrap_or_default();
            if !running.is_empty() {
                let zones: Vec<String> = running.into_iter().map(|r| r.zone_slug).collect();
                return (
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({
                        "error": "watering_in_progress",
                        "detail": format!(
                            "watering right now: {}. Stop it first, or pass force=true \
                             (valves are closed by the shut-off backstop and reconciled at boot).",
                            zones.join(", ")
                        ),
                        "zones": zones,
                    })),
                )
                    .into_response();
            }
        }
    }

    // `main` lets the requests in flight finish, this one among them.
    restart.0.notify_one();
    (StatusCode::ACCEPTED, Json(RestartResp { mode: "in_place" })).into_response()
}

/// Start LocalSky again in this process. State that must survive is durable
/// by design: the forecast cache persists on every write, SQLite runs in WAL
/// and valves are reconciled at boot.
pub async fn start_again(db: Option<&Mutex<Connection>>) -> ! {
    // No write on this connection is cut off. Only the move of old readings
    // (`boot::sources`) has one of its own: SQLite takes an unfinished batch
    // back, and the next start moves it again.
    let _quiet = match db {
        Some(db) => tokio::time::timeout(Duration::from_secs(2), db.lock())
            .await
            .ok(),
        None => None,
    };
    tracing::info!("in-app restart: starting LocalSky again");
    let error = replace_process();
    tracing::warn!(%error, "LocalSky could not restart in place; stopping, for the Supervisor or a restart policy to start it");
    // Present only in the Home Assistant app.
    if let Ok(token) = std::env::var("SUPERVISOR_TOKEN") {
        let asked = crate::net::client(Duration::from_secs(10))
            .post("http://supervisor/addons/self/restart")
            .bearer_auth(&token)
            .send()
            .await;
        if let Err(error) = asked {
            tracing::warn!(%error, "the Supervisor did not take the restart; its watchdog has to");
        }
    }
    std::process::exit(RESTART_EXIT_CODE)
}

/// Replace this process with a new start of the same program, with the same
/// arguments and environment. Returns only when that failed.
#[cfg(unix)]
fn replace_process() -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let program = match std::env::current_exe() {
        Ok(path) => program_path(path),
        Err(error) => return error,
    };
    let mut args = std::env::args_os();
    let mut command = std::process::Command::new(program);
    if let Some(name) = args.next() {
        command.arg0(name);
    }
    command.args(args).exec()
}

#[cfg(not(unix))]
fn replace_process() -> std::io::Error {
    std::io::ErrorKind::Unsupported.into()
}

/// Linux names a program whose file was replaced while it ran
/// `<path> (deleted)`. The file that is at the path now is the one to start.
#[cfg(any(unix, test))]
fn program_path(running: PathBuf) -> PathBuf {
    match running.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
        Some(path) => PathBuf::from(path),
        None => running,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    async fn store_with_run(zone: &str) -> Arc<Mutex<Connection>> {
        let mut c = Connection::open_in_memory().unwrap();
        crate::persistence::runner::run(&mut c).unwrap();
        let db = Arc::new(Mutex::new(c));
        let now = chrono::Utc::now().timestamp();
        ActiveRunsStore::new(db.clone())
            .arm(
                zone.to_string(),
                "opensprinkler".to_string(),
                now,
                now + 600,
            )
            .await
            .unwrap();
        db
    }

    async fn asked_within_a_moment(restart: &RestartSignal) -> bool {
        tokio::time::timeout(Duration::from_millis(50), restart.asked())
            .await
            .is_ok()
    }

    // What `main` does with the signal is `tests/restart.rs`'s to check: it
    // takes a process. A zone actively watering must 409 without force.
    #[tokio::test]
    async fn restart_refuses_while_watering() {
        let db = store_with_run("back_yard").await;
        let restart = RestartSignal::default();
        let app = router(Some(db), restart.clone());
        let send = |body: &'static str| {
            app.clone().oneshot(
                Request::post("/restart")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
        };
        let resp = send("{}").await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["error"], "watering_in_progress");
        assert!(v["detail"].as_str().unwrap().contains("back_yard"));
        assert!(!asked_within_a_moment(&restart).await);

        let resp = send(r#"{"force":true}"#).await.unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert!(asked_within_a_moment(&restart).await);
    }

    #[test]
    fn a_program_replaced_on_disk_starts_from_its_path() {
        let path = |p: &str| program_path(PathBuf::from(p));
        assert_eq!(path("/app/localsky"), PathBuf::from("/app/localsky"));
        assert_eq!(
            path("/app/localsky (deleted)"),
            PathBuf::from("/app/localsky")
        );
    }
}
