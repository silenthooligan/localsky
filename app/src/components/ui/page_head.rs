// The head of a page: its name, the help mark, one sentence and the page's
// tools. The menu already says which part of the app is open. The name is the
// page's one `h1` and what the browser tab says, so the two cannot drift apart.

use leptos::prelude::*;
use leptos_meta::Title;

use crate::components::ui::HelpHint;

#[component]
pub fn PageHead(
    #[prop(into)] title: String,
    /// What the browser tab says, where that is more than the title.
    #[prop(into, optional)]
    tab: String,
    /// Help topic for the "?" beside the title.
    #[prop(into, optional)]
    help: String,
    /// What the page is for, in one sentence. Empty: none.
    #[prop(into, optional)]
    intro: Signal<String>,
    /// Another page is open inside this one and has the title.
    #[prop(into, optional)]
    behind: Signal<bool>,
    /// The page's tools, at the end of the title's line.
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    let name = title.clone();
    let tab = if tab.is_empty() { title } else { tab };
    view! {
        <Title text=tab/>
        <header class="page-head">
            <div class="page-head__text">
                <div class="page-head__title">
                    {move || if behind.get() {
                        view! { <p class="page-title">{name.clone()}</p> }.into_any()
                    } else {
                        view! { <h1 class="page-title">{name.clone()}</h1> }.into_any()
                    }}
                    // Beside the title, not in it: a title is read out whole.
                    {(!help.is_empty()).then(|| view! { <HelpHint topic=help/> })}
                </div>
                {move || {
                    let intro = intro.get();
                    (!intro.is_empty()).then(|| view! { <p class="page-head__intro">{intro}</p> })
                }}
            </div>
            {children.map(|tools| tools())}
        </header>
    }
}

/// What the browser tab says where it follows a value, such as a zone's name.
///
/// The framework asks for a title late: the page is drawn by then, and the
/// server may be on a thread that draws another page, where this one's values
/// are out of reach. So the server hands it finished words.
#[component]
pub fn LiveTab(#[prop(into)] tab: Signal<String>) -> impl IntoView {
    #[cfg(feature = "ssr")]
    let text = tab.get_untracked();
    #[cfg(not(feature = "ssr"))]
    let text = move || tab.get();
    view! { <Title text=text/> }
}

/// What the browser tab says: the page first, because a narrow tab cuts the
/// end off.
pub fn tab_title(page: String) -> String {
    if page.is_empty() {
        "LocalSky".to_string()
    } else {
        format!("{page} · LocalSky")
    }
}

#[cfg(test)]
mod tests {
    use super::tab_title;

    #[test]
    fn a_tab_says_the_page_first() {
        assert_eq!(
            tab_title("Radar · Settings".into()),
            "Radar · Settings · LocalSky"
        );
        assert_eq!(tab_title(String::new()), "LocalSky");
    }

    /// A title that follows a value goes through `LiveTab`.
    #[test]
    fn every_other_title_is_finished_words() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut titles = 0;
        for path in crate::engine::clock::rust_sources(&src) {
            if path.ends_with("ui/page_head.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            for title in source.split("<Title ").skip(1) {
                let text = title.split("text=").nth(1).unwrap_or_default();
                assert!(
                    text.starts_with('"') || text.starts_with("format!("),
                    "{}: use LiveTab",
                    path.display()
                );
                titles += 1;
            }
        }
        assert!(titles > 5, "the walk found the titles ({titles})");
    }
}
