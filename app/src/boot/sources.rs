// Boot phase 6: the weather sources.
//
// One bus. The receiver adapters (Ecowitt local POST, HTTP webhook)
// publish on it from /ingest; every polling adapter's run loop is
// spawned against it under a restarting supervisor; the recorder turns
// its observations into sensor_history rows and the two liveness maps
// /api/health reads; the snapshot bridge and the forecast bridge
// arbitrate it into the live stores. The runner starts the adapters here
// and again with each save that changes them.

use std::sync::Arc;

use crate::persistence::SensorHistoryStore;
use crate::ports::weather_source::SourceBus;
use crate::runtime::{SourceParts, SourceRunner};
use crate::sources::{SourceLastSeen, SourceReachability};

use super::config::BootConfig;
use super::storage::Storage;
use super::stores::Stores;

/// What the sources phase yields.
pub struct Sources {
    pub bus: SourceBus,
    pub runner: SourceRunner,
    /// The sensor history handle /api/health and /ingest write and read;
    /// None when the database could not be opened.
    pub sensor_history: Option<SensorHistoryStore>,
    /// Per-source last observation, this boot only.
    pub last_seen: SourceLastSeen,
    /// Per-source last successful fetch, the reachability twin of
    /// `last_seen`: a reachable-but-quiet rain authority reads
    /// `watching`, never `offline`.
    pub reachable: SourceReachability,
}

pub async fn start(storage: &Storage, config: &BootConfig, stores: &Stores) -> Sources {
    let (bus, _rx) = tokio::sync::broadcast::channel(256);
    let sensor_history = sensor_history(storage, config);
    if storage.history_conn.is_some() {
        move_old_readings(storage.history_path.clone());
    }
    let last_seen = SourceLastSeen::default();
    let reachable = SourceReachability::default();
    let runner = SourceRunner::new(SourceParts {
        tasks: stores.tasks.clone(),
        bus: bus.clone(),
        weather: stores.tempest.clone(),
        reachable: reachable.clone(),
        config: config.store.clone(),
        kept: storage.upstream_cache(),
        demo: storage.demo_mode,
    });
    crate::sources::bus_recorder::spawn(
        &stores.tasks,
        bus.clone(),
        sensor_history.clone(),
        last_seen.clone(),
        reachable.clone(),
    );
    // Subscribe the bridges BEFORE any source spawns, so the first emit
    // is not dropped (broadcast delivers only to live receivers, but
    // buffers from the moment of subscribe()).
    let forecast_rx = bus.subscribe();
    if let Some(conn) = storage.history_conn.clone() {
        crate::forecast_feed::archive::spawn(
            &stores.tasks,
            stores.forecast.clone(),
            crate::persistence::forecast_archive::ForecastArchiveStore::new(conn),
        );
    }
    let snapshot_rx = bus.subscribe();
    stores
        .forecast
        .tracks
        .configure(&config.cfg.clone().unwrap_or_default());

    if !storage.demo_mode {
        if let Some(cfg) = config.cfg.as_ref() {
            publish_forecast_priority(cfg, config);
        }
        // Which bus-publishing sources may claim station liveness: a real
        // live station yes, a forecast source (display only) no.
        crate::sources::snapshot_bridge::spawn(
            &stores.tasks,
            snapshot_rx,
            stores.tempest.clone(),
            runner.live_current(),
        );
        crate::sources::forecast_bridge::spawn(
            &stores.tasks,
            forecast_rx,
            stores.forecast.clone(),
            // The SWAPPABLE handle: a hot-reloaded provider or ranking
            // change re-arbitrates without a restart.
            config.forecast_priority.clone(),
        );
        crate::forecast_feed::tracks::spawn(
            &stores.tasks,
            bus.clone(),
            stores.forecast.tracks.clone(),
            config.store.clone(),
        );
    }

    if config.cfg.is_none() {
        tracing::info!(
            config = %config.path,
            "no localsky.toml yet; receiver sources idle, /ingest/* returns 503 until the wizard writes one"
        );
    }
    // Without settings this starts Open-Meteo, which waits for a place.
    let cfg = config.cfg.clone().unwrap_or_default();
    runner.apply(&cfg).await;
    let receivers = runner.receivers().load_full();
    tracing::info!(
        config = %config.path,
        ecowitt_receivers = receivers.ecowitt.len(),
        webhook_receivers = receivers.webhooks.len(),
        "settings/wizard/health/ingest routes mounted"
    );

    Sources {
        bus,
        runner,
        sensor_history,
        last_seen,
        reachable,
    }
}

/// Move the readings that a release before 1.2.4 stored into the smaller
/// table, while the app runs. The move has a handle of its own: no read waits
/// for it, and a write waits for one batch at most. It begins two minutes after
/// the start, so that it takes nothing from it, and ends at once when there is
/// nothing to move.
fn move_old_readings(path: String) {
    async fn attempt(path: &str) -> anyhow::Result<()> {
        let conn = rusqlite::Connection::open(path)?;
        crate::persistence::prepare_writer(&conn);
        SensorHistoryStore::new(Arc::new(tokio::sync::Mutex::new(conn)))
            .move_old_readings()
            .await?;
        Ok(())
    }
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(120)).await;
        while let Err(error) = attempt(&path).await {
            tracing::warn!(
                %error,
                "stored sensor readings could not all be moved to the smaller table; none is \
                 lost, and the move goes on in ten minutes"
            );
            tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        }
    });
}

/// The sensor history of the receivers and of /api/health, on the connections
/// everybody shares: a reading waits its turn among the other writes, and what a
/// page asks for is read beside them. None when the database did not open.
fn sensor_history(storage: &Storage, config: &BootConfig) -> Option<SensorHistoryStore> {
    let history = storage.history.clone()?;
    Some(SensorHistoryStore::new(history).with_retention_policy(config.retention.clone()))
}

/// Forecast priority is USER-controlled: each enabled forecast source's
/// `priority` decides which drives the forecast (higher wins; ties keep
/// the incumbent), and the forecast_provider pin, if set, is bumped to
/// the winning priority. An implicit Open-Meteo has no entry, so it
/// defaults to 0 in the bridge: lowest, the failover.
fn publish_forecast_priority(cfg: &crate::config::schema::Config, config: &BootConfig) {
    let forecast_priority = crate::runtime::forecast_priority_map(cfg);
    if let Some(pinned) = cfg.forecast_provider.as_deref() {
        if forecast_priority.contains_key(pinned) {
            tracing::info!(
                provider = %pinned,
                priority = forecast_priority.get(pinned).copied().unwrap_or_default(),
                "forecast_provider pin: forcing chosen forecast source to win"
            );
        } else {
            tracing::warn!(
                provider = %pinned,
                "forecast_provider names no enabled forecast source; ignoring pin"
            );
        }
    }
    config.forecast_priority.store(Arc::new(forecast_priority));
}
