// <Toggle/> iOS-style switch. Two states; clickable label region;
// keyboard-accessible via Space/Enter. Used in settings for boolean
// preferences. <Switch/> is the switch alone, for a row that draws its own
// name.
//
// Where the switch stands is the stylesheet's: at the end of the line on a
// phone, right before its name on a wider screen, so the two never drift apart.

use leptos::prelude::*;

/// It shows `on` and says when it is pressed; what follows is the caller's
/// (a watering rule asks before it goes off).
#[component]
pub fn Switch(
    #[prop(into)] on: Signal<bool>,
    /// For a label's `for`.
    #[prop(into, optional)]
    id: String,
    /// The accessible name, when no label element names the switch.
    #[prop(into, optional)]
    name: String,
    #[prop(into, optional)] disabled: Signal<bool>,
    on_press: Callback<()>,
) -> impl IntoView {
    view! {
        <button
            id=(!id.is_empty()).then_some(id)
            type="button"
            role="switch"
            aria-label=(!name.is_empty()).then_some(name)
            aria-checked=move || if on.get() { "true" } else { "false" }
            class="ui-toggle__switch"
            class:ui-toggle__switch--on=move || on.get()
            disabled=move || disabled.get()
            on:click=move |_| on_press.run(())
        >
            <span class="ui-toggle__thumb"></span>
        </button>
    }
}

#[component]
pub fn Toggle(
    checked: RwSignal<bool>,
    /// Stable DOM ID for client-only controls alongside server-rendered toggles.
    #[prop(optional, into)]
    id: String,
    /// Visible label, beside the switch.
    #[prop(into)]
    label: String,
    /// Optional helptext rendered under the label in --text-dim.
    #[prop(into, optional)]
    helptext: String,
    /// Disabled state. Defaults false.
    #[prop(default = false)]
    disabled: bool,
    /// User action only: programmatic reseeding must not submit another save.
    #[prop(optional)]
    on_change: Option<Callback<bool>>,
    /// What a press does instead of turning the switch over, for one that asks
    /// a question first.
    #[prop(optional)]
    on_press: Option<Callback<()>>,
) -> impl IntoView {
    let id = if id.is_empty() {
        format!("toggle-{}", uuid_like())
    } else {
        id
    };
    let label_owned = label;
    let help_owned = helptext.clone();
    view! {
        <div class="ui-toggle" class:ui-toggle--disabled=move || disabled>
            <label for=id.clone() class="ui-toggle__label-block">
                <div class="ui-toggle__label-text">
                    <span class="ui-toggle__label">{label_owned.clone()}</span>
                    {(!helptext.is_empty()).then(|| view! {
                        <span class="ui-toggle__helptext">{help_owned.clone()}</span>
                    })}
                </div>
            </label>
            <Switch
                id=id
                on=checked
                disabled=Signal::stored(disabled)
                on_press=Callback::new(move |()| {
                    if let Some(on_press) = on_press {
                        on_press.run(());
                        return;
                    }
                    let next = !checked.get_untracked();
                    checked.set(next);
                    if let Some(on_change) = on_change {
                        on_change.run(next);
                    }
                })
            />
        </div>
    }
}

/// Pseudo-unique id for label htmlFor binding. Browser doesn't require
/// global uniqueness within a page for `for=` -> `id=` pairs we control,
/// but distinct ids help screen readers in repeated lists.
fn uuid_like() -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    format!("{n:x}")
}
