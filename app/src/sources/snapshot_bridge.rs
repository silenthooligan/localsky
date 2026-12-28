// Bridges the merged source bus into the live TempestStore snapshot.
//
// The web dashboard SSE, GET /api/snapshot, and every HA weather entity read
// the SAME TempestStore snapshot. Historically only Tempest UDP / demo /
// Blitzortung wrote it, so a user on Ecowitt / Open-Meteo / NWS / HA-passthrough
// / Davis / Ambient saw an EMPTY dashboard even though their source was happily
// publishing on the bus. This consumer carries those bus observations into the
// snapshot via TempestStore::apply_source_fields, so every source populates the
// dashboard + HA entities.
//
// CRITICAL containment: only sources whose SourceCaps.live_current is true
// stamp the snapshot's last_packet_epoch. A forecast source (NWS/Open-Meteo/
// MetNorway/PirateWeather) populates the DISPLAY fields but must NOT be treated
// as a live station by the irrigation engine's resolve_current_conditions, or
// forecast numbers get fed into a real run/skip decision. The live_current map
// is built from each source's own capabilities(); an id we can't classify
// defaults to false (conservative: never claim station-liveness we're unsure of).

use std::collections::HashMap;
use std::sync::Arc;

use arc_swap::ArcSwap;
use tokio::sync::{broadcast, Mutex};
use tracing::{debug, info};

use crate::live_weather::TempestStore;
use crate::ports::weather_source::SourceEvent;
use crate::tasks::Tasks;

/// Spawn the bus -> snapshot bridge. Runs for the process lifetime.
pub fn spawn(
    tasks: &Tasks,
    rx: broadcast::Receiver<SourceEvent>,
    store: Arc<TempestStore>,
    // Read for each reading: a save changes which sources there are.
    live_current: Arc<ArcSwap<HashMap<String, bool>>>,
) {
    // One receiver for every start of the task. For an install with no LAN
    // station this bridge IS the dashboard and engine data path, so a panic
    // over one event costs that event and no other.
    let own = (Arc::new(Mutex::new(rx)), store, live_current);
    tasks.supervise_events("snapshot_bridge", own, |beat, own| async move {
        let (rx, store, live_current) = own;
        let mut rx = rx.lock().await;
        info!(
            sources = live_current.load().len(),
            "snapshot bridge started (non-Tempest sources -> live snapshot)"
        );
                loop {
                    match beat.while_waiting(rx.recv()).await {
                        Ok(SourceEvent::Observation {
                            source_id,
                            fields,
                            at_epoch,
                        }) => {
                            if at_epoch <= 0 || at_epoch > chrono::Utc::now().timestamp() {
                                debug!(source_id = %source_id, "discarding observation with invalid future or absent timestamp");
                                continue;
                            }
                            let lc = live_current.load().get(&source_id).copied().unwrap_or(false);
                            store.apply_received_fields(&fields, at_epoch, chrono::Utc::now().timestamp(), lc, &source_id);
                            debug!(
                                source_id = %source_id,
                                fields = fields.len(),
                                live_current = lc,
                                "snapshot bridge applied source fields"
                            );
                        }
                        Ok(SourceEvent::Strikes { strikes, .. }) => {
                            store.apply_strikes(&strikes);
                        }
                        Ok(SourceEvent::Reachability {
                            source_id,
                            reachable: false,
                        }) => {
                            store.invalidate_flow_source(&source_id);
                        }
                        Ok(SourceEvent::Identity {
                            station_serial,
                            hub_serial,
                            ..
                        }) => {
                            store.apply_identity(&station_serial, &hub_serial);
                        }
                        // KeyedReading (zone-bound soil channels) and positive
                        // reachability edges carry no new global field value.
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            debug!(
                                skipped = n,
                                "snapshot bridge lagged; some observations dropped"
                            );
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            info!("snapshot bridge: bus closed, exiting");
                            break;
                        }
                    }
                }
    });
}
