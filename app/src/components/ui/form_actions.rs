// <FormActions/> the buttons that end a form, and what stopped the last save.
// In a side panel the row stays in view while the form scrolls under it, so
// the reason stands in the row too: it is seen wherever the person was.

use leptos::prelude::*;

#[component]
pub fn FormActions(
    /// Why it cannot be saved as it is. Empty when there is nothing to say.
    #[prop(into)]
    why: Signal<String>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="settings-form-actions">
            <Show when=move || why.with(|why| !why.is_empty())>
                <p role="alert" class="settings-form-actions__why">{move || why.get()}</p>
            </Show>
            {children()}
        </div>
    }
}
