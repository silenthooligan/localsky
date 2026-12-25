//! One live stream for a page.
//!
//! `GET /api/v1/live/stream` sends what a page shows live over a single
//! connection: `weather`, `irrigation` and `forecast` events, each a whole
//! snapshot in the shape its own route serves. Over plain HTTP a browser opens
//! at most six connections to one address, and a stream holds one for as long
//! as its tab is open. With a stream for each of the three, a second tab left
//! none free, and a third did not load at all.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::get;
use axum::Router;
use futures::{Stream, StreamExt};

use crate::first_frame::PageStores;

pub fn router(stores: PageStores) -> Router {
    Router::new()
        .route("/stream", get(stream))
        .with_state(stores)
}

async fn stream(
    State(stores): State<PageStores>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let events = live_events(stores, Duration::from_secs(30))
        .map(|(name, data)| Ok(Event::default().event(name).data(data)));
    Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

/// Which snapshots the page is owed.
#[derive(Clone, Copy, Default)]
struct Due {
    weather: bool,
    irrigation: bool,
    forecast: bool,
}

fn live_events(
    stores: PageStores,
    refresh: Duration,
) -> impl Stream<Item = (&'static str, String)> {
    let mut weather = stores.weather.subscribe();
    let mut irrigation = stores.irrigation.subscribe();
    let mut forecast = stores.forecast.subscribe();
    // It starts with everything there is, so only what comes after counts as
    // a change. A fresh receiver reports the last write once more.
    weather.mark_unchanged();
    irrigation.mark_unchanged();
    forecast.mark_unchanged();
    async_stream::stream! {
        let mut clock = tokio::time::interval_at(tokio::time::Instant::now() + refresh, refresh);
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // The page may have been opened a while ago: it starts with everything.
        let mut due = Due { weather: true, irrigation: true, forecast: true };
        let mut day = today();
        loop {
            // No lock or watch guard survives a yield or network backpressure.
            if due.weather {
                yield ("weather", json(&stores.weather_now(chrono::Utc::now().timestamp())));
            }
            if due.irrigation {
                yield ("irrigation", json(&*stores.irrigation.snapshot()));
            }
            if due.forecast {
                yield ("forecast", json(&stores.forecast_today()));
            }
            due = tokio::select! {
                changed = weather.changed() => {
                    if changed.is_err() { break; }
                    Due { weather: true, ..Due::default() }
                }
                changed = irrigation.changed() => {
                    if changed.is_err() { break; }
                    Due { irrigation: true, ..Due::default() }
                }
                // The sky is judged from the forecast hour too.
                changed = forecast.changed() => {
                    if changed.is_err() { break; }
                    Due { weather: true, forecast: true, ..Due::default() }
                }
                // The sun and freshness move on when every sensor has stopped,
                // and at midnight the forecast's days get new names.
                _ = clock.tick() => {
                    let now = today();
                    Due { weather: true, forecast: std::mem::replace(&mut day, now) != now, ..Due::default() }
                }
            };
        }
    }
}

fn today() -> Option<crate::engine::clock::CivilDay> {
    crate::timeutil::deployment_calendar().date_of(chrono::Utc::now().timestamp())
}

fn json(snapshot: &impl serde::Serialize) -> String {
    serde_json::to_string(snapshot).unwrap_or_else(|_| "{}".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::pin_mut;

    #[tokio::test(start_paused = true)]
    async fn a_page_gets_everything_once_and_then_what_changed() {
        let stores = PageStores::sample();
        let opened = tokio::time::Instant::now();
        let events = live_events(stores.clone(), Duration::from_secs(30));
        pin_mut!(events);
        let mut names = Vec::new();
        for _ in 0..3 {
            names.push(events.next().await.unwrap().0);
        }
        assert_eq!(names, ["weather", "irrigation", "forecast"]);

        stores.irrigation.store(crate::model::IrrigationSnapshot {
            refresh_failed: true,
            ..Default::default()
        });
        let (name, data) = events.next().await.unwrap();
        assert_eq!(name, "irrigation");
        let sent: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert_eq!(sent["refresh_failed"], true);

        // Nothing moved: only the weather, whose sky follows the clock.
        assert!(opened.elapsed() < Duration::from_secs(1));
        assert_eq!(events.next().await.unwrap().0, "weather");
        assert!(opened.elapsed() >= Duration::from_secs(30));
        assert_eq!(events.next().await.unwrap().0, "weather");
    }

    #[tokio::test]
    async fn a_reading_nobody_has_is_null_here_too() {
        let events = live_events(PageStores::empty(), Duration::from_secs(30));
        pin_mut!(events);
        let (_, data) = events.next().await.unwrap();
        let sent: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert!(sent["air_temp_f"].is_null());
    }
}
