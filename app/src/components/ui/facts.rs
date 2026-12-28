// <Fact/>, one line of a name-and-value list (`<dl class="facts">`): what is
// known, planned, counted or set. A number being measured now is a StatTile.

use leptos::prelude::*;

#[component]
pub fn Fact(
    #[prop(into)] label: String,
    /// The value with its unit, or "-" while it is unknown.
    #[prop(into)]
    value: Signal<String>,
    /// A short remark after the value.
    #[prop(into, optional)]
    note: Signal<String>,
    /// "is-good", "is-need" or "is-warn"; empty for an ordinary value.
    #[prop(into, optional)]
    tone: Signal<&'static str>,
) -> impl IntoView {
    view! {
        <div>
            <dt>{label}</dt>
            <dd class=move || tone.get()>
                {move || value.get()}
                <Show when=move || !note.get().is_empty()><small>{move || note.get()}</small></Show>
            </dd>
        </div>
    }
}
