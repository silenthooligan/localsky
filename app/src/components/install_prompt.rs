// The offer to install LocalSky as an app. It stands after the content of the
// Weather page and nowhere else, so it is never in front of what a person came
// to do. It waits for its moment too:
//
//   - The browser can install the page: Chrome and its relatives say so with
//     a `beforeinstallprompt` event, whose .prompt() is the only way to open
//     the browser's own dialog. The event often arrives before this program
//     does, so an inline script in the page (app.rs shell()) keeps it on
//     window.__lsBipEvent. Safari on an iPhone or iPad has no such event; the
//     card says where its menu has the entry.
//   - LocalSky is not already running as an installed app.
//   - This device has been here before: not on the first visit.
//   - The theme is settled. A device that is still asked about it
//     (`ThemeUpgradeChoice`) is asked nothing else in that visit.
//   - Nobody said no. That is kept in this browser for good.
//
// SSR and the first frame render nothing: App decides once `/api/v1/info` has
// answered (`InstallOffer::start`).

use crate::components::ui::{Button, Icon};
use leptos::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
enum Mode {
    Hidden,
    Native, // beforeinstallprompt available
    Ios,    // iOS Safari, not standalone
}

/// Whether this device is offered the installation. Provided by App, so that
/// the browser's events are heard once and not on every visit to the page.
#[derive(Clone, Copy)]
pub struct InstallOffer(RwSignal<Mode>);

pub fn provide_install_offer() -> InstallOffer {
    let offer = InstallOffer(RwSignal::new(Mode::Hidden));
    provide_context(offer);
    offer
}

/// Set to "1" when somebody declined.
#[cfg(feature = "hydrate")]
const DISMISSED: &str = "install_prompt_dismissed";
/// When this browser was first here, in epoch seconds.
#[cfg(feature = "hydrate")]
const FIRST_VISIT: &str = "install_prompt_first_visit";

/// Whether the first visit is long enough ago to call this another one: half
/// a day, so whoever comes back the next morning has been here before.
#[cfg(any(feature = "hydrate", test))]
fn came_back(first_visit: Option<&str>, now: i64) -> bool {
    first_visit
        .and_then(|at| at.parse::<i64>().ok())
        .is_some_and(|at| now - at >= 12 * 3600)
}

#[component]
pub fn InstallPrompt() -> impl IntoView {
    let mode = expect_context::<InstallOffer>().0;
    let install = Callback::new(move |_| {
        #[cfg(feature = "hydrate")]
        trigger_native_install(mode);
    });
    let decline = Callback::new(move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = s.set_item(DISMISSED, "1");
        }
        mode.set(Mode::Hidden);
    });

    view! {
        <Show when=move || mode.get() != Mode::Hidden>
            <section class="install-prompt" aria-labelledby="install-prompt-title">
                <Icon name="smartphone" size=24/>
                <div class="install-prompt__text">
                    <h2 id="install-prompt-title">"Install LocalSky"</h2>
                    {move || if mode.get() == Mode::Ios {
                        view! {
                            <p>
                                "In Safari, tap Share " <Icon name="share" size=14/>
                                ", then Add to Home Screen. LocalSky then opens full screen and can send notifications."
                            </p>
                        }.into_any()
                    } else {
                        view! {
                            <p>"It opens in its own window and can send notifications to this device. You can also install it later from the browser's menu."</p>
                        }.into_any()
                    }}
                </div>
                <div class="install-prompt__actions">
                    <Button variant="ghost" on_click=decline>"No thanks"</Button>
                    {move || (mode.get() == Mode::Native).then(|| view! {
                        <Button variant="secondary" on_click=install>"Install"</Button>
                    })}
                </div>
            </section>
        </Show>
    }
}

#[cfg(feature = "hydrate")]
impl InstallOffer {
    /// Decide whether to offer, once per page load and only when nothing else
    /// is being asked. The first call on a device only notes the visit.
    pub fn start(self) {
        let Some(win) = web_sys::window() else { return };
        // Without storage a no could not be kept, so nothing is asked.
        let Ok(Some(storage)) = win.local_storage() else {
            return;
        };
        if is_standalone() || matches!(storage.get_item(DISMISSED), Ok(Some(_))) {
            return;
        }
        let now = crate::timefmt::now_epoch();
        let first_visit = storage.get_item(FIRST_VISIT).ok().flatten();
        if first_visit.is_none() {
            let _ = storage.set_item(FIRST_VISIT, &now.to_string());
        }
        if came_back(first_visit.as_deref(), now) {
            init_install_detection(&win, self.0);
        }
    }
}

#[cfg(feature = "hydrate")]
fn init_install_detection(win: &web_sys::Window, mode: RwSignal<Mode>) {
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::JsCast;

    // Listen for beforeinstallprompt. Capture + stash the event so .prompt()
    // can be called later from a user gesture (.prompt() requires it).
    let mode_for_evt = mode;
    let cb = Closure::<dyn FnMut(_)>::new(move |ev: web_sys::Event| {
        // Prevent the Chrome mini-infobar; we'll show our own UI.
        ev.prevent_default();
        // Stash the event on window so the install button can call .prompt()
        // on it later. js_sys::Reflect lets us set an arbitrary property
        // without bringing in another dep.
        if let Some(w) = web_sys::window() {
            let _ = js_sys::Reflect::set(
                &w,
                &wasm_bindgen::JsValue::from_str("__lsBipEvent"),
                ev.as_ref(),
            );
        }
        mode_for_evt.set(Mode::Native);
    });
    let _ =
        win.add_event_listener_with_callback("beforeinstallprompt", cb.as_ref().unchecked_ref());
    cb.forget();

    // Hide on appinstalled. This fires after the install completes so we
    // don't keep nagging.
    let cb_installed = Closure::<dyn FnMut(_)>::new(move |_ev: web_sys::Event| {
        mode.set(Mode::Hidden);
    });
    let _ =
        win.add_event_listener_with_callback("appinstalled", cb_installed.as_ref().unchecked_ref());
    cb_installed.forget();

    // The page's inline script may have stashed a beforeinstallprompt
    // event that fired while the WASM bundle was still loading; if so, the
    // native install path is already available. (Events firing from here on
    // are handled by the listener registered above; either way the stash is
    // the same window.__lsBipEvent slot trigger_native_install reads.)
    let stashed = js_sys::Reflect::get(win, &wasm_bindgen::JsValue::from_str("__lsBipEvent"))
        .ok()
        .filter(|v| !v.is_undefined() && !v.is_null());
    if stashed.is_some() {
        mode.set(Mode::Native);
    }

    // iOS Safari: detect by UA + lack of beforeinstallprompt firing.
    if is_ios_safari() {
        // Give beforeinstallprompt a beat to fire on edge browsers that
        // ship it; if none arrived after 600ms, fall back to iOS hint.
        let mode_for_timer = mode;
        leptos::task::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(600).await;
            // If the native event already set Mode::Native, leave it.
            if matches!(mode_for_timer.get_untracked(), Mode::Hidden) {
                mode_for_timer.set(Mode::Ios);
            }
        });
    }
}

#[cfg(feature = "hydrate")]
fn trigger_native_install(mode: RwSignal<Mode>) {
    use wasm_bindgen::JsCast;
    let Some(win) = web_sys::window() else { return };
    let bip = js_sys::Reflect::get(&win, &wasm_bindgen::JsValue::from_str("__lsBipEvent"))
        .ok()
        .filter(|v| !v.is_undefined() && !v.is_null());
    let Some(bip) = bip else {
        // The event is gone, and with it the only way to install from here.
        mode.set(Mode::Hidden);
        return;
    };
    let prompt_fn = js_sys::Reflect::get(&bip, &wasm_bindgen::JsValue::from_str("prompt"))
        .ok()
        .and_then(|v| v.dyn_into::<js_sys::Function>().ok());
    let Some(prompt_fn) = prompt_fn else {
        mode.set(Mode::Hidden);
        return;
    };
    let promise = prompt_fn.call0(&bip);
    if promise.is_err() {
        mode.set(Mode::Hidden);
        return;
    }
    // Hide the banner immediately. The native dialog handles outcome
    // reporting via userChoice; we don't need to wait for it.
    mode.set(Mode::Hidden);
    // Clear the stashed event so re-clicking doesn't try to reuse it
    // (each beforeinstallprompt event is single-use).
    let _ = js_sys::Reflect::set(
        &win,
        &wasm_bindgen::JsValue::from_str("__lsBipEvent"),
        &wasm_bindgen::JsValue::UNDEFINED,
    );
}

/// LocalSky runs as an installed app, not in a browser tab.
#[cfg(feature = "hydrate")]
pub fn is_standalone() -> bool {
    let Some(win) = web_sys::window() else {
        return false;
    };
    if let Ok(Some(mql)) = win.match_media("(display-mode: standalone)") {
        if mql.matches() {
            return true;
        }
    }
    // iOS uses a non-standard navigator.standalone boolean.
    let nav = win.navigator();
    js_sys::Reflect::get(&nav, &wasm_bindgen::JsValue::from_str("standalone"))
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

#[cfg(feature = "hydrate")]
fn is_ios_safari() -> bool {
    let Some(win) = web_sys::window() else {
        return false;
    };
    let ua = win.navigator().user_agent().unwrap_or_default();
    let is_ios = ua.contains("iPhone") || ua.contains("iPad") || ua.contains("iPod");
    // Safari has Safari/ but not CriOS (Chrome) / FxiOS (Firefox) / EdgiOS.
    let is_safari = ua.contains("Safari/")
        && !ua.contains("CriOS/")
        && !ua.contains("FxiOS/")
        && !ua.contains("EdgiOS/");
    is_ios && is_safari
}

#[cfg(test)]
mod tests {
    use super::came_back;

    #[test]
    fn a_first_visit_is_over_after_half_a_day() {
        let first = Some("1700000000");
        assert!(!came_back(None, 1_700_000_000));
        assert!(!came_back(first, 1_700_000_000));
        assert!(!came_back(first, 1_700_000_000 + 11 * 3600));
        assert!(came_back(first, 1_700_000_000 + 12 * 3600));
        // Whatever else is stored there is no visit.
        assert!(!came_back(Some("soon"), 1_700_000_000));
    }
}
