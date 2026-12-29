// <FormPart/> the fields of a long form that belong together, under a heading.
// It stands on the page or in the sheet as it is: no box of its own.

use leptos::prelude::*;

#[component]
pub fn FormPart(
    #[prop(into)] title: String,
    /// A line under the heading, when the fields need one.
    #[prop(into, optional)]
    intro: String,
    children: Children,
) -> impl IntoView {
    let name = title.clone();
    view! {
        <section class="form-part" aria-label=name>
            <h3 class="form-part__title">{title}</h3>
            {(!intro.is_empty()).then(|| view! { <p class="form-part__intro">{intro}</p> })}
            {children()}
        </section>
    }
}
