// <FormRow/> one of several alike things in a form part (a reading, a probe, a
// channel): its name, the way to take it out, its fields. A hairline stands
// between two of them, no box.

use leptos::prelude::*;

use super::Button;

#[component]
pub fn FormRow(
    /// What the row is about, in the person's words ("Rain today").
    #[prop(into)]
    name: Signal<String>,
    on_remove: Callback<()>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="form-row" role="group" aria-label=move || name.get()>
            <div class="form-row__head">
                <h4 class="form-row__name">{move || crate::components::settings::sensors::path_breaks(&name.get())}</h4>
                <Button
                    variant="ghost"
                    size="sm"
                    aria_label=Signal::derive(move || format!("Remove {}", name.get()))
                    on_click=Callback::new(move |_| on_remove.run(()))
                >
                    "Remove"
                </Button>
            </div>
            <div class="form-row__fields">{children()}</div>
        </div>
    }
}
