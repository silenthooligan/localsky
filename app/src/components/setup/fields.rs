use leptos::prelude::*;

/// The fields of a step. Nothing can be chosen before the draft is there: its
/// own values would replace the choice.
#[component]
pub fn StepFields(loaded: RwSignal<bool>, children: Children) -> impl IntoView {
    view! {
        <fieldset class="setup-fields" disabled=move || !loaded.get()>{children()}</fieldset>
    }
}
