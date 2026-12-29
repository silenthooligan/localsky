// <Disclosure/>, the one look for a section that opens: a full-width row that
// says what is inside, with a chevron at its end that turns. For explanation,
// evidence and long logs. A setting, an action or a list row never goes inside
// one (docs/DESIGN.md); tests/e2e/in-view.spec.ts holds every page to that.
//
// A native <details> underneath, so it works before hydration and the
// browser's find-in-page opens it.

use leptos::prelude::*;

#[component]
pub fn Disclosure(
    /// What is inside, in a few words.
    #[prop(into, optional)]
    label: Signal<String>,
    /// A short note after the label, such as a count. Empty: not shown.
    #[prop(into, optional)]
    meta: Signal<String>,
    /// The row's content where a label is not enough, such as a day of a log
    /// with its date and result. The row, its height and chevron stay the same.
    #[prop(optional)]
    row: Option<AnyView>,
    /// Open to begin with. The user's own choice stands until this changes.
    #[prop(into, optional)]
    open: Signal<bool>,
    /// Inside a panel: a line of text with its arrow, not a box in a box.
    #[prop(optional)]
    quiet: bool,
    /// A class of the caller's, for what is inside.
    #[prop(into, optional)]
    class: String,
    children: Children,
) -> impl IntoView {
    let row = row.unwrap_or_else(|| {
        view! {
            <span class="ui-disclosure__label">{move || label.get()}</span>
            {move || {
                let meta = meta.get();
                (!meta.is_empty()).then(|| view! { <span class="ui-disclosure__meta">{meta}</span> })
            }}
        }
        .into_any()
    });
    let look = if quiet {
        "ui-disclosure ui-disclosure--quiet"
    } else {
        "ui-disclosure"
    };
    view! {
        <details class=format!("{look} {class}").trim_end().to_string() open=move || open.get()>
            <summary class="ui-disclosure__row">{row}</summary>
            <div class="ui-disclosure__body">{children()}</div>
        </details>
    }
}
