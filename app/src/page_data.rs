//! Where the first frame of a page comes from: the stores are read here, and
//! what is read leaves as the plain values of `first_frame`, which names
//! nothing of the server. `boot::api` puts them in the page's context.

use crate::auth::middleware::{AuthRequired, RequestIdentity};
use crate::components::about::AboutRows;
use crate::components::historyview::{LogAsk, LogRows};
use crate::components::irrigation::daily::TodayRows;
use crate::components::rules::RuleRows;
use crate::components::settings::DeviceRows;
use crate::components::units_fmt::DeviceUnits;
use crate::first_frame::{FirstFrame, Live, PageRows, PLAIN_COOKIE};
use crate::forecast::snapshot::ForecastSnapshot;
use crate::ports::config_store::ConfigStore;
use crate::tempest::state::Snapshot;
use axum::http::{header, request::Parts, HeaderMap};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;

/// What the server draws a page from, and keeps it up to date with
/// (`api::live`).
#[derive(Clone)]
pub struct PageStores {
    pub weather: Arc<crate::live_weather::TempestStore>,
    pub irrigation: Arc<crate::refresher::IrrigationStore>,
    pub forecast: Arc<crate::forecast_feed::store::ForecastStore>,
}

impl PageStores {
    pub fn weather_now(&self, now: i64) -> Snapshot {
        crate::live_weather::sky::served(&self.weather, &self.forecast, now)
    }

    pub fn forecast_today(&self) -> ForecastSnapshot {
        crate::api::forecast::current_calendar_view(&self.forecast.snapshot())
    }

    /// Stores of a running install, each written once.
    #[cfg(test)]
    pub fn sample() -> Self {
        let stores = Self::empty();
        stores.irrigation.store(crate::model::IrrigationSnapshot {
            timezone: "America/Chicago".into(),
            ha_reachable: true,
            last_refresh_epoch: chrono::Utc::now().timestamp(),
            zones: vec![crate::model::ZoneState {
                name: "Beds".into(),
                slug: "beds".into(),
                running_known: true,
                ..Default::default()
            }],
            ..Default::default()
        });
        stores.forecast.store(ForecastSnapshot {
            timezone: "America/Chicago".into(),
            ..Default::default()
        });
        stores
    }

    #[cfg(test)]
    pub fn empty() -> Self {
        Self {
            weather: Arc::new(crate::live_weather::TempestStore::new()),
            irrigation: Arc::new(crate::refresher::IrrigationStore::new()),
            forecast: Arc::new(crate::forecast_feed::store::ForecastStore::new()),
        }
    }

    /// The frame for one request. `site` is the configured place.
    pub fn frame(&self, parts: &Parts, site: Option<(f64, f64)>) -> FirstFrame {
        let now_epoch = chrono::Utc::now().timestamp();
        let live = starts_full(parts)
            .then(|| self.live(now_epoch, site))
            .flatten();
        let rows = parts.extensions.get::<PageRows>();
        FirstFrame {
            now_epoch,
            phone: is_phone(&parts.headers),
            units: device_units(&parts.headers),
            signed_out: signed_out(parts),
            rows: live.as_ref().and(rows).cloned(),
            live: live.map(Box::new),
        }
    }

    /// The irrigation snapshot as its own route serves it.
    pub(crate) fn irrigation_now(&self) -> crate::model::IrrigationSnapshot {
        (*self.irrigation.snapshot()).clone().for_the_household()
    }

    fn live(&self, now_epoch: i64, site: Option<(f64, f64)>) -> Option<Live> {
        let irrigation = self.irrigation_now();
        // Without a zone, times are written in the viewer's own, which
        // the server cannot know. That is an install without a place, or
        // the seconds before the first refresh.
        if irrigation.timezone.is_empty() {
            return None;
        }
        let live = Live {
            weather: self.weather_now(now_epoch),
            irrigation,
            forecast: self.forecast_today(),
            site,
        };
        read_back(&live)
    }
}

/// A value as the browser will read it from the page.
fn read_back<T: Serialize + serde::de::DeserializeOwned>(value: &T) -> Option<T> {
    serde_json::to_string(value)
        .and_then(|text| serde_json::from_str(&text))
        .inspect_err(|error| tracing::warn!(%error, "the page starts without its readings"))
        .ok()
}

/// How long a page waits for its rows.
pub const ROWS_LIMIT: Duration = Duration::from_millis(300);

/// Where the rows of a page are read: the same functions its own requests
/// are answered by.
#[derive(Clone)]
pub struct RowStores {
    /// For the time zone, which decides where a day begins.
    pub irrigation: Arc<crate::refresher::IrrigationStore>,
    pub history: Option<crate::persistence::Database>,
    pub devices: crate::devices::DeviceRegistry,
    pub config: Arc<crate::config_files::FileConfigStore>,
    /// For the suggestions; `None` without a database.
    pub tuning: Option<Arc<crate::tuning::TuningHandles>>,
    /// For About: how the installation is doing, and the newest version.
    pub health: crate::api::health::HealthState,
    pub updates: crate::updates::Updates,
    /// `ROWS_LIMIT`, and more in a test that is about the rows.
    pub wait: Duration,
}

impl RowStores {
    /// The rows of the page at this address, if it lists any.
    async fn read(&self, path: &str, search: &str) -> Option<PageRows> {
        if path.trim_end_matches('/') == "/history" {
            let live = self.irrigation.snapshot();
            let (timezone, units) = (live.timezone.clone(), live.units);
            let ask = LogAsk::of(search);
            let days = LogRows::reach(&ask, &timezone, chrono::Utc::now().timestamp());
            let window =
                crate::api::irrigation::read_history(self.history.clone()?, days, ask.daily, units)
                    .await
                    .ok()?;
            return Some(PageRows::History(LogRows::first_of(window, &ask, timezone)));
        }
        if path.trim_end_matches('/') == "/irrigation" {
            let suggestions = async {
                let days = crate::engine::tuning::DEFAULT_WINDOW_DAYS;
                crate::tuning::generate_report(self.tuning.as_deref()?, days)
                    .await
                    .ok()
            };
            let days = TodayRows::DAYS;
            let units = self.irrigation.snapshot().units;
            let history =
                crate::api::irrigation::read_history(self.history.clone()?, days, true, units);
            let (history, suggestions) = tokio::join!(history, suggestions);
            return Some(PageRows::Irrigation(TodayRows::new(
                history.ok()?,
                suggestions,
            )));
        }
        if DeviceRows::opens_at(path, search) {
            let (config, revision) = self.config.current().await.ok()?;
            let devices = crate::api::devices::read_devices(
                self.devices.clone(),
                self.history.clone(),
                Some(self.config.clone()),
                &self.irrigation.snapshot(),
            )
            .await;
            let mut config = crate::api::config::as_shown(&config).ok()?;
            // As if the page had read it itself: its save names this.
            config[crate::components::config_client::REVISION] = revision.to_string().into();
            let services = crate::sources::cloud_catalog::cloud_kinds()
                .iter()
                .filter_map(crate::sources::cloud_catalog::cloud_meta)
                .map(|meta| meta.kind.to_string())
                .collect();
            return DeviceRows::new(&devices, services, config).map(PageRows::Devices);
        }
        if path.trim_end_matches('/') == "/rules" {
            if !RuleRows::opens_on_decisions(search) {
                let config = self.config.load().await.ok()?;
                let config = crate::api::config::as_shown(&config).ok()?;
                return Some(PageRows::Rules(RuleRows::of_config(&config)));
            }
            let live = self.irrigation.snapshot();
            let (timezone, units) = (live.timezone.clone(), live.units);
            let to = chrono::Utc::now().timestamp();
            let from = to - RuleRows::DAYS * 86_400;
            let decided = crate::persistence::VerdictHistoryStore::new(self.history.clone()?)
                .window(from, to)
                .await
                .ok()?;
            let mut decided = crate::api::irrigation::household_decisions(decided, units);
            decided.reverse();
            return Some(PageRows::Rules(RuleRows::of_decisions(decided, &timezone)));
        }
        if path.trim_end_matches('/') == "/about" {
            let health = crate::api::health::health_report(self.health.clone(), true);
            let (health, updates) = tokio::join!(health, self.updates.status());
            return AboutRows::new(&health, &updates).map(PageRows::About);
        }
        None
    }
}

/// Leave the rows of the page with the request for it, in front of the
/// drawing. A signed-out visitor's request reads nothing.
pub async fn with_rows(
    axum::extract::State(stores): axum::extract::State<RowStores>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let (mut parts, body) = request.into_parts();
    if starts_full(&parts) {
        let search = parts.uri.query().unwrap_or_default();
        let read = stores.read(parts.uri.path(), search);
        let rows = tokio::time::timeout(stores.wait, read).await.ok().flatten();
        if let Some(rows) = rows.as_ref().and_then(read_back) {
            parts.extensions.insert(rows);
        }
    }
    next.run(axum::extract::Request::from_parts(parts, body))
        .await
}

/// Whether a page starts with values in it: its reader may have them, and
/// did not ask for an empty one.
fn starts_full(parts: &Parts) -> bool {
    may_read(parts) && cookie(&parts.headers, PLAIN_COOKIE).is_none()
}

/// Whoever may read `/api/v1/snapshot` may have it in the page; the routes
/// of `PageRows` are open to the same callers. The gate
/// (`auth::middleware`) has marked the request; one it has not marked gets
/// nothing, and neither does the sign-in page of an install that asks for
/// a sign-in.
fn may_read(parts: &Parts) -> bool {
    match (
        parts.extensions.get::<AuthRequired>(),
        parts.extensions.get::<RequestIdentity>(),
    ) {
        (_, Some(RequestIdentity::User(_) | RequestIdentity::TrustedNetwork)) => true,
        (Some(AuthRequired(required)), Some(RequestIdentity::Anonymous)) => !required,
        _ => false,
    }
}

/// The gate lets such a caller have the sign-in page and little else. A
/// request it has not marked is not called signed out: that page would
/// stand still for somebody who may read.
fn signed_out(parts: &Parts) -> bool {
    matches!(
        (
            parts.extensions.get::<AuthRequired>(),
            parts.extensions.get::<RequestIdentity>(),
        ),
        (Some(AuthRequired(true)), Some(RequestIdentity::Anonymous))
    )
}

/// What the device that asks chose for itself in Settings, Units.
pub(crate) fn device_units(headers: &HeaderMap) -> DeviceUnits {
    cookie(headers, crate::components::units_fmt::UNITS_COOKIE)
        .and_then(DeviceUnits::from_cookie)
        .unwrap_or_default()
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
}

/// The hint Chromium sends, or the word every phone browser has in its
/// user agent. A wrong guess costs one change of layout once the page runs.
fn is_phone(headers: &HeaderMap) -> bool {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    match text("sec-ch-ua-mobile") {
        Some(hint) => hint == "?1",
        None => text("user-agent").is_some_and(|agent| agent.contains("Mobi")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(
        required: Option<bool>,
        who: Option<RequestIdentity>,
        headers: &[(&str, &str)],
    ) -> Parts {
        let mut request = axum::http::Request::get("/");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut parts = request.body(()).unwrap().into_parts().0;
        if let Some(required) = required {
            parts.extensions.insert(AuthRequired(required));
        }
        if let Some(who) = who {
            parts.extensions.insert(who);
        }
        parts
    }

    #[test]
    fn only_a_caller_who_may_read_the_snapshot_gets_it_in_the_page() {
        use RequestIdentity::{Anonymous, TrustedNetwork, User};
        let sent = |required, who| {
            let frame = PageStores::sample().frame(&request(required, who, &[]), Some((1.0, 2.0)));
            frame.live.is_some()
        };
        assert!(sent(Some(true), Some(User(1))));
        assert!(sent(Some(true), Some(TrustedNetwork)));
        assert!(sent(Some(false), Some(Anonymous)));
        // The sign-in page, and a request the gate never saw.
        assert!(!sent(Some(true), Some(Anonymous)));
        assert!(!sent(Some(true), None));
        assert!(!sent(Some(false), None));
        assert!(!sent(None, Some(Anonymous)));
        assert!(!sent(None, None));
    }

    #[test]
    fn only_a_caller_who_still_has_to_sign_in_gets_a_page_that_asks_for_nothing() {
        use RequestIdentity::{Anonymous, TrustedNetwork, User};
        let signed_out = |required, who| {
            let parts = request(required, who, &[]);
            PageStores::sample().frame(&parts, None).signed_out
        };
        assert!(signed_out(Some(true), Some(Anonymous)));
        assert!(!signed_out(Some(true), Some(User(1))));
        assert!(!signed_out(Some(true), Some(TrustedNetwork)));
        assert!(!signed_out(Some(false), Some(Anonymous)));
        assert!(!signed_out(Some(true), None));
        assert!(!signed_out(None, None));
    }

    #[test]
    fn the_request_says_what_the_first_frame_looks_like() {
        let open = Some(RequestIdentity::Anonymous);
        let frame = |headers: &[(&str, &str)]| {
            PageStores::sample().frame(&request(Some(false), open, headers), None)
        };
        assert!(!frame(&[]).phone);
        assert!(frame(&[("user-agent", "Mozilla/5.0 (iPhone) Mobile/15E148 Safari")]).phone);
        assert!(!frame(&[("user-agent", "Mozilla/5.0 (X11; Linux) Firefox/162.0")]).phone);
        // The hint wins over the user agent.
        let hinted = [("sec-ch-ua-mobile", "?0"), ("user-agent", "Android Mobile")];
        assert!(!frame(&hinted).phone);

        let metric = frame(&[("cookie", "a=b; localsky_units=d1111111; c=d")]).units;
        assert!(metric.twelve_hour);
        assert!(metric.own.is_some_and(|own| own.temp_c && own.area_metric));
        assert_eq!(
            frame(&[("cookie", "localsky_units=junk")]).units,
            DeviceUnits::default()
        );

        assert!(frame(&[]).live.is_some());
        assert!(frame(&[("cookie", "localsky_plain=1")]).live.is_none());
        // Nobody knows the zone yet, so nobody but the browser can write
        // a time.
        let parts = request(Some(false), open, &[]);
        assert!(PageStores::empty().frame(&parts, None).live.is_none());
    }

    #[test]
    fn both_sides_start_from_the_same_bytes() {
        let parts = request(Some(false), Some(RequestIdentity::Anonymous), &[]);
        let sent = serde_json::to_string(&PageStores::sample().frame(&parts, None)).unwrap();
        let read: FirstFrame = serde_json::from_str(&sent).unwrap();
        assert_eq!(serde_json::to_string(&read).unwrap(), sent);
    }
}
