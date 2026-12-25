// Rebuild today's rain for the gauges that reset at a set time, from the
// raw readings the bus recorder stored.
//
// Two moments need it: the start, so a restart in the middle of a rainy day
// ends on the same total as no restart, and a reset time saved in Settings,
// so the day so far is right at once rather than from tomorrow.

use std::sync::Arc;

use crate::persistence::SensorHistoryStore;
use crate::ports::weather_source::WeatherField;
use crate::weather::live_store::LiveWeatherStore;

/// Two days of one reading a second.
const MAX_READINGS: usize = 2 * 86_400;

/// Replay the stored readings of `sources` through the live rule. Starts at
/// yesterday's midnight: today's first reading needs one before it, and
/// yesterday holds the reset before that. Returns how many were rebuilt; a
/// source with no stored reading keeps what it has.
pub async fn replay_gauge_days(
    history: Arc<tokio::sync::Mutex<rusqlite::Connection>>,
    store: &LiveWeatherStore,
    sources: &[String],
    now: i64,
) -> usize {
    let Some((from, _)) = crate::timeutil::local_date(now)
        .and_then(|today| today.pred_opt())
        .and_then(crate::timeutil::local_day_bounds_utc)
    else {
        return 0;
    };
    let history = SensorHistoryStore::new(history);
    let mut rebuilt = 0;
    for source in sources {
        match history
            .series_for_channel(
                source.clone(),
                WeatherField::RainTodayIn.history_key().to_string(),
                from.timestamp(),
                now + 1,
                MAX_READINGS,
            )
            .await
        {
            Ok(rows) => {
                let readings: Vec<(i64, f64)> = rows.iter().map(|r| (r.epoch, r.value)).collect();
                if store.replay_gauge(source, &readings, now) {
                    rebuilt += 1;
                }
            }
            Err(error) => tracing::warn!(
                source = %source,
                %error,
                "today's rain could not be rebuilt from history; it counts from the next reading"
            ),
        }
    }
    if rebuilt > 0 {
        tracing::info!(
            sources = rebuilt,
            "rebuilt today's rain from the gauge's readings"
        );
    }
    rebuilt
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::sensor_history::Reading;
    use chrono::TimeZone;
    use std::collections::HashMap;

    const NINE: u32 = 9 * 60;

    /// A local wall-clock instant, clear of every clock change.
    fn local(d: u32, h: u32, mi: u32) -> i64 {
        chrono::Local
            .with_ymd_and_hms(2026, 6, d, h, mi, 0)
            .single()
            .unwrap()
            .timestamp()
    }

    fn day() -> Vec<(i64, f64)> {
        vec![
            (local(9, 8, 50), 0.10),
            (local(9, 9, 5), 0.0),
            (local(9, 18, 0), 0.30),
            (local(9, 23, 55), 0.40),
            (local(10, 0, 5), 0.45),
            (local(10, 6, 0), 0.60),
            (local(10, 8, 55), 0.60),
            (local(10, 9, 5), 0.02),
            (local(10, 11, 0), 0.15),
        ]
    }

    fn gauge_store() -> LiveWeatherStore {
        let store = LiveWeatherStore::new();
        store.set_rain_resets(HashMap::from([("gauge".to_string(), NINE)]));
        store
    }

    fn feed(store: &LiveWeatherStore, readings: &[(i64, f64)]) {
        for &(at, value) in readings {
            store.apply_source_fields(&[(WeatherField::RainTodayIn, value)], at, true, "gauge");
        }
    }

    async fn stored(readings: &[(i64, f64)]) -> Arc<tokio::sync::Mutex<rusqlite::Connection>> {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut conn).unwrap();
        let conn = Arc::new(tokio::sync::Mutex::new(conn));
        SensorHistoryStore::new(conn.clone())
            .insert_many(
                readings
                    .iter()
                    .map(|&(epoch, value)| Reading {
                        epoch,
                        source_id: "gauge".into(),
                        key: "rain_today_in".into(),
                        value,
                    })
                    .collect(),
            )
            .await
            .unwrap();
        conn
    }

    /// Stop at every reading of the second day, restart from the stored
    /// rows, carry on: the total is the one of an uninterrupted run.
    #[tokio::test]
    async fn a_restart_in_a_rainy_day_changes_nothing() {
        let day = day();
        let unbroken = gauge_store();
        feed(&unbroken, &day);
        let expected = unbroken.snapshot().rain_in_today;
        // 0.05 + 0.15 before the reset, 0.02 + 0.13 after it.
        assert!((expected - 0.35).abs() < 1e-9, "{expected}");

        for stop in 5..day.len() {
            let store = gauge_store();
            let now = day[stop - 1].0 + 30;
            let rebuilt =
                replay_gauge_days(stored(&day[..stop]).await, &store, &["gauge".into()], now).await;
            assert_eq!(rebuilt, 1);
            // The source repeats its last value when it reconnects.
            feed(&store, &[(now + 30, day[stop - 1].1)]);
            feed(&store, &day[stop..]);
            let total = store.snapshot().rain_in_today;
            assert!((total - expected).abs() < 1e-9, "stop {stop}: {total}");
        }
    }

    /// A gauge comes back after a silence. Whatever the running app makes of
    /// it, a restart later that day makes the same.
    #[tokio::test]
    async fn a_restart_after_a_silence_changes_nothing() {
        let gauge = ["gauge".to_string()];
        // (last heard, back at, today's rain at the first reading)
        for (heard, back, today) in [
            (local(7, 8, 0), local(10, 7, 0), 0.0),
            (local(8, 10, 0), local(10, 7, 0), 0.0),
            (local(8, 23, 50), local(10, 7, 0), 0.0),
            (local(9, 0, 10), local(10, 7, 0), 0.40),
            (local(7, 8, 0), local(10, 9, 30), 0.40),
            (local(9, 0, 10), local(10, 9, 30), 0.40),
        ] {
            let readings = [
                (heard - 3600, 0.0),
                (heard, 0.0),
                (back, 0.40),
                (back + 1800, 0.45),
            ];
            let live = gauge_store();
            feed(&live, &readings[..3]);
            let first = live.snapshot().rain_in_today;
            assert!((first - today).abs() < 1e-9, "{heard} {back}: {first}");
            feed(&live, &readings[3..]);

            let restarted = gauge_store();
            let now = back + 1830;
            replay_gauge_days(stored(&readings).await, &restarted, &gauge, now).await;
            for store in [&live, &restarted] {
                feed(store, &[(now + 30, 0.45)]);
            }
            let (live, restarted) = (
                live.snapshot().rain_in_today,
                restarted.snapshot().rain_in_today,
            );
            assert!(
                (live - restarted).abs() < 1e-9,
                "{heard} {back}: {live} live, {restarted} after a restart"
            );
        }
    }

    /// The report of issue 175: the total fell at the reset, the user sets
    /// the time, and the day is right at once.
    #[tokio::test]
    async fn a_reset_time_saved_during_the_day_rebuilds_the_day() {
        let day = day();
        let store = LiveWeatherStore::new();
        feed(&store, &day);
        let before = store.snapshot();
        assert_eq!(before.rain_in_today, 0.60, "the stale total is held");
        assert_eq!(before.rain_today_suspect_epoch, Some(local(10, 9, 5)));

        let changed = store.set_rain_resets(HashMap::from([("gauge".to_string(), NINE)]));
        assert_eq!(changed, ["gauge"]);
        replay_gauge_days(stored(&day).await, &store, &changed, local(10, 11, 1)).await;
        let after = store.snapshot();
        assert!((after.rain_in_today - 0.35).abs() < 1e-9);
        assert_eq!(after.rain_today_suspect_source, None);
        assert_eq!(after.rain_today_suspect_epoch, None);
    }

    #[tokio::test]
    async fn no_stored_reading_leaves_the_store_alone() {
        let store = gauge_store();
        feed(&store, &day());
        let rebuilt = replay_gauge_days(
            stored(&[]).await,
            &store,
            &["gauge".into()],
            local(10, 11, 1),
        )
        .await;
        assert_eq!(rebuilt, 0);
        assert!((store.snapshot().rain_in_today - 0.35).abs() < 1e-9);
    }
}
