// One row that leads somewhere: an icon, what it is, one line about it and a
// mark at the end. The rows of the Settings hub have this shape; About and Help
// use it for their links. A row that leaves the app opens in a new tab and
// ends in the "leaves the app" mark instead of the chevron.

use leptos::prelude::*;

use crate::components::ui::Icon;

#[component]
pub fn LinkRow(
    #[prop(into)] href: String,
    icon: &'static str,
    #[prop(into)] title: String,
    #[prop(into)] subtitle: String,
    /// The guide or another site, not a page of the app.
    #[prop(optional)]
    outside: bool,
) -> impl IntoView {
    let mark = if outside { "external" } else { "chevron-right" };
    view! {
        <a
            class="ui-list-item ui-list-item--link"
            href=href
            target=outside.then_some("_blank")
            rel=outside.then_some("noopener")
        >
            <span class="ui-list-item__icon"><Icon name=icon size=18/></span>
            <span class="ui-list-item__text">
                <span class="ui-list-item__title">{title}</span>
                <span class="ui-list-item__subtitle">{subtitle}</span>
            </span>
            <span class="ui-list-item__trail"><Icon name=mark size=18/></span>
        </a>
    }
}
