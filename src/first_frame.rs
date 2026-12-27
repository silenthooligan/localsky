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
//! database or the config, and so does one that shows what the server knows of
//! itself. The drawing cannot wait for a store, so
//! `page_data::with_rows` reads them in front of it and leaves them with the
//! request, under the same three rules. When the read takes too long, the page
//! starts without them and asks by itself.
//!
//! This file declares what a page is handed and names nothing of the server.
//! Reading the stores into these values is `page_data`, on the server's side.

use crate::components::about::AboutRows;
use crate::components::historyview::LogRows;
use crate::components::irrigation::daily::TodayRows;
use crate::components::rules::RuleRows;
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
    Irrigation(TodayRows),
    Rules(RuleRows),
    About(AboutRows),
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

/// The configuration as it was when the page was asked for, read once.
/// `None` before the first setup.
#[cfg(feature = "ssr")]
#[derive(Clone)]
pub struct PageConfig(pub Option<std::sync::Arc<crate::config::Config>>);

/// The page renders the map's `data-radar-tiles` attribute from this and the
/// setting (src/components/radar.rs).
#[cfg(feature = "ssr")]
#[derive(Debug, Clone, Copy)]
pub struct RadarTilesAvailable(pub bool);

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
        provide_context(crate::timefmt::PageClock {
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
