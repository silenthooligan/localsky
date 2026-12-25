//! What a page is drawn from before its first live update.
//!
//! The server reads the stores once for a page, draws the page from that, and
//! writes the same values into it (`SharedValue`). The browser starts from
//! them, so the page shows the yard while the program is still downloading and
//! both sides build the same tree. Three rules keep it that way:
//!
//! - Both start from the same bytes: the server draws from what it reads back
//!   from its own JSON. A value that does not survive that is not sent, and the
//!   page starts empty, as it does for a caller who may not see the data and
//!   on an install whose time zone nobody knows.
//! - Until the browser has taken the page over, "now" is the server's
//!   (`timefmt::now_epoch`), and so are the viewer's units and clock.
//! - A page that carries readings is never stored (`Cache-Control: no-store`),
//!   so going back cannot show old values as current.
//!
//! The readings are in memory and the same for every page. A page that lists
//! stored rows (`PageRows`) needs those its address names, read from the
//! database or the config. The drawing cannot wait for a store, so
//! `server::with_rows` reads them in front of it and leaves them with the
//! request, under the same three rules. When the read takes too long, the page
//! starts without them and asks by itself.

use crate::components::historyview::LogRows;
use crate::components::settings::DeviceRows;
use crate::components::units_fmt::DeviceUnits;
use crate::forecast::snapshot::ForecastSnapshot;
use crate::model::IrrigationSnapshot;
use crate::tempest::state::Snapshot;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

/// A page starts empty for a browser that sends this cookie: the last page
/// could not be taken over (`lib.rs`), or a test asks for it.
pub const PLAIN_COOKIE: &str = "localsky_plain";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FirstFrame {
    /// The server's clock when the values were read.
    pub now_epoch: i64,
    /// The request came from a phone, so the page starts with its layout.
    pub phone: bool,
    /// The units and clock this device chose.
    pub units: DeviceUnits,
    /// The install asks for a sign-in and this caller has not signed in, so
    /// the page asks for no reading (`components::connection`).
    pub signed_out: bool,
    /// The readings; `None` when the caller may not see them.
    pub live: Option<Box<Live>>,
    /// The rows of a page that lists stored ones; never without the readings.
    pub rows: Option<PageRows>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Live {
    pub weather: Snapshot,
    pub irrigation: IrrigationSnapshot,
    pub forecast: ForecastSnapshot,
    /// Where the install is, for the sun over the sky glyphs. `None` when no
    /// place is set.
    pub site: Option<(f64, f64)>,
}

/// What the first requests of such a page would answer, cut to what it shows
/// when it opens.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PageRows {
    History(LogRows),
    Devices(DeviceRows),
}

impl PageRows {
    /// The rows of the page being drawn or taken over, for the component that
    /// shows them. `None` for one the reader comes to later: it asks for what
    /// is stored by then.
    pub fn brought() -> Option<Self> {
        #[cfg(all(feature = "hydrate", not(feature = "ssr")))]
        if !crate::timefmt::page_is_starting() {
            return None;
        }
        use_context::<Self>()
    }
}

/// The clock and the units of the page being drawn, for code without a
/// `FirstFrame` at hand (`timefmt`).
#[derive(Debug, Clone, Copy)]
pub struct PageClock {
    pub now_epoch: i64,
    pub twelve_hour: bool,
}

impl FirstFrame {
    /// The frame this page starts from, the same on the server and in the
    /// browser. Called once, first thing in `App`.
    pub fn take() -> Self {
        let frame = SharedValue::new(|| {
            use_context::<Self>().unwrap_or_else(|| Self {
                now_epoch: chrono::Utc::now().timestamp(),
                ..Self::default()
            })
        })
        .into_inner();
        #[cfg(all(feature = "hydrate", not(feature = "ssr")))]
        crate::timefmt::start_page(frame.now_epoch, frame.units.twelve_hour);
        #[cfg(feature = "ssr")]
        provide_context(PageClock {
            now_epoch: frame.now_epoch,
            twelve_hour: frame.units.twelve_hour,
        });
        frame
    }
}

/// Start the browser's half: panics go to the console, and one that keeps the
/// page from being taken over loads it again, once, without readings. The
/// server's drawing would otherwise stay on screen with nothing behind it.
#[cfg(all(feature = "hydrate", not(feature = "ssr")))]
pub fn guard_start() {
    std::panic::set_hook(Box::new(|info| {
        console_error_panic_hook::hook(info);
        if !crate::timefmt::page_is_starting() || has_cookie(PLAIN_COOKIE) {
            return;
        }
        write_cookie(PLAIN_COOKIE, "1", 300);
        // Without cookies the next page would start the same way, and again.
        if has_cookie(PLAIN_COOKIE) {
            if let Some(window) = web_sys::window() {
                let _ = window.location().reload();
            }
        }
    }));
}

#[cfg(all(feature = "hydrate", not(feature = "ssr")))]
fn has_cookie(name: &str) -> bool {
    let cookies = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| js_sys::Reflect::get(&d, &"cookie".into()).ok())
        .and_then(|c| c.as_string())
        .unwrap_or_default();
    cookies
        .split(';')
        .any(|pair| pair.trim().split('=').next() == Some(name))
}

/// A cookie of this origin, for what the server must know before it draws.
#[cfg(feature = "hydrate")]
pub fn write_cookie(name: &str, value: &str, max_age_s: u32) {
    if let Some(document) = web_sys::window().and_then(|w| w.document()) {
        let line = format!("{name}={value}; Path=/; Max-Age={max_age_s}; SameSite=Lax");
        let _ = js_sys::Reflect::set(&document, &"cookie".into(), &line.into());
    }
}

#[cfg(feature = "ssr")]
pub use server::{with_rows, PageConfig, PageStores, RowStores, ROWS_LIMIT};

#[cfg(feature = "ssr")]
mod server {
    use super::*;
    use crate::auth::middleware::{AuthRequired, RequestIdentity};
    use crate::components::historyview::LogAsk;
    use crate::ports::config_store::ConfigStore;
    use axum::http::{header, request::Parts, HeaderMap};
    use std::sync::Arc;
    use std::time::Duration;

    /// The configuration as it was when the page was asked for, read once.
    /// `None` before the first setup.
    #[derive(Clone)]
    pub struct PageConfig(pub Option<Arc<crate::config::Config>>);

    /// What the server draws a page from, and keeps it up to date with
    /// (`api::live`).
    #[derive(Clone)]
    pub struct PageStores {
        pub weather: Arc<crate::tempest::TempestStore>,
        pub irrigation: Arc<crate::refresher::IrrigationStore>,
        pub forecast: Arc<crate::forecast::store::ForecastStore>,
    }

    impl PageStores {
        pub fn weather_now(&self, now: i64) -> Snapshot {
            crate::weather::sky::served(&self.weather, &self.forecast, now)
        }

        pub fn forecast_today(&self) -> ForecastSnapshot {
            crate::api::forecast::current_calendar_view(&self.forecast.snapshot())
        }

        /// Stores of a running install, each written once.
        #[cfg(test)]
        pub fn sample() -> Self {
            let stores = Self::empty();
            stores.irrigation.store(IrrigationSnapshot {
                timezone: "America/Chicago".into(),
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
                weather: Arc::new(crate::tempest::TempestStore::new()),
                irrigation: Arc::new(crate::refresher::IrrigationStore::new()),
                forecast: Arc::new(crate::forecast::store::ForecastStore::new()),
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
                units: cookie(&parts.headers, crate::components::units_fmt::UNITS_COOKIE)
                    .and_then(DeviceUnits::from_cookie)
                    .unwrap_or_default(),
                signed_out: signed_out(parts),
                rows: live.as_ref().and(rows).cloned(),
                live: live.map(Box::new),
            }
        }

        fn live(&self, now_epoch: i64, site: Option<(f64, f64)>) -> Option<Live> {
            let irrigation = (*self.irrigation.snapshot()).clone();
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
        pub history: Option<Arc<tokio::sync::Mutex<rusqlite::Connection>>>,
        pub devices: crate::devices::DeviceRegistry,
        pub config: Arc<crate::config::FileConfigStore>,
        /// `ROWS_LIMIT`, and more in a test that is about the rows.
        pub wait: Duration,
    }

    impl RowStores {
        /// The rows of the page at this address, if it lists any.
        async fn read(&self, path: &str, search: &str) -> Option<PageRows> {
            if path.trim_end_matches('/') == "/history" {
                let timezone = self.irrigation.snapshot().timezone.clone();
                let ask = LogAsk::of(search);
                let days = LogRows::reach(&ask, &timezone, chrono::Utc::now().timestamp());
                let window =
                    crate::api::irrigation::read_history(self.history.clone()?, days, ask.daily)
                        .await
                        .ok()?;
                return Some(PageRows::History(LogRows::first_of(window, &ask, timezone)));
            }
            if DeviceRows::opens_at(path, search) {
                let config = self.config.load().await.ok()?;
                let devices = crate::api::devices::read_devices(
                    self.devices.clone(),
                    self.history.clone(),
                    Some(self.config.clone()),
                )
                .await;
                let config = crate::api::config::as_shown(&config).ok()?;
                return DeviceRows::new(&devices, config).map(PageRows::Devices);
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
                let frame =
                    PageStores::sample().frame(&request(required, who, &[]), Some((1.0, 2.0)));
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
}
