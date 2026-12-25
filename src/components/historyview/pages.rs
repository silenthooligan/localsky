// The one way History draws a long log: the newest days first, more as the
// reader comes near the end. The whole range is loaded and filtered; only the
// drawing is paged, because hundreds of days at once blocked the page for
// seconds and made it a hundred screens tall. A page opened here arrives with
// its first days in it, and the older ones are loaded behind them (`Rest`).

use std::sync::Arc;

use leptos::prelude::*;

use crate::components::ui::{Button, SkeletonRows};

/// Days drawn at open, and added each time.
pub(super) const PAGE: usize = 14;

/// Draws one day of the log by its place in it, newest first.
pub(super) type DrawDay = Arc<dyn Fn(usize) -> AnyView + Send + Sync>;

/// The days after the first page. While they are not here, the variant says
/// how many days the log has in all.
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
pub(super) enum Rest {
    Here,
    Coming(usize),
    /// The browser asked and got no answer.
    Missing(usize),
}

impl Rest {
    /// How many days can be drawn.
    pub(super) fn drawable(self) -> usize {
        match self {
            Self::Here => usize::MAX,
            Self::Coming(_) | Self::Missing(_) => PAGE,
        }
    }
}

/// What stands in the log's place while a search has no answer: it looks
/// through every day, also those that are not here yet.
pub(super) fn waits_for_the_rest(search: &str, rest: RwSignal<Rest>) -> Option<AnyView> {
    if search.is_empty() {
        return None;
    }
    match rest.get() {
        Rest::Here => None,
        Rest::Coming(_) => Some(view! { <SkeletonRows count=4/> }.into_any()),
        Rest::Missing(_) => Some(
            view! { <p role="alert">"Older days could not be loaded, so they cannot be searched. Reload to try again."</p> }
                .into_any(),
        ),
    }
}

fn end_line(shown: usize, total: usize) -> String {
    if shown < total {
        format!("Showing {shown} of {total} days")
    } else {
        "That is everything in this range.".to_string()
    }
}

fn announcement(added: usize, shown: usize, total: usize) -> String {
    let days = if added == 1 { "day" } else { "days" };
    let line = end_line(shown, total);
    let stop = if line.ends_with('.') { "" } else { "." };
    format!("{added} more {days} shown. {line}{stop}")
}

#[component]
pub(super) fn LogPages(
    /// Days here to be drawn. It grows once, when the rest arrives.
    here: Signal<usize>,
    rest: RwSignal<Rest>,
    day: DrawDay,
    /// Class of the element that holds the days.
    class: &'static str,
    /// A single day or month is small: draw it whole.
    whole: bool,
    /// Which log this is (address and search), so the days drawn are given
    /// back to the same log only.
    log: String,
    /// True while the page prints: every day is drawn.
    printing: RwSignal<bool>,
) -> impl IntoView {
    let total = Signal::derive(move || match rest.get() {
        Rest::Here => here.get(),
        Rest::Coming(days) | Rest::Missing(days) => days,
    });
    let all = here.get_untracked();
    #[cfg(feature = "hydrate")]
    let place = browser::recall(&log);
    #[cfg(feature = "hydrate")]
    let start = place.as_ref().map_or(PAGE, |p| p.days.max(PAGE));
    #[cfg(not(feature = "hydrate"))]
    let start = PAGE;
    let shown = RwSignal::new(if whole { all } else { start.min(all) });
    let drawn = Memo::new(move |_| {
        if printing.get() {
            here.get()
        } else {
            shown.get()
        }
    });
    // A memo, so the button stays the same element, focus included, from one
    // page to the next. The line and the button go by what is on the page, so
    // they are right in print too.
    let missing = move || matches!(rest.get(), Rest::Missing(_));
    let more = Memo::new(move |_| drawn.get() < total.get() && !missing());
    let status = RwSignal::new(String::new());
    let end = NodeRef::<leptos::html::Div>::new();
    let line = NodeRef::<leptos::html::P>::new();

    #[cfg(feature = "hydrate")]
    let remembered = log.clone();
    let older = Callback::new(move |()| {
        let before = shown.get_untracked();
        let next = (before + PAGE).min(here.get_untracked());
        if next == before {
            return;
        }
        let total = total.get_untracked();
        shown.set(next);
        status.set(announcement(next - before, next, total));
        #[cfg(feature = "hydrate")]
        {
            browser::remember(&remembered, next, 0.0);
            if next == total {
                browser::hand_over_focus(end, line);
            }
        }
    });

    #[cfg(feature = "hydrate")]
    {
        browser::load_near_end(end, shown, here, older);
        browser::remember_on_leaving(log.clone(), shown);
        if let Some(place) = place {
            if rest.get_untracked() == Rest::Here {
                place.scroll_back(log, shown);
            } else {
                // A reload: the page starts with the days the server drew, and
                // goes on to the reader's place once those are here.
                let mut place = Some((place, log));
                Effect::new(move |_| {
                    if rest.get() != Rest::Here {
                        return;
                    }
                    if let Some((place, log)) = place.take() {
                        let here = here.get_untracked();
                        shown.update(|days| *days = (*days).max(place.days).min(here));
                        place.scroll_back(log, shown);
                    }
                });
            }
        }
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = log;

    view! {
        <div class=class>
            <For each=move || 0..drawn.get() key=|i| *i children=move |i| day(i)/>
        </div>
        <div class="log-end" node_ref=end>
            <p class="log-end__line" tabindex="-1" node_ref=line>{move || {
                let line = end_line(drawn.get(), total.get());
                if missing() { format!("{line}. The older ones could not be loaded. Reload to try again.") } else { line }
            }}</p>
            {move || more.get().then(|| view! {
                <Button variant="secondary" size="sm" loading=Signal::derive(move || drawn.get() == here.get())
                    on_click=Callback::new(move |_| older.run(()))>"Older days"</Button>
            })}
            <span class="sr-only" role="status">{move || status.get()}</span>
        </div>
    }
}

#[cfg(feature = "hydrate")]
pub(super) use browser::watch_print;

#[cfg(feature = "hydrate")]
mod browser {
    use gloo_events::{EventListener, EventListenerOptions};
    use leptos::html;
    use leptos::prelude::*;
    use wasm_bindgen::{closure::Closure, JsCast, JsValue};

    /// Where a reader was in a log, kept in the browser's history entry: Back
    /// and reload find it again, a fresh visit starts at the newest day.
    #[derive(serde::Serialize, serde::Deserialize)]
    pub(super) struct Place {
        log: String,
        pub(super) days: usize,
        pub(super) y: f64,
    }

    const KEY: &str = "history_log";

    pub(super) fn recall(log: &str) -> Option<Place> {
        let state = window().history().ok()?.state().ok()?;
        let text = js_sys::Reflect::get(&state, &KEY.into())
            .ok()?
            .as_string()?;
        serde_json::from_str::<Place>(&text)
            .ok()
            .filter(|p| p.log == log)
    }

    pub(super) fn remember(log: &str, days: usize, y: f64) {
        let Ok(history) = window().history() else {
            return;
        };
        let place = Place {
            log: log.to_string(),
            days,
            y,
        };
        let Ok(text) = serde_json::to_string(&place) else {
            return;
        };
        // Whatever else the entry holds stays in it.
        let state = js_sys::Object::new();
        if let Ok(old) = history.state() {
            if old.is_object() {
                js_sys::Object::assign(&state, old.unchecked_ref::<js_sys::Object>());
            }
        }
        let _ = js_sys::Reflect::set(&state, &KEY.into(), &JsValue::from_str(&text));
        let _ = history.replace_state(&state, "");
    }

    /// Hold a listener or observer until its owner is cleaned up.
    fn hold<T: 'static>(value: T) {
        let held = StoredValue::new_local(Some(value));
        on_cleanup(move || drop(held.try_update_value(Option::take)));
    }

    /// On `document`, so it runs before the router's listener on `window`
    /// changes the history entry.
    pub(super) fn remember_on_leaving(log: String, shown: RwSignal<usize>) {
        hold(EventListener::new(&document(), "click", move |ev| {
            if leaves_the_entry(ev) {
                let y = window().scroll_y().unwrap_or(0.0);
                remember(&log, shown.get_untracked(), y);
            }
        }));
    }

    /// A plain click on a link to another address in this window. After any
    /// other click the reader is still here, and a stored place would throw
    /// them back to it when the same log is drawn anew.
    fn leaves_the_entry(ev: &web_sys::Event) -> bool {
        let Some(click) = ev.dyn_ref::<web_sys::MouseEvent>() else {
            return false;
        };
        if click.button() != 0
            || click.ctrl_key()
            || click.meta_key()
            || click.shift_key()
            || click.alt_key()
        {
            return false;
        }
        let Some(link) = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|e| e.closest("a[href]").ok().flatten())
            .and_then(|e| e.dyn_into::<web_sys::HtmlAnchorElement>().ok())
        else {
            return false;
        };
        let here = window().location();
        let same_address = here.pathname().is_ok_and(|path| path == link.pathname())
            && here.search().is_ok_and(|search| search == link.search());
        matches!(link.target().as_str(), "" | "_self")
            && !link.has_attribute("download")
            && !same_address
    }

    impl Place {
        pub(super) fn scroll_back(self, log: String, shown: RwSignal<usize>) {
            if self.y <= 0.0 {
                return;
            }
            let _ = request_animation_frame(move || {
                // The log may have been drawn anew meanwhile; that one scrolls.
                let Some(days) = shown.try_get_untracked() else {
                    return;
                };
                // At once: the page's smooth scrolling would run past every day.
                let options = web_sys::ScrollToOptions::new();
                options.set_top(self.y);
                options.set_behavior(web_sys::ScrollBehavior::Instant);
                window().scroll_to_with_scroll_to_options(&options);
                remember(&log, days, 0.0);
            });
        }
    }

    struct Watch {
        observer: web_sys::IntersectionObserver,
        _callback: Closure<dyn FnMut(js_sys::Array)>,
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            self.observer.disconnect();
        }
    }

    /// True while keyboard focus is in the log, on the end line's button or on
    /// something after it. Days added then would push the focused control away,
    /// or put the button out of reach behind them, so only the button adds.
    /// A row clicked with the mouse has focus too, but does not show it.
    fn read_by_keyboard(end: &web_sys::HtmlDivElement) -> bool {
        let Some(active) = document().active_element() else {
            return false;
        };
        let in_log = || {
            end.previous_element_sibling()
                .is_some_and(|log| log.contains(Some(&active)))
        };
        // What the end line's box contains counts as following it.
        let from_end_on = || {
            end.compare_document_position(&active) & web_sys::Node::DOCUMENT_POSITION_FOLLOWING != 0
        };
        active.matches(":focus-visible").unwrap_or(false) && (in_log() || from_end_on())
    }

    /// Runs `older` when the end line comes within one screen below the
    /// window. A new observer after each page reports at once, so a page
    /// shorter than that distance is followed by the next.
    ///
    /// The margin above is endless and a line above the window is left alone:
    /// someone who went past the log (End, the scroll bar) reaches what is below
    /// it, keeps their place on the way up again, and finds the button there.
    /// So does someone at the end of the page: beside the insights the log is
    /// the longest thing on it, and the foot of the page would never be reached.
    pub(super) fn load_near_end(
        end: NodeRef<html::Div>,
        shown: RwSignal<usize>,
        here: Signal<usize>,
        older: Callback<()>,
    ) {
        Effect::new(move |_| {
            if shown.get() >= here.get() {
                return;
            }
            let Some(end) = end.get() else { return };
            let target = end.clone();
            let callback =
                Closure::<dyn FnMut(js_sys::Array)>::new(move |entries: js_sys::Array| {
                    let last = entries.get(entries.length().saturating_sub(1));
                    let entry: &web_sys::IntersectionObserverEntry = last.unchecked_ref();
                    let top = entry.bounding_client_rect().top();
                    if entry.is_intersecting() && top >= 0.0 && !read_by_keyboard(&target) {
                        load_unless_passing(target.clone(), top, shown, older);
                    }
                });
            let options = web_sys::IntersectionObserverInit::new();
            options.set_root_margin("1000000px 0px 100% 0px");
            let Ok(observer) = web_sys::IntersectionObserver::new_with_options(
                callback.as_ref().unchecked_ref(),
                &options,
            ) else {
                return;
            };
            observer.observe(&end);
            hold(Watch {
                observer,
                _callback: callback,
            });
        });
    }

    /// The End key flies past the line in a few frames, and a page added under
    /// it would leave the reader in the middle of the log. So look again after
    /// a moment: load once the line moves at reading or flicking speed.
    fn load_unless_passing(
        end: web_sys::HtmlDivElement,
        before: f64,
        shown: RwSignal<usize>,
        older: Callback<()>,
    ) {
        let Some(asked) = shown.try_get_untracked() else {
            return;
        };
        let _ = set_timeout(
            move || {
                // Gone, or loaded meanwhile.
                if shown.try_get_untracked() != Some(asked) || !end.is_connected() {
                    return;
                }
                let screen = window()
                    .inner_height()
                    .ok()
                    .and_then(|h| h.as_f64())
                    .unwrap_or(0.0);
                let top = end.get_bounding_client_rect().top();
                if top < 0.0 || top > 2.0 * screen {
                    return; // passed, or out of reach again
                }
                if at_the_foot(screen) {
                    return;
                }
                if (top - before).abs() > screen / 2.0 {
                    load_unless_passing(end, top, shown, older);
                } else if !read_by_keyboard(&end) {
                    older.run(());
                }
            },
            std::time::Duration::from_millis(100),
        );
    }

    /// Whether the reader has scrolled to where the page ends.
    fn at_the_foot(screen: f64) -> bool {
        let y = window().scroll_y().unwrap_or(0.0);
        let height = document()
            .document_element()
            .map_or(0.0, |page| f64::from(page.scroll_height()));
        y > 0.0 && height - screen - y < 2.0
    }

    /// The button leaves with the last page. Whoever was on it stands on the
    /// line beside it instead of at the top of the document.
    pub(super) fn hand_over_focus(end: NodeRef<html::Div>, line: NodeRef<html::P>) {
        let (Some(end), Some(line)) = (end.get_untracked(), line.get_untracked()) else {
            return;
        };
        let inside = document()
            .active_element()
            .is_some_and(|active| end.contains(Some(&active)));
        if inside {
            let options = web_sys::FocusOptions::new();
            options.set_prevent_scroll(true);
            let _ = line.focus_with_options(&options);
        }
    }

    /// Print covers the whole range, however it was started.
    pub(in crate::components::historyview) fn watch_print(printing: RwSignal<bool>) {
        hold(EventListener::new(&window(), "beforeprint", move |_| {
            printing.set(true)
        }));
        hold(EventListener::new(&window(), "afterprint", move |_| {
            printing.set(false)
        }));
        // Where `afterprint` never comes, the reader's next move brings the
        // short page back. Not `scroll`: a real print can send it by itself.
        for sign in ["keydown", "pointerdown", "wheel"] {
            hold(EventListener::new_with_options(
                &window(),
                sign,
                EventListenerOptions::run_in_capture_phase(),
                move |_| {
                    if printing.get_untracked() {
                        printing.set(false);
                    }
                },
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_line_says_how_much_is_shown_and_when_that_is_all() {
        assert_eq!(end_line(28, 445), "Showing 28 of 445 days");
        assert_eq!(end_line(445, 445), "That is everything in this range.");
    }

    #[test]
    fn each_page_is_announced_in_its_own_words() {
        assert_eq!(
            announcement(PAGE, 28, 445),
            "14 more days shown. Showing 28 of 445 days."
        );
        assert_eq!(
            announcement(1, 29, 29),
            "1 more day shown. That is everything in this range."
        );
    }
}
