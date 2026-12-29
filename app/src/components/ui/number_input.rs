// <NumberInput/> a number typed by hand. It is stored in one unit and read and
// typed in the viewer's, and what a person is typing is left alone: written
// back in a fixed form at every key, "0.75" could not be typed at all.

use leptos::prelude::*;

use crate::components::units_fmt::{use_unit_prefs, Dimension, UnitPrefs};

/// A stored number as the field shows it, without zeros nobody typed. It has at
/// least one decimal: a limit of 12.5 mph is not 12.
pub fn number_text(stored: Option<f64>, dim: Option<Dimension>, p: UnitPrefs) -> String {
    let Some(stored) = stored else {
        return String::new();
    };
    let text = match dim {
        Some(dim) => format!("{:.*}", dim.precision(p).max(1), dim.to_display(stored, p)),
        None => format!("{stored:.2}"),
    };
    match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => text,
    }
}

/// A stored text ("" for none) as the number it says, and back.
pub fn text_number(text: RwSignal<String>) -> (Signal<Option<f64>>, Callback<Option<f64>>) {
    (
        Signal::derive(move || text.with(|t| t.trim().parse().ok())),
        Callback::new(move |v: Option<f64>| {
            text.set(number_text(v, None, crate::components::units_fmt::IMPERIAL))
        }),
    )
}

#[component]
pub fn NumberInput(
    /// The stored number, none for an empty field.
    #[prop(into)]
    value: Signal<Option<f64>>,
    /// Takes what was typed, in the stored unit.
    on_input: Callback<Option<f64>>,
    /// What is measured. Without it the number is shown as it is stored.
    #[prop(optional)]
    dim: Option<Dimension>,
    /// The bounds and the step of the arrows, in the stored unit.
    #[prop(optional)]
    min: Option<f64>,
    #[prop(optional)] max: Option<f64>,
    #[prop(optional)] step: Option<f64>,
    /// What an empty field stands for ("Automatic: 1.02").
    #[prop(into, optional)]
    placeholder: Signal<String>,
    /// The accessible name, where no `FormField` names the control.
    #[prop(into, optional)]
    name: String,
) -> impl IntoView {
    let prefs = use_unit_prefs();
    // What was typed, the stored number it gave and the units it was typed in.
    // It stands until one of the two changes from elsewhere.
    let typed: RwSignal<Option<(String, Option<f64>, UnitPrefs)>> = RwSignal::new(None);
    let text = move || {
        let (stored, p) = (value.get(), prefs.get());
        typed.with(|typed| match typed {
            Some((text, gave, units)) if *gave == stored && *units == p => text.clone(),
            _ => number_text(stored, dim, p),
        })
    };
    let bound =
        move |limit: Option<f64>| move || limit.map(|v| number_text(Some(v), dim, prefs.get()));
    view! {
        <input
            type="number"
            inputmode="decimal"
            class="ui-input"
            aria-label=(!name.is_empty()).then_some(name)
            min=bound(min)
            max=bound(max)
            step=move || match step {
                Some(_) => bound(step)().unwrap_or_default(),
                None => "any".to_string(),
            }
            placeholder=move || placeholder.get()
            prop:value=text
            on:input=move |ev| {
                let text = event_target_value(&ev);
                let p = prefs.get_untracked();
                let number = text.trim().parse::<f64>().ok();
                // Halfway through a number ("0.") the browser gives no text.
                // The field and what is stored wait for the rest.
                if number.is_none() && unfinished(&ev) {
                    return;
                }
                on_input.run(number.map(|v| dim.map_or(v, |dim| dim.to_stored(v, p))));
                typed.set(Some((text, value.get_untracked(), p)));
            }
        />
    }
}

/// The browser has something in the field that is no number yet.
#[cfg(feature = "hydrate")]
fn unfinished(ev: &leptos::ev::Event) -> bool {
    event_target::<web_sys::HtmlInputElement>(ev)
        .validity()
        .bad_input()
}

#[cfg(not(feature = "hydrate"))]
fn unfinished(_: &leptos::ev::Event) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::units_fmt::{IMPERIAL, METRIC};

    #[test]
    fn a_number_is_shown_in_the_viewers_unit() {
        let depth = Some(Dimension::Depth);
        assert_eq!(number_text(Some(0.75), depth, IMPERIAL), "0.75");
        assert_eq!(number_text(Some(1.0), depth, IMPERIAL), "1");
        // 19 millimeters, as somebody typed them, and a limit with a half.
        assert_eq!(number_text(Some(19.0 / 25.4), depth, METRIC), "19");
        let wind = Some(Dimension::Wind);
        assert_eq!(number_text(Some(12.5), wind, IMPERIAL), "12.5");
        assert_eq!(number_text(Some(12.0), wind, IMPERIAL), "12");
        // The rate of a sprinkler is stored in millimeters, an area in square feet.
        let rate = Some(Dimension::SprinklerRate);
        assert_eq!(number_text(Some(12.7), rate, IMPERIAL), "0.5");
        assert_eq!(number_text(Some(12.7), rate, METRIC), "12.7");
        let area = Some(Dimension::Area);
        assert_eq!(number_text(Some(1000.0), area, IMPERIAL), "1000");
        assert_eq!(number_text(Some(1000.0), area, METRIC), "92.9");
        assert_eq!(number_text(Some(60.0), None, IMPERIAL), "60");
        assert_eq!(number_text(None, depth, METRIC), "");
    }
}
