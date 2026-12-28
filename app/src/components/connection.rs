// Connection state for the page's live stream. One shared ConnState is
// provided from App; the stream reports activity into it and the PageHeader
// pill renders it. SSR and the first hydrate frame always render the Live
// default (status only changes client-side after hydration, so the DOM
// matches).
//
// Status model:
//   Live         - the stream is connected and events flow
//   Reconnecting - the stream dropped; follow_live is backing off
//   Offline      - the browser itself reports no network
// plus an orthogonal `stale` flag: connected but no data event for 90s
// (backend hung). Staleness clears on the next event. The pill says each at
// once; what lasts longer gets a banner that says what is wrong, how old the
// page is and what it means for watering (LostBanner).
//
// A tab nobody looks at has no stream. Over plain HTTP a browser opens at
// most six connections to one address and a stream holds one, so tabs left in
// the background would keep new ones from loading. The tab catches up the
// moment it is looked at again: a stream starts with every snapshot.
//
// An event this page cannot read means the server was updated and the page
// was not: the values on screen have stopped moving, and nothing else would
// say so. UpdatedBanner offers the reload. It never reloads by itself, which
// would throw away a half-filled form.
//
// Where a sign-in is required, a page nobody is signed in to asks for nothing:
// no stream, no polling, no report. The sign-in page starts that way
// (`FirstFrame::signed_out`) and loads the app anew once it succeeds. A page
// whose session ends while it is open stops too and says so (SignedOutBanner);
// it asks again when it is next looked at, because signing in may happen in
// another tab.

use leptos::prelude::*;

use crate::components::ui::{Button, Icon};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConnStatus {
    Live,
    Reconnecting,
    Offline,
}

#[derive(Clone, Copy)]
pub struct ConnState {
    pub status: RwSignal<ConnStatus>,
    pub stale: RwSignal<bool>,
    /// ms timestamp (Date.now) of the last data event, or of the moment the
    /// tab was looked at again.
    pub last_event_ms: RwSignal<f64>,
    /// ms timestamp of the last values this page took in; 0 before the first.
    pub values_ms: RwSignal<f64>,
    /// Not live for longer than a moment.
    pub lost: RwSignal<bool>,
    /// The stream sent an event this page cannot read.
    pub outdated: RwSignal<bool>,
    /// A sign-in is required and nobody is signed in, so nothing asks for
    /// readings.
    pub signed_out: RwSignal<bool>,
}

impl ConnState {
    pub fn new(signed_out: bool) -> Self {
        Self {
            status: RwSignal::new(ConnStatus::Live),
            stale: RwSignal::new(false),
            last_event_ms: RwSignal::new(0.0),
            values_ms: RwSignal::new(0.0),
            lost: RwSignal::new(false),
            outdated: RwSignal::new(false),
            signed_out: RwSignal::new(signed_out),
        }
    }

    /// Run `start` once, as soon as somebody is signed in or none has to be:
    /// at once on every page but the sign-in page, and on that of a setup
    /// that creates the first account.
    #[cfg(feature = "hydrate")]
    pub fn when_signed_in(self, start: impl Fn() + 'static) {
        Effect::new(move |started: Option<bool>| {
            if started == Some(true) {
                return true;
            }
            if self.signed_out.get() {
                return false;
            }
            start();
            true
        });
    }
}

pub fn use_conn_state() -> Option<ConnState> {
    use_context::<ConnState>()
}

/// Since when something is silent, for a sentence: "13:05", with the date in
/// front when that was not today ("Dec 24, 13:05").
pub fn since_text(epoch: i64, tz: &str) -> String {
    use crate::timefmt::{day_key_in_tz, format_hm, format_md, now_epoch};
    let time = format_hm(epoch, tz);
    if day_key_in_tz(epoch, tz) == day_key_in_tz(now_epoch(), tz) {
        time
    } else {
        format!("{}, {time}", format_md(epoch, tz))
    }
}

#[cfg(feature = "hydrate")]
fn now_ms() -> f64 {
    js_sys::Date::now()
}

#[cfg(feature = "hydrate")]
fn hidden() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .is_some_and(|d| d.hidden())
}

/// Something to await that wakes whenever the tab is hidden or shown.
#[cfg(feature = "hydrate")]
fn visibility_changes() -> futures::channel::mpsc::UnboundedReceiver<()> {
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::JsCast;

    let (changed, changes) = futures::channel::mpsc::unbounded();
    let listener = Closure::<dyn FnMut()>::new(move || {
        let _ = changed.unbounded_send(());
    });
    if let Some(document) = web_sys::window().and_then(|w| w.document()) {
        let _ = document.add_event_listener_with_callback(
            "visibilitychange",
            listener.as_ref().unchecked_ref(),
        );
    }
    listener.forget();
    changes
}

/// Something to await that wakes every 15 seconds, once for however long nobody
/// waited.
#[cfg(feature = "hydrate")]
fn looks() -> futures::channel::mpsc::Receiver<()> {
    let (mut look, looks) = futures::channel::mpsc::channel(0);
    leptos::task::spawn_local(async move {
        loop {
            gloo_timers::future::TimeoutFuture::new(15_000).await;
            let _ = look.try_send(());
        }
    });
    looks
}

/// Replace `set`'s value with the snapshot in `data`. False when this page
/// cannot read it.
#[cfg(feature = "hydrate")]
fn take_snapshot<T>(data: &str, set: WriteSignal<T>) -> bool
where
    T: serde::de::DeserializeOwned + Send + Sync + 'static,
{
    serde_json::from_str::<T>(data)
        .map(|snapshot| set.set(snapshot))
        .is_ok()
}

/// The same for the forecast, which every connection starts with: most often
/// it is the one on the page, and setting it again would draw it again. The
/// others change with each event, and the times beside them move on with it.
#[cfg(feature = "hydrate")]
fn take_new_snapshot<T>(data: &str, set: WriteSignal<T>) -> bool
where
    T: serde::de::DeserializeOwned + PartialEq + Send + Sync + 'static,
{
    serde_json::from_str::<T>(data)
        .map(|snapshot| {
            set.maybe_update(|shown| {
                let new = *shown != snapshot;
                if new {
                    *shown = snapshot;
                }
                new
            })
        })
        .is_ok()
}

/// Whether the stream ended because the session did. Anything but a plain
/// refusal is an outage, which the stream waits out.
#[cfg(feature = "hydrate")]
async fn session_ended() -> bool {
    gloo_net::http::Request::get(&crate::base::url("/api/v1/auth/session"))
        .send()
        .await
        .is_ok_and(|answer| answer.status() == 401)
}

/// Follow the page's live stream while the tab is visible: write each snapshot
/// into its signal and report connection health into `conn`. When the stream
/// ends, flips to Reconnecting and retries with capped exponential backoff,
/// unless nobody is signed in any more: then it rests until the tab is looked
/// at again. Never returns.
#[cfg(feature = "hydrate")]
pub fn follow_live(
    weather: WriteSignal<crate::tempest::state::Snapshot>,
    irrigation: WriteSignal<crate::model::IrrigationSnapshot>,
    forecast: WriteSignal<crate::forecast::snapshot::ForecastSnapshot>,
    conn: ConnState,
) {
    use futures::future::{select, Either};
    use futures::stream::select_all;
    use futures::StreamExt;
    use gloo_net::eventsource::{futures::EventSource, State};

    const KINDS: [&str; 3] = ["weather", "irrigation", "forecast"];

    let mut visibility = visibility_changes();
    let mut looks = looks();
    leptos::task::spawn_local(async move {
        let mut backoff_ms: u32 = 1_000;
        let mut unreadable = [false; KINDS.len()];
        loop {
            if hidden() {
                while hidden() {
                    visibility.next().await;
                }
                // The silence was ours, not the server's.
                conn.last_event_ms.set(now_ms());
            }
            let stream = EventSource::new("/api/v1/live/stream")
                .ok()
                .and_then(|mut source| {
                    let kinds = KINDS.map(|kind| source.subscribe(kind));
                    let kinds = kinds.into_iter().collect::<Result<Vec<_>, _>>().ok()?;
                    Some((source, select_all(kinds)))
                });
            // `source` is the connection: dropping it closes it.
            if let Some((source, mut events)) = stream {
                let mut first = true;
                let mut heard_ms = now_ms();
                loop {
                    let woken = select(visibility.next(), looks.next());
                    match select(events.next(), woken).await {
                        Either::Left((Some(Ok((kind, message))), _)) => {
                            heard_ms = now_ms();
                            // An open stream outlives its session. The poll
                            // for Quick Run finds out first.
                            if conn.signed_out.get_untracked() {
                                if !first {
                                    break;
                                }
                                conn.signed_out.set(false);
                            }
                            first = false;
                            let data = message.data().as_string().unwrap_or_default();
                            let (at, read) = match kind.as_str() {
                                "weather" => (0, take_snapshot(&data, weather)),
                                "irrigation" => (1, take_snapshot(&data, irrigation)),
                                _ => (2, take_new_snapshot(&data, forecast)),
                            };
                            unreadable[at] = !read;
                            let outdated = unreadable.contains(&true);
                            if conn.outdated.get_untracked() != outdated {
                                conn.outdated.set(outdated);
                            }
                            if read {
                                backoff_ms = 1_000;
                                conn.last_event_ms.set(now_ms());
                                conn.values_ms.set(now_ms());
                                conn.stale.set(false);
                                conn.lost.set(false);
                                if conn.status.get_untracked() != ConnStatus::Live {
                                    conn.status.set(ConnStatus::Live);
                                }
                            }
                        }
                        Either::Left(_) => break,
                        Either::Right(_) => {
                            // A server that is gone ends no stream: the browser
                            // tries it again every few seconds, by itself and
                            // without a word. One that a proxy ended is back
                            // well within ten.
                            let gone = source.state() == State::Connecting
                                && now_ms() - heard_ms > 10_000.0;
                            if gone || hidden() {
                                break;
                            }
                        }
                    }
                }
            }
            if hidden() {
                continue;
            }

            // Stream ended or failed to open: back off and retry. Only
            // downgrade Live -> Reconnecting; never stomp Offline (the
            // window listeners own that).
            if conn.status.get_untracked() == ConnStatus::Live {
                conn.status.set(ConnStatus::Reconnecting);
            }
            if conn.signed_out.get_untracked() || session_ended().await {
                conn.signed_out.set(true);
                visibility.next().await;
                continue;
            }
            gloo_timers::future::TimeoutFuture::new(backoff_ms).await;
            backoff_ms = (backoff_ms * 2).min(30_000);
        }
    });
}

/// Wire window online/offline listeners + the staleness watchdog.
/// Call once from App after hydration.
#[cfg(feature = "hydrate")]
pub fn spawn_conn_watchdog(conn: ConnState) {
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::JsCast;

    if let Some(win) = web_sys::window() {
        let on_offline = Closure::<dyn FnMut()>::new(move || {
            conn.status.set(ConnStatus::Offline);
        });
        let on_online = Closure::<dyn FnMut()>::new(move || {
            // The stream reconnects on its own; show the intermediate state.
            conn.status.set(ConnStatus::Reconnecting);
        });
        let _ =
            win.add_event_listener_with_callback("offline", on_offline.as_ref().unchecked_ref());
        let _ = win.add_event_listener_with_callback("online", on_online.as_ref().unchecked_ref());
        on_offline.forget();
        on_online.forget();
    }

    leptos::task::spawn_local(async move {
        let mut was_down = false;
        loop {
            gloo_timers::future::TimeoutFuture::new(15_000).await;
            let last = conn.last_event_ms.get_untracked();
            if conn.status.get_untracked() == ConnStatus::Live
                && !hidden()
                && last > 0.0
                && now_ms() - last > 90_000.0
            {
                conn.stale.set(true);
            }
            // Down at two checks in a row and nothing read between them: a
            // reconnect takes a second or two, and where a proxy ends every
            // stream early the values still get through.
            let down = !hidden()
                && now_ms() - conn.values_ms.get_untracked() > 15_000.0
                && (conn.stale.get_untracked() || conn.status.get_untracked() != ConnStatus::Live);
            if down && was_down {
                conn.lost.set(true);
            }
            was_down = down;
        }
    });
}

/// Status pill for the page header. Renders nothing while Live and fresh
/// (the healthy steady state needs no chrome); pops a labeled dot when
/// reconnecting, offline, or stale.
#[component]
pub fn ConnPill() -> impl IntoView {
    let conn = use_conn_state();
    move || {
        // The banner says it when nobody is signed in; nothing reconnects.
        let Some(conn) = conn.filter(|conn| !conn.signed_out.get()) else {
            return ().into_any();
        };
        let status = conn.status.get();
        let stale = conn.stale.get();
        let (class, label) = match (status, stale) {
            (ConnStatus::Offline, _) => ("conn-pill conn-pill--offline", "Offline"),
            (ConnStatus::Reconnecting, _) => ("conn-pill conn-pill--reconnect", "Reconnecting"),
            (ConnStatus::Live, true) => ("conn-pill conn-pill--stale", "Stale data"),
            (ConnStatus::Live, false) => return ().into_any(),
        };
        view! {
            <span class=class role="status">
                <span class="conn-pill__dot" aria-hidden="true"></span>
                {label}
            </span>
        }
        .into_any()
    }
}

fn reload_page() {
    #[cfg(feature = "hydrate")]
    if let Some(win) = web_sys::window() {
        let _ = win.location().reload();
    }
}

/// Shown when the session of an open page has ended. Loading the page again
/// leads to the sign-in page. Not for a page that starts signed out: that one
/// is the sign-in page.
#[component]
pub fn SignedOutBanner() -> impl IntoView {
    let signed_out = move || use_conn_state().is_some_and(|conn| conn.signed_out.get());
    view! {
        <Show when=signed_out>
            <div class="health-banner" role="status">
                <span class="health-banner__icon" aria-hidden="true">
                    <Icon name="info" size=16/>
                </span>
                <span class="health-banner__text">
                    <strong>"You are signed out."</strong>
                    " This page shows the last values it received."
                </span>
                <Button variant="secondary" size="sm" on_click=Callback::new(|_| reload_page())>
                    "Sign in"
                </Button>
            </div>
        </Show>
    }
}

/// Shown on every page that has had nothing from LocalSky for a while: whether
/// it is this device, how old the values are, and what it means for watering.
#[component]
pub fn LostBanner(snap: ReadSignal<crate::model::IrrigationSnapshot>) -> impl IntoView {
    let conn = use_conn_state();
    let has_irrigation = use_context::<crate::app::HasIrrigation>();
    let waters = move || has_irrigation.is_some_and(|h| h.0.get());
    let lost =
        move || conn.is_some_and(|c| c.lost.get() && !c.signed_out.get() && !c.outdated.get());
    let offline = move || conn.is_some_and(|c| c.status.get() == ConnStatus::Offline);
    let values = move || {
        let read = conn.map_or(0.0, |c| c.values_ms.get());
        if read > 0.0 {
            let since = since_text((read / 1000.0) as i64, &snap.with(|s| s.timezone.clone()));
            format!(" This page shows the values from {since}.")
        } else {
            " This page shows the last values it received.".to_string()
        }
    };
    let then = move || match (offline(), waters()) {
        (true, true) => " LocalSky keeps watering without this device.",
        (true, false) => "",
        (false, true) => {
            " It reconnects by itself. If this lasts, check your network and the LocalSky \
             server: no watering starts while the server is off."
        }
        (false, false) => {
            " It reconnects by itself. If this lasts, check your network and the LocalSky \
             server."
        }
    };
    view! {
        <Show when=lost>
            <div class="health-banner" role="status">
                <span class="health-banner__icon" aria-hidden="true">
                    <Icon name="alert-triangle" size=16/>
                </span>
                <span class="health-banner__text">
                    <strong>
                        {move || if offline() { "This device is offline." } else { "LocalSky is not answering." }}
                    </strong>
                    {values}
                    {then}
                </span>
            </div>
        </Show>
    }
}

/// Shown on every page while the server sends events this page cannot read.
#[component]
pub fn UpdatedBanner() -> impl IntoView {
    let outdated = move || use_conn_state().is_some_and(|conn| conn.outdated.get());
    let reload = Callback::new(|_| reload_page());
    view! {
        <Show when=outdated>
            <div class="health-banner" role="status">
                <span class="health-banner__icon" aria-hidden="true">
                    <Icon name="refresh" size=16/>
                </span>
                <span class="health-banner__text">
                    <strong>"LocalSky was updated."</strong>
                    " This page still shows the last values it could read."
                </span>
                <Button size="sm" on_click=reload>"Reload"</Button>
            </div>
        </Show>
    }
}
