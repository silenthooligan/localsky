//! The pages a household seldom opens, in a file of their own.
//!
//! The browser's program comes in two files. The first holds Weather,
//! Irrigation, The week, Zones and the sign-in page, and is all those need; the
//! second holds what is listed here. So a phone has less to download before it
//! answers. Three rules keep the second file out of the reader's way:
//!
//! - When one of its pages is the first one opened, the server's drawing stands
//!   until the file is here, and is then taken over as a whole (`lib.rs`).
//! - On any other page it is fetched as soon as the page has settled, so every
//!   page opens without a network, as it does with one file.
//! - A page change that is quicker than that waits on the old page, which goes
//!   on working, under a line that shows the tap was taken (`PageWait`). The
//!   request is repeated until it succeeds (`ASK_AGAIN`), because Leptos ends
//!   the program when it fails.
//! - When the file cannot be had (the server was updated and no longer has it,
//!   or does not send it), the tapped page is loaded from the server like any
//!   address. Nothing loads a page again that the reader did not ask for.
//!
//! The build needs `cargo leptos --split`; without it the program does not
//! start.

use crate::app::LiveValues;
use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;
use leptos_meta::Title;
use leptos_router::{Lazy, LazyRoute};
#[cfg(feature = "hydrate")]
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub const SIMULATOR: u8 = 0;
pub const RULES: u8 = 1;
pub const HISTORY: u8 = 2;
pub const SENSORS: u8 = 3;
pub const SETTINGS: u8 = 4;
pub const SETTINGS_THEME: u8 = 5;
pub const SETTINGS_UNITS: u8 = 6;
pub const SETTINGS_LOCATION: u8 = 7;
pub const SETTINGS_LLM: u8 = 8;
pub const SETTINGS_ACCOUNT: u8 = 9;
pub const SETTINGS_NOTIFICATIONS: u8 = 10;
pub const SETTINGS_HELP: u8 = 11;
pub const SETTINGS_HOME_ASSISTANT: u8 = 12;
pub const SETTINGS_DEVICES: u8 = 13;
pub const SETTINGS_SENSORS: u8 = 14;
pub const SETTINGS_ZONES: u8 = 15;
pub const SETTINGS_SKIP_RULES: u8 = 16;
pub const SETTINGS_ENGINE: u8 = 17;
pub const SETTINGS_RESTRICTIONS: u8 = 18;
pub const SETTINGS_SCHEDULES: u8 = 19;
pub const SETTINGS_RADAR: u8 = 20;
pub const SETTINGS_HISTORY: u8 = 21;
pub const SETTINGS_ADVANCED: u8 = 22;
pub const SETUP: u8 = 23;
pub const ABOUT: u8 = 24;
pub const PARTS: u8 = 25;

/// One function, so that the build makes one file of it all.
#[leptos::lazy]
fn other_page(page: u8, live: LiveValues) -> AnyView {
    use crate::components::{
        about, historyview, parts, rules, sensors, settings, setup, simulator,
    };
    let LiveValues {
        weather,
        irrigation,
    } = live;
    match page {
        SIMULATOR => view! { <simulator::SimulatorPage snap=irrigation/> }.into_any(),
        RULES => view! { <rules::RuleLabPage snap=irrigation/> }.into_any(),
        HISTORY => view! { <historyview::HistoryPage/> }.into_any(),
        SENSORS => view! { <sensors::SensorsPage snap=irrigation weather=weather/> }.into_any(),
        SETTINGS => view! { <settings::SettingsHome/> }.into_any(),
        SETTINGS_THEME => view! { <settings::SettingsTheme/> }.into_any(),
        SETTINGS_UNITS => view! { <settings::SettingsUnits/> }.into_any(),
        SETTINGS_LOCATION => view! { <settings::SettingsLocation/> }.into_any(),
        SETTINGS_LLM => view! { <settings::SettingsLlm/> }.into_any(),
        SETTINGS_ACCOUNT => view! { <settings::SettingsAccount/> }.into_any(),
        SETTINGS_NOTIFICATIONS => view! { <settings::SettingsNotifications/> }.into_any(),
        SETTINGS_HELP => view! { <settings::help::SettingsHelp/> }.into_any(),
        SETTINGS_HOME_ASSISTANT => view! { <settings::SettingsHomeAssistant/> }.into_any(),
        SETTINGS_DEVICES => view! { <settings::SettingsDevices/> }.into_any(),
        SETTINGS_SENSORS => view! { <settings::SettingsSensors/> }.into_any(),
        SETTINGS_ZONES => view! { <settings::SettingsZones/> }.into_any(),
        SETTINGS_SKIP_RULES => view! { <settings::SettingsSkipRules/> }.into_any(),
        SETTINGS_ENGINE => view! { <settings::SettingsEngine/> }.into_any(),
        SETTINGS_RESTRICTIONS => view! { <settings::SettingsRestrictions/> }.into_any(),
        SETTINGS_SCHEDULES => view! { <settings::SettingsSchedules/> }.into_any(),
        SETTINGS_RADAR => view! { <settings::SettingsRadar/> }.into_any(),
        SETTINGS_HISTORY => view! { <settings::SettingsHistory/> }.into_any(),
        SETTINGS_ADVANCED => view! { <settings::SettingsAdvanced/> }.into_any(),
        SETUP => view! { <Title text="Setup"/><setup::SetupShell/> }.into_any(),
        PARTS => view! { <parts::PartsPage/> }.into_any(),
        _ => view! { <Title text="About"/><about::AboutPage/> }.into_any(),
    }
}

/// One of the pages above, for the route table.
pub fn page<const PAGE: u8>() -> Lazy<Other<PAGE>> {
    Lazy::new()
}

pub struct Other<const PAGE: u8>;

impl<const PAGE: u8> LazyRoute for Other<PAGE> {
    fn data() -> Self {
        Self
    }

    async fn view(_: Self) -> AnyView {
        other_page(PAGE, expect_context()).await
    }

    /// The router keeps the old page until this is done. The menu already
    /// marks the new one; the browser's address follows when the page is in.
    async fn preload() {
        #[cfg(feature = "hydrate")]
        {
            if !HERE.load(Ordering::Relaxed) {
                wait_for_it().await;
            }
        }
    }
}

/// Whether the second file has arrived.
#[cfg(feature = "hydrate")]
static HERE: AtomicBool = AtomicBool::new(false);

/// The tapped page that waits for the second file, if one does: the number of
/// its wait. `App` provides it; `PageWait` shows it.
#[derive(Clone, Copy)]
pub struct Tapped(RwSignal<Option<u32>>);

impl Default for Tapped {
    fn default() -> Self {
        Self(RwSignal::new(None))
    }
}

#[cfg(feature = "hydrate")]
static NEXT_WAIT: AtomicU32 = AtomicU32::new(0);

/// The second file, asked for once and then kept.
pub async fn fetch() {
    #[cfg(feature = "hydrate")]
    {
        __preload_other_page().await;
        HERE.store(true, Ordering::Relaxed);
    }
}

/// How long a tapped page waits for the second file, with a network, before it
/// is loaded from the server instead. Longer than the file takes on a slow
/// phone: loading the page again starts the download over.
#[cfg(feature = "hydrate")]
const PATIENCE_MS: u32 = 8_000;

#[cfg(feature = "hydrate")]
const LOOK_EVERY_MS: u32 = 250;

/// A page of the second file was tapped before the file came.
#[cfg(feature = "hydrate")]
async fn wait_for_it() {
    let Some(Tapped(tapped)) = use_context::<Tapped>() else {
        return fetch().await;
    };
    // The browser's own address still names the old page until the new one is
    // in, so the tapped one comes from the router.
    let to = leptos_router::hooks::use_url().get_untracked();
    let now_at = leptos_router::hooks::use_location().pathname;
    let this = NEXT_WAIT.fetch_add(1, Ordering::Relaxed);
    tapped.set(Some(this));
    let _over = Over { tapped, this };
    leptos::task::spawn_local(lose_patience(tapped, this, to, now_at));
    fetch().await;
}

/// Ends a wait when the page is in, and when the router gives the wait up.
#[cfg(feature = "hydrate")]
struct Over {
    tapped: RwSignal<Option<u32>>,
    this: u32,
}

#[cfg(feature = "hydrate")]
impl Drop for Over {
    fn drop(&mut self) {
        // A later tap has a wait of its own, which stays.
        if self.tapped.try_get_untracked().flatten() == Some(self.this) {
            let _ = self.tapped.try_set(None);
        }
    }
}

/// Loads the tapped page from the server when the file does not come.
#[cfg(feature = "hydrate")]
async fn lose_patience(
    tapped: RwSignal<Option<u32>>,
    this: u32,
    to: leptos_router::location::Url,
    now_at: Memo<String>,
) {
    let mut waited = 0;
    loop {
        if HERE.load(Ordering::Relaxed) || tapped.try_get_untracked().flatten() != Some(this) {
            return;
        }
        // The reader went on to a page that needs no file.
        if now_at
            .try_get_untracked()
            .is_some_and(|path| path != to.path())
        {
            let _ = tapped.try_set(None);
            return;
        }
        if gone() || waited >= PATIENCE_MS {
            break;
        }
        gloo_timers::future::TimeoutFuture::new(LOOK_EVERY_MS).await;
        // Without a network the old page is worth more than an error page.
        if online() {
            waited += LOOK_EVERY_MS;
        }
    }
    load_from_the_server(&address(&to));
}

/// The address as a link would carry it.
#[cfg(feature = "hydrate")]
fn address(url: &leptos_router::location::Url) -> String {
    let mut to = url.path().to_string();
    for (mark, part) in [('?', url.search()), ('#', url.hash())] {
        if !part.is_empty() {
            if !part.starts_with(mark) {
                to.push(mark);
            }
            to.push_str(part);
        }
    }
    to
}

/// `ASK_AGAIN` saw the server answer 404 for the file: it was updated.
#[cfg(feature = "hydrate")]
fn gone() -> bool {
    web_sys::window()
        .and_then(|w| js_sys::Reflect::get(&w, &"__lsSecondFileGone".into()).ok())
        .is_some_and(|v| v.is_truthy())
}

#[cfg(feature = "hydrate")]
fn online() -> bool {
    web_sys::window().is_some_and(|w| w.navigator().on_line())
}

/// The page drawn by the server, with the files that server has.
#[cfg(feature = "hydrate")]
fn load_from_the_server(to: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.location().assign(to);
    }
}

/// Tells `ASK_AGAIN` that the program runs, so a page somebody is using is
/// never loaded again behind their back.
#[cfg(feature = "hydrate")]
pub fn took_over() {
    if let Some(w) = web_sys::window() {
        let _ = js_sys::Reflect::set(&w, &"__lsTookOver".into(), &true.into());
    }
}

/// A line along the top while a page change waits for the second file, so a
/// tap in the first seconds of a visit is seen to be taken.
#[component]
pub fn PageWait() -> impl IntoView {
    let tapped = use_context::<Tapped>().map(|Tapped(tapped)| tapped);
    let waiting = move || tapped.is_some_and(|tapped| tapped.with(Option::is_some));
    view! {
        <div class="page-wait" class:is-on=waiting role="status">
            <span class="sr-only">{move || waiting().then_some("Loading the page")}</span>
        </div>
    }
}

/// Whether the page at this address needs the second file. An address nobody
/// thought of counts as one that does: it costs a wait, and a missed one would
/// not start.
pub fn needed_at(path: &str) -> bool {
    let first = path.trim_start_matches('/').split('/').next();
    !matches!(
        first,
        Some("" | "irrigation" | "week" | "zones" | "login") | None
    )
}

/// Leptos writes the file's address into a page that starts with it, under the
/// prefix (`base`) of the first page it ever drew. This puts the page's own.
pub fn name_file_under(base: &str) {
    if let Some(leptos::WasmSplitManifest(files)) = use_context() {
        let (_, parts, loader) = files.get_value();
        let own = ArcStoredValue::new((format!("{base}/pkg"), parts, loader));
        provide_context(leptos::WasmSplitManifest(own));
    }
}

/// How long a page is left alone before the second file is fetched: its first
/// live values and pictures come first.
#[cfg(feature = "hydrate")]
const SETTLED_MS: u32 = 3_000;

#[cfg(feature = "hydrate")]
pub fn fetch_when_settled() {
    leptos::task::spawn_local(async {
        gloo_timers::future::TimeoutFuture::new(SETTLED_MS).await;
        fetch().await;
    });
}

/// Runs in the head of every page. The loader of the second file takes the
/// answer of `fetch` for final, so for that file `fetch` answers when the whole
/// file is here, and until then asks again.
///
/// A 404 means the server was updated and no longer has the file, so asking
/// ends there. A page that runs is left alone: a tap on a page of the second
/// file then loads it from the server (`lose_patience`). A page that has not
/// started is loaded again, once for that file's name and never twice, since a
/// browser may hold on to the 404.
pub const ASK_AGAIN: &str = r#"(function () {
    var ask = window.fetch;
    window.fetch = function (what) {
        if (!(what instanceof URL) || !/\/pkg\/[^\/]+\.wasm$/.test(what.pathname)) {
            return ask.apply(this, arguments);
        }
        return (async function () {
            for (var wait = 500; ; wait = Math.min(wait * 2, 8000)) {
                try {
                    var answer = await ask(what);
                    if (answer.ok && /wasm/.test(answer.headers.get('content-type'))) {
                        await answer.clone().arrayBuffer();
                        return answer;
                    }
                    if (answer.status === 404) return gone(what.pathname);
                } catch (e) { /* no network */ }
                await new Promise(function (go) {
                    var timer = setTimeout(on, wait);
                    function on() {
                        clearTimeout(timer);
                        removeEventListener('online', on);
                        go();
                    }
                    addEventListener('online', on);
                });
            }
        })();
    };
    function gone(name) {
        window.__lsSecondFileGone = true;
        var before = true;
        try {
            before = sessionStorage.getItem('ls-file-gone') === name;
            sessionStorage.setItem('ls-file-gone', name);
        } catch (e) { /* no storage: never load again */ }
        if (!window.__lsTookOver && !before) location.reload();
        return new Promise(function () {});
    }
})();"#;

#[cfg(test)]
mod tests {
    use super::needed_at;

    /// `needed_at` and the route table are two lists. A page of the second file
    /// that `needed_at` does not know ends the program when it is opened first.
    #[test]
    fn every_route_of_the_second_file_is_waited_for() {
        let table = include_str!("app.rs");
        let mut seen = 0;
        for (at, _) in table.match_indices("other_pages::page::<") {
            let before = &table[..at];
            let start = before
                .rfind("path!(\"")
                .expect("a route of the second file has a path");
            let path = &before[start + 7..];
            let path = &path[..path.find('"').expect("the path ends")];
            // `/settings/:section` and the like: what stands for the segment.
            let opened = path.replace(':', "");
            assert!(needed_at(&opened), "{path} is in the second file");
            seen += 1;
        }
        assert!(seen >= 25, "the route table has moved: {seen} routes found");
    }

    #[test]
    fn the_pages_of_every_day_start_without_the_second_file() {
        for path in ["/", "", "/irrigation", "/irrigation/decisions", "/week"] {
            assert!(!needed_at(path), "{path}");
        }
        for path in ["/zones", "/zones/back_yard", "/login"] {
            assert!(!needed_at(path), "{path}");
        }
        for path in ["/settings", "/settings/zones", "/setup/welcome", "/about"] {
            assert!(needed_at(path), "{path}");
        }
        for path in ["/history", "/rules", "/simulator", "/sensors", "/new"] {
            assert!(needed_at(path), "{path}");
        }
    }
}
