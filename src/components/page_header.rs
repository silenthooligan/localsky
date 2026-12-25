// Global page header. Rendered once in app.rs above <Routes/>, so it
// appears on every route. Appearance and detail level stay within reach.
//
// v2: dual segments instead of a flip-toggle. A single pill that
// flipped between "Simple" and "Nerd" hid the fact that there were
// two states; making both labels visible at once communicates that
// the user is choosing between modes, with the active mode lit and
// the other dimmed. Clicking either segment switches.

use crate::app::NerdMode;
use leptos::prelude::*;

#[component]
pub fn PageHeader() -> impl IntoView {
    let theme = crate::components::settings::theme::use_theme();
    let nerd_mode = use_context::<NerdMode>()
        .map(|n| n.0)
        .unwrap_or_else(|| RwSignal::new(false));

    let set_simple = move |_| nerd_mode.set(false);
    let set_nerd = move |_| nerd_mode.set(true);

    let simple_class = move || {
        if !nerd_mode.get() {
            "mode-toggle__seg is-active"
        } else {
            "mode-toggle__seg"
        }
    };
    let nerd_class = move || {
        if nerd_mode.get() {
            "mode-toggle__seg is-active"
        } else {
            "mode-toggle__seg"
        }
    };

    view! {
        <div class="page-header" aria-label="Page header">
            <crate::components::connection::ConnPill/>
            <label class="appearance-control">
                <span class="sr-only">"Display mode"</span>
                {move || view! { <crate::components::ui::Icon name={match theme.0.get().as_str() { "light" => "sun", "dark" => "moon", _ => "theme" }} size=16u32/> }}
                <select aria-label="Display mode" prop:value=move || theme.0.get()
                    on:change=move |ev| theme.pick(event_target_value(&ev))>
                    <option value="light">"Light"</option>
                    // What a page wears until its browser says otherwise.
                    <option value="dark" selected>"Dark"</option>
                    <option value="auto">"Auto"</option>
                    <option value="hc">"High contrast"</option>
                </select>
            </label>
            <div class="mode-toggle" role="group" aria-label="Detail level">
                <button
                    type="button"
                    class=simple_class
                    on:click=set_simple
                    aria-pressed=move || if !nerd_mode.get() { "true" } else { "false" }
                    title="Simple mode: show only the verdict and the rules currently blocking, hide engine math"
                >
                    "Simple"
                </button>
                <button
                    type="button"
                    class=nerd_class
                    on:click=set_nerd
                    aria-pressed=move || if nerd_mode.get() { "true" } else { "false" }
                    title="Nerd mode: show the forecast intelligence, ET0, the advisory soil model and the full skip-check breakdown"
                >
                    "Nerd"
                </button>
            </div>
        </div>
    }
}
