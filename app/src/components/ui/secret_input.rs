// <SecretInput/>, the one masked-input-with-reveal primitive. Renders a
// `<input>` that starts masked (type=password) plus a real `<button>`
// eye/eye-off toggle that flips the input between password and text. The
// toggle is keyboard operable (a native button), carries an aria-label
// that tracks state ("Show secret" / "Hide secret"), and exposes
// aria-pressed so assistive tech announces the reveal state. The input
// keeps whatever id/autocomplete wiring the caller passes so FormField's
// aria-describedby effect and the browser's autofill still target it.
//
// Binding is callback-shaped (not a hard RwSignal) so every existing
// caller fits: a settings field passes its RwSignal read + a setter
// closure; the source-config form passes the serde-backed read + a
// cfg.update closure. Default state is masked.

use leptos::ev;
use leptos::prelude::*;

use crate::components::ui::Icon;

/// Tells what a person enters in a field from what a password manager or the
/// browser puts there unasked. LocalSky's own login is saved for this address,
/// so a user name beside a password can be filled with it, and a Save would
/// then store that login as the other service's.
///
/// Typing, pasting and dictating are a person's. A filled value is taken only
/// after the person has used the field; before that it is taken out again.
#[derive(Clone, Copy)]
pub struct ByHand(StoredValue<bool>);

impl ByHand {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(StoredValue::new(false))
    }

    /// The person clicked in the field or pressed a key there. Not Tab, which
    /// only leaves it.
    pub fn used(self, ev: &ev::Event) {
        if ev.is_trusted() {
            self.0.set_value(true);
        }
    }

    /// The field's new value if it is a person's. None, with `current` back in
    /// the field, if it is not.
    pub fn entered(self, ev: &ev::Event, current: &str) -> Option<String> {
        #[cfg(feature = "hydrate")]
        {
            use wasm_bindgen::JsCast;
            let typed = ev.is_trusted()
                && ev.dyn_ref::<web_sys::InputEvent>().is_some_and(|e| {
                    !matches!(e.input_type().as_str(), "" | "insertReplacementText")
                });
            if !typed && !self.0.get_value() {
                if let Some(input) = ev
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
                {
                    input.set_value(current);
                }
                return None;
            }
            self.0.set_value(true);
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = current;
        Some(event_target_value(ev))
    }
}

#[component]
pub fn SecretInput(
    /// Current value (read side). Drives `prop:value`.
    #[prop(into)]
    value: Signal<String>,
    /// Fired on every keystroke with the new value.
    #[prop(into, optional)]
    on_input: Option<Callback<String>>,
    /// Fired on the native change event (blur/commit) with the value.
    #[prop(into, optional)]
    on_change: Option<Callback<String>>,
    /// Placeholder shown while empty.
    #[prop(into, optional)]
    placeholder: String,
    /// Input id (used by `<label for>` / aria-describedby wiring).
    #[prop(into, optional)]
    id: String,
    /// autocomplete hint (e.g. "current-password", "new-password", "off").
    #[prop(into, default = "off".to_string())]
    autocomplete: String,
    /// The input's name, which a password manager reads as well.
    #[prop(into, optional)]
    name: String,
    /// Another service's secret on a page of ours: take only what a person
    /// enters, never a fill nobody asked for (see `ByHand`).
    #[prop(default = false)]
    by_hand: bool,
    /// Disabled state. Defaults false.
    #[prop(into, optional)]
    disabled: Signal<bool>,
) -> impl IntoView {
    let revealed = RwSignal::new(false);

    let hand = ByHand::new();
    let name = (!name.is_empty()).then_some(name);
    let input_id = if id.is_empty() { None } else { Some(id) };
    let placeholder = if placeholder.is_empty() {
        None
    } else {
        Some(placeholder)
    };

    let on_input_cb = on_input;
    let on_change_cb = on_change;

    let input_handler = move |ev: ev::Event| {
        let entered = if by_hand {
            hand.entered(&ev, &value.get_untracked())
        } else {
            Some(event_target_value(&ev))
        };
        if let (Some(cb), Some(entered)) = (on_input_cb, entered) {
            cb.run(entered);
        }
    };
    let change_handler = move |ev: ev::Event| {
        if let Some(cb) = on_change_cb {
            cb.run(event_target_value(&ev));
        }
    };

    view! {
        <div class="ui-secret-input">
            <input
                id=input_id
                type=move || if revealed.get() { "text" } else { "password" }
                class="ui-input ui-secret-input__field"
                autocomplete=autocomplete
                name=name
                placeholder=placeholder
                prop:disabled=move || disabled.get()
                prop:value=move || value.get()
                on:pointerdown=move |ev| hand.used(&ev)
                on:keydown=move |ev| { if ev.key() != "Tab" { hand.used(&ev) } }
                on:input=input_handler
                on:change=change_handler
            />
            <button
                type="button"
                class="ui-secret-input__toggle"
                aria-label=move || if revealed.get() { "Hide secret" } else { "Show secret" }
                aria-pressed=move || if revealed.get() { "true" } else { "false" }
                prop:disabled=move || disabled.get()
                tabindex="0"
                on:click=move |_| {
                    if !disabled.get() {
                        revealed.update(|r| *r = !*r);
                    }
                }
            >
                {move || {
                    let glyph = if revealed.get() { "eye-off" } else { "eye" };
                    view! { <Icon name=glyph size=18/> }
                }}
            </button>
        </div>
    }
}
