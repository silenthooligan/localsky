//! One change to the page, shown as a move from the old picture to the new.
//!
//! The browser takes a picture, runs the change, takes another and moves
//! between the two (same-document View Transitions). `style/_motion.scss`
//! says how each kind moves. A browser without them, a reader who asked for
//! less motion and a tab in the background get the change at once, so the
//! change itself never depends on any of this.

/// What kind of change it is. The style sheet has one rule set per name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Move {
    /// Other colors for the whole page, opening from the control in use.
    Theme,
    /// A row leaves a list or comes back to it.
    Rows,
}

impl Move {
    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    fn name(self) -> &'static str {
        match self {
            Move::Theme => "theme",
            Move::Rows => "rows",
        }
    }
}

/// The name a row keeps across a change of its list, as an inline style. Two
/// rows on one page never share it, or the browser gives up on the move.
pub fn row_style(list: &str, id: &str) -> String {
    let id: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("--row: {list}-{id}")
}

/// Run `change` once, moving from the page before it to the page after it.
pub fn with_move(kind: Move, change: impl FnOnce() + 'static) {
    #[cfg(feature = "hydrate")]
    {
        browser::run(kind, Box::new(change));
    }
    #[cfg(not(feature = "hydrate"))]
    {
        let _ = kind;
        change();
    }
}

#[cfg(feature = "hydrate")]
mod browser {
    use super::Move;
    use wasm_bindgen::{closure::Closure, JsCast, JsValue};

    const KIND: &str = "data-transition";

    /// The browser's own entry point, when it has one and motion is wanted.
    fn start(document: &web_sys::Document) -> Option<js_sys::Function> {
        let calm = web_sys::window()?
            .match_media("(prefers-reduced-motion: reduce)")
            .ok()
            .flatten()
            .is_some_and(|m| m.matches());
        let hidden = js_sys::Reflect::get(document, &"hidden".into())
            .is_ok_and(|v| v.as_bool() == Some(true));
        if calm || hidden {
            return None;
        }
        js_sys::Reflect::get(document, &"startViewTransition".into())
            .ok()?
            .dyn_into()
            .ok()
    }

    /// The middle of the control in use, for a change that opens from it.
    fn mark_origin(document: &web_sys::Document, root: &web_sys::Element) {
        let Some(style) = root.dyn_ref::<web_sys::HtmlElement>().map(|e| {
            js_sys::Reflect::get(e, &"style".into())
                .ok()
                .and_then(|s| s.dyn_into::<js_sys::Object>().ok())
        }) else {
            return;
        };
        let Some(style) = style else { return };
        let Some(rect) = document
            .active_element()
            .filter(|e| e.tag_name() != "BODY")
            .map(|e| e.get_bounding_client_rect())
        else {
            return;
        };
        let Ok(set) = js_sys::Reflect::get(&style, &"setProperty".into())
            .and_then(|f| f.dyn_into::<js_sys::Function>())
        else {
            return;
        };
        for (name, middle) in [
            ("--from-x", rect.left() + rect.width() / 2.0),
            ("--from-y", rect.top() + rect.height() / 2.0),
        ] {
            let _ = set.call2(&style, &name.into(), &format!("{middle}px").into());
        }
    }

    pub fn run(kind: Move, change: Box<dyn FnOnce()>) {
        let page = web_sys::window().and_then(|w| w.document());
        let ready = page.and_then(|d| Some((start(&d)?, d.document_element()?, d)));
        let Some((start, root, document)) = ready else {
            change();
            return;
        };
        if kind == Move::Theme {
            mark_origin(&document, &root);
        }
        let _ = root.set_attribute(KIND, kind.name());

        // The browser waits for this promise before it takes the second
        // picture; the views follow their signals on the next turn.
        let update = Closure::once_into_js(move || -> js_sys::Promise {
            change();
            wasm_bindgen_futures::future_to_promise(async {
                leptos::task::tick().await;
                Ok(JsValue::UNDEFINED)
            })
        });
        let done = move || {
            let _ = root.remove_attribute(KIND);
        };
        let Ok(transition) = start.call1(&document, &update) else {
            done();
            return;
        };
        let promise = |name: &str| {
            js_sys::Reflect::get(&transition, &name.into())
                .ok()
                .and_then(|p| p.dyn_into::<js_sys::Promise>().ok())
        };
        // A move the browser gives up on (a second one started, the tab went
        // away) still ran its change; it is not an error on the console.
        let moving = promise("ready");
        let finished = promise("finished");
        leptos::task::spawn_local(async move {
            if let Some(p) = moving {
                let _ = wasm_bindgen_futures::JsFuture::from(p).await;
            }
            if let Some(p) = finished {
                let _ = wasm_bindgen_futures::JsFuture::from(p).await;
            }
            done();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_runs_once_where_nothing_can_move() {
        let runs = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = runs.clone();
        with_move(Move::Rows, move || seen.set(seen.get() + 1));
        assert_eq!(runs.get(), 1);
    }

    #[test]
    fn a_row_name_is_one_css_word() {
        assert_eq!(
            row_style("rule", "skip rain_2;x"),
            "--row: rule-skip-rain-2-x"
        );
    }

    #[test]
    fn the_style_sheet_knows_every_kind() {
        let styles = include_str!("../../../style/_motion.scss");
        for kind in [Move::Theme, Move::Rows] {
            let rule = format!("html[data-transition=\"{}\"]", kind.name());
            assert!(styles.contains(&rule), "{rule} has no rule");
        }
    }
}
