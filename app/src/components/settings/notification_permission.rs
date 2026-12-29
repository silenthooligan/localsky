// Whether this browser lets LocalSky show notifications, and where to change
// that. Only the browser can: a page may ask once, and a browser that was told
// no, or that saw its question closed too often, does not ask again. So the
// page names the steps for the browser in use and notices by itself when
// somebody has followed them.

use leptos::prelude::*;

/// Where the browser in use lets its owner allow notifications for one site.
/// `installed`: LocalSky runs as an app of its own, without an address bar.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn allow_steps(agent: &str, installed: bool) -> &'static [&'static str] {
    let has = |name: &str| agent.contains(name);
    let apple_touch = has("iPhone") || has("iPad") || has("iPod");
    // Chrome and every browser built on it name Chrome, and Safari as well.
    let safari = has("Safari/") && !has("Chrome/");
    if apple_touch || (installed && safari) {
        return &[
            "Open the Settings app of this device.",
            "Open Notifications, then LocalSky.",
            "Allow notifications.",
        ];
    }
    if has("Android") {
        if installed {
            return &[
                "Hold the LocalSky icon on the home screen, then open App info.",
                "Open Notifications and allow them.",
            ];
        }
        if has("Firefox/") {
            return &[
                "Touch the icon to the left of the address.",
                "Touch Notification until it says Allowed.",
            ];
        }
        if has("Chrome/") && !has("SamsungBrowser/") {
            return &[
                "Touch the icon to the left of the address.",
                "Open Permissions, then Notifications.",
                "Allow them. Chrome may call the button Subscribe.",
            ];
        }
    } else if has("Firefox/") {
        return &[
            "Click the icon to the left of the address.",
            "Next to Send Notifications, remove Blocked.",
        ];
    } else if has("Chrome/") && installed {
        return &[
            "Open this window's menu, then App info.",
            "Set Notifications to Allow.",
        ];
    } else if has("Edg/") {
        return &[
            "Click the icon to the left of the address, then Permissions for this site.",
            "Set Notifications to Allow.",
        ];
    } else if has("Chrome/") {
        return &[
            "Click the icon to the left of the address.",
            "Turn on Notifications, or set them to Allow.",
        ];
    } else if safari {
        return &[
            "In the menu bar, open Safari, then Settings, then Websites.",
            "Under Notifications, set this address to Allow.",
        ];
    }
    &[
        "Open the browser's settings for this site.",
        "Allow notifications.",
    ]
}

/// The steps for the browser this runs in.
#[component]
pub fn AllowSteps() -> impl IntoView {
    #[cfg(feature = "hydrate")]
    let steps = allow_steps(
        &browser::agent(),
        crate::components::install_prompt::is_standalone(),
    );
    #[cfg(not(feature = "hydrate"))]
    let steps = allow_steps("", false);
    view! {
        <ol class="pwa-preferences__steps">
            {steps.iter().map(|step| view! { <li>{*step}</li> }).collect_view()}
        </ol>
    }
}

#[cfg(feature = "hydrate")]
pub use browser::{unavailable, watch};

#[cfg(feature = "hydrate")]
mod browser {
    use crate::push_client::permission_state;
    use gloo_events::EventListener;
    use leptos::prelude::*;
    use wasm_bindgen::{JsCast, JsValue};

    /// What the browser calls itself. An iPad calls itself a Mac; no Mac has a
    /// touch screen.
    pub(super) fn agent() -> String {
        let navigator = window().navigator();
        let agent = navigator.user_agent().unwrap_or_default();
        if agent.contains("Macintosh") && navigator.max_touch_points() > 1 {
            return agent.replace("Macintosh", "iPad");
        }
        agent
    }

    /// Why this page cannot show notifications at all, and what can. An iPhone
    /// or iPad has them for apps on the home screen only.
    pub fn unavailable() -> &'static str {
        let agent = agent();
        if window().is_secure_context() && (agent.contains("iPhone") || agent.contains("iPad")) {
            "On an iPhone or iPad, notifications need LocalSky on the home screen. In Safari, tap Share, then Add to Home Screen, and open it from there."
        } else {
            "Notifications need a secure address. Open LocalSky by its https address."
        }
    }

    /// Call `changed` whenever the permission is another one than before: at
    /// once where the browser announces it, otherwise when somebody comes back
    /// to the page from the browser's settings. Until the owner is cleaned up.
    pub fn watch(changed: impl Fn() + Clone + 'static) {
        let known = StoredValue::new(permission_state().ok());
        let check = move |_: &web_sys::Event| {
            let now = permission_state().ok();
            if known.try_get_value().is_some_and(|before| before != now) {
                known.set_value(now);
                changed();
            }
        };
        let held = StoredValue::new_local(vec![
            EventListener::new(&document(), "visibilitychange", check.clone()),
            EventListener::new(&window(), "focus", check.clone()),
        ]);
        on_cleanup(move || drop(held.try_update_value(std::mem::take)));
        leptos::task::spawn_local(async move {
            if let Some(status) = permission_status().await {
                let listener = EventListener::new(&status, "change", check);
                // Dropped at once when the page has been left meanwhile.
                held.try_update_value(|held| held.push(listener));
            }
        });
    }

    /// The browser's own record of the permission, which announces changes.
    /// web-sys has it behind a feature this app does not build.
    async fn permission_status() -> Option<web_sys::EventTarget> {
        fn get(of: &JsValue, name: &str) -> Option<JsValue> {
            js_sys::Reflect::get(of, &name.into()).ok()
        }
        let permissions = get(&window().navigator(), "permissions")?;
        let query: js_sys::Function = get(&permissions, "query")?.dyn_into().ok()?;
        let about = js_sys::Object::new();
        js_sys::Reflect::set(&about, &"name".into(), &"notifications".into()).ok()?;
        let answer: js_sys::Promise = query.call1(&permissions, &about).ok()?.dyn_into().ok()?;
        wasm_bindgen_futures::JsFuture::from(answer)
            .await
            .ok()?
            .dyn_into()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::allow_steps;

    const ANDROID: &str = "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/144.0.0.0 Mobile Safari/537.36";
    const SAMSUNG: &str = "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) SamsungBrowser/30.0 Chrome/136.0.0.0 Mobile Safari/537.36";
    const IPHONE: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1";
    const CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/144.0.0.0 Safari/537.36";
    const EDGE: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/144.0.0.0 Safari/537.36 Edg/144.0.0.0";
    const FIREFOX: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:147.0) Gecko/20100101 Firefox/147.0";
    const FIREFOX_ANDROID: &str =
        "Mozilla/5.0 (Android 16; Mobile; rv:147.0) Gecko/147.0 Firefox/147.0";
    const SAFARI: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

    #[test]
    fn each_browser_gets_its_own_steps() {
        let words = |agent: &str, installed: bool| allow_steps(agent, installed).join(" ");
        assert!(words(ANDROID, false).contains("Open Permissions, then Notifications."));
        assert!(words(ANDROID, true).contains("App info"));
        assert!(words(IPHONE, true).contains("Open Notifications, then LocalSky."));
        assert!(words(CHROME, false).contains("left of the address"));
        assert!(words(CHROME, true).contains("window's menu"));
        assert!(words(EDGE, false).contains("Permissions for this site"));
        assert!(words(FIREFOX, false).contains("remove Blocked"));
        assert!(words(FIREFOX_ANDROID, false).contains("Notification until"));
        assert!(words(SAFARI, false).contains("Websites"));
        assert!(words(SAFARI, true).contains("Settings app"));
        // An app window has no address, so no step may send anybody there.
        for agent in [ANDROID, IPHONE, CHROME, EDGE, SAFARI] {
            assert!(!words(agent, true).contains("address"), "{agent}");
        }
        // Nothing is made up for a browser nobody looked at.
        for agent in [SAMSUNG, "", "SomethingElse/1.0"] {
            assert!(
                words(agent, false).contains("settings for this site"),
                "{agent}"
            );
        }
    }
}
