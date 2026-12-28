// <SaveBar/>, the Save of a long form, kept at the bottom of the window while
// the form has unsaved changes and out of the page the rest of the time.
// It is sticky, not fixed: at the end of the form it takes its own place in
// the page, so it never covers the last control. Put it last in the form's
// container, outside a fieldset that is disabled while saving.
//
// It looks after the keyboard focus. When it appears, the field being edited
// is brought above it. When it leaves, the focus goes back to the control
// that was edited last, or to the container's heading.
//
// And it tells the notices where it stands, so they come up above it.

use leptos::prelude::*;

use super::Button;

#[component]
pub fn SaveBar(
    /// The form has unsaved changes.
    #[prop(into)]
    visible: Signal<bool>,
    #[prop(into)] saving: Signal<bool>,
    /// Goes up with every change of the form, so the bar knows which control
    /// was edited last.
    #[prop(into)]
    edits: Signal<u32>,
    /// Why the last save did not happen, in place of "Unsaved changes": the
    /// form's own message can be a screen away from this Save.
    #[prop(into, optional)]
    problem: Signal<String>,
    /// The settings were changed somewhere else, so Save cannot go through as
    /// it is: its button loads the current ones, and `on_save` does that.
    #[prop(into, optional)]
    behind: Signal<bool>,
    on_save: Callback<()>,
    /// Puts the form back as it was loaded or last saved.
    on_discard: Callback<()>,
) -> impl IntoView {
    let anchor = NodeRef::<leptos::html::P>::new();
    let bar = NodeRef::<leptos::html::Section>::new();
    // Save or Discard was pressed, so the focus was in the bar.
    let pressed = StoredValue::new(false);
    #[cfg(feature = "hydrate")]
    {
        keep_focus(anchor, visible, saving, edits, pressed);
        keep_notices_above(bar);
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = edits;

    view! {
        // Always in the page, so a screen reader hears it once, when it fills.
        <p class="sr-only" role="status" node_ref=anchor>
            {move || visible.get().then_some("There are unsaved changes. Save and Discard follow the form.")}
        </p>
        <Show when=move || visible.get()>
            <section class="ui-save-bar" aria-label="Unsaved changes" node_ref=bar>
                {move || {
                    let problem = problem.get();
                    if problem.is_empty() {
                        view! { <p class="ui-save-bar__text">"Unsaved changes"</p> }.into_any()
                    } else {
                        view! { <p class="ui-save-bar__text ui-save-bar__text--problem" role="alert">{problem}</p> }.into_any()
                    }
                }}
                <Button
                    variant="secondary"
                    disabled=saving
                    on_click=Callback::new(move |_| {
                        pressed.set_value(true);
                        on_discard.run(());
                    })
                >"Discard"</Button>
                <Button
                    variant="primary"
                    loading=saving
                    on_click=Callback::new(move |_| {
                        pressed.set_value(true);
                        on_save.run(());
                    })
                >{move || if behind.get() { "Load the current settings" } else { "Save changes" }}</Button>
            </section>
        </Show>
    }
}

/// The control that has the focus, unless it is one of the bar's own.
#[cfg(feature = "hydrate")]
fn focused_control() -> Option<web_sys::HtmlElement> {
    use wasm_bindgen::JsCast;
    document()
        .active_element()
        .filter(|e| {
            e.matches("input, select, textarea, button, a")
                .unwrap_or(false)
                && !e.matches(".ui-save-bar *").unwrap_or(false)
        })?
        .dyn_into()
        .ok()
}

/// Where the notices would lie on the bar, writes on them how far above the
/// window's lower edge it begins (`--save-bar-top`, style/_primitives.scss), so
/// they come up above it. Looked at again whenever either may have moved: the bar
/// goes with the page once its form ends and is taller while it says why a save
/// failed, and every notice makes the notices taller.
#[cfg(feature = "hydrate")]
fn keep_notices_above(bar: NodeRef<leptos::html::Section>) {
    use wasm_bindgen::{closure::Closure, JsCast};

    const NAME: &str = "--save-bar-top";
    type Watch = (web_sys::ResizeObserver, Closure<dyn FnMut()>);
    let watch = StoredValue::new_local(None::<Watch>);
    let notices = || {
        document()
            .query_selector(".ui-toast-viewport")
            .ok()
            .flatten()?
            .dyn_into::<web_sys::HtmlElement>()
            .ok()
    };
    let stop = move || {
        let Some((observer, tell)) = watch.try_update_value(Option::take).flatten() else {
            return;
        };
        observer.disconnect();
        for event in ["scroll", "resize"] {
            let _ = window().remove_event_listener_with_callback_and_bool(
                event,
                tell.as_ref().unchecked_ref(),
                true,
            );
        }
        if let Some(notices) = notices() {
            let _ = notices.style().remove_property(NAME);
        }
    };
    Effect::new(move |_| {
        let bar = bar.get();
        stop();
        let Some(bar) = bar else { return };
        let shown = bar.clone();
        let tell: Closure<dyn FnMut()> = Closure::new(move || {
            let Some(notices) = notices() else { return };
            // First at the place they have by themselves.
            let _ = notices.style().remove_property(NAME);
            let (bar, own) = (
                shown.get_bounding_client_rect(),
                notices.get_bounding_client_rect(),
            );
            let covers = own.top() < bar.bottom()
                && own.bottom() > bar.top()
                && own.left() < bar.right()
                && own.right() > bar.left();
            if let (true, Ok(height)) = (covers, window().inner_height()) {
                let above = height.as_f64().unwrap_or_default() - bar.top();
                let _ = notices.style().set_property(NAME, &format!("{above}px"));
            }
        });
        let call: &js_sys::Function = tell.as_ref().unchecked_ref();
        // It answers at once, and then with every change of a size.
        let Ok(observer) = web_sys::ResizeObserver::new(call) else {
            return;
        };
        observer.observe(&bar);
        if let Some(notices) = notices() {
            observer.observe(&notices);
        }
        // `true`: a side panel scrolls by itself, and its scroll does not bubble.
        for event in ["scroll", "resize"] {
            let _ = window().add_event_listener_with_callback_and_bool(event, call, true);
        }
        watch.set_value(Some((observer, tell)));
    });
    on_cleanup(stop);
}

#[cfg(feature = "hydrate")]
fn keep_focus(
    anchor: NodeRef<leptos::html::P>,
    visible: Signal<bool>,
    saving: Signal<bool>,
    edits: Signal<u32>,
    pressed: StoredValue<bool>,
) {
    use wasm_bindgen::JsCast;

    let edited = StoredValue::new_local(None::<web_sys::HtmlElement>);
    Effect::new(move |_| {
        edits.get();
        if let Some(control) = focused_control() {
            edited.set_value(Some(control));
        }
    });

    // The field had the focus before the bar was there, so the browser has
    // not made room for it. The room itself is the scroll padding in the style.
    Effect::new(move |_| {
        if !visible.get() {
            return;
        }
        let _ = request_animation_frame(|| {
            if let Some(control) = focused_control() {
                let options = web_sys::ScrollIntoViewOptions::new();
                options.set_block(web_sys::ScrollLogicalPosition::Nearest);
                control.scroll_into_view_with_scroll_into_view_options(&options);
            }
        });
    });

    // Runs when the bar leaves, and when a save that failed is over: its
    // button was disabled meanwhile, which drops the focus too.
    Effect::new(move |_| {
        let (visible, saving) = (visible.get(), saving.get());
        if saving || !pressed.get_value() {
            return;
        }
        let Some(form) = anchor.get_untracked().and_then(|p| p.parent_element()) else {
            return;
        };
        pressed.set_value(false);
        let edited = edited.get_value();
        // After the page has changed: the bar is gone, the fields work again.
        let _ = request_animation_frame(move || {
            if focused_control().is_some() {
                return; // the person has moved on
            }
            let find = |selector: &str| {
                form.query_selector(selector)
                    .ok()
                    .flatten()
                    .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
            };
            let target = if visible {
                find(".ui-save-bar .btn--primary")
            } else {
                edited
                    .filter(|e| e.is_connected() && !e.matches(":disabled").unwrap_or(true))
                    // On a touch screen a text field would open the keyboard.
                    .filter(|e| {
                        let touch = window()
                            .match_media("(pointer: coarse)")
                            .ok()
                            .flatten()
                            .is_some_and(|m| m.matches());
                        !(touch && e.matches("input, textarea").unwrap_or(false))
                    })
                    .or_else(|| {
                        let heading = find("h1, h2")?;
                        if !heading.has_attribute("tabindex") {
                            let _ = heading.set_attribute("tabindex", "-1");
                        }
                        Some(heading)
                    })
            };
            if let Some(target) = target {
                let options = web_sys::FocusOptions::new();
                options.set_prevent_scroll(true);
                let _ = target.focus_with_options(&options);
            }
        });
    });
}
