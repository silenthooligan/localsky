// <StatTile/>, label + big number + unit: a reading being measured now, which
// changes while you look at it. A setting, a count, a plan or a total of a past
// period is a line of a name-and-value list instead (`Fact`). Pure render.

use leptos::prelude::*;

#[component]
pub fn StatTile(
    /// Eyebrow label (e.g. "HUMIDITY").
    #[prop(into)]
    label: String,
    /// The primary value already formatted (e.g. "72").
    #[prop(into, optional)]
    value: Signal<String>,
    /// Temperature uses the shared degree/scale anatomy and unit preference.
    #[prop(into, optional)]
    temperature_f: Option<Signal<f64>>,
    /// Trailing unit (e.g. "%", "°F", "mph"). Optional.
    #[prop(into, optional)]
    unit: Signal<String>,
    /// compact (name over number) | inline (side by side).
    #[prop(default = "compact")]
    layout: &'static str,
    #[prop(into, optional)] detail: String,
    #[prop(into, optional)] detail_class: String,
    #[prop(into, optional)] role: Option<&'static str>,
    /// Color of the detail line, where it carries a meaning. Dim without one.
    #[prop(into, optional)]
    accent: Option<String>,
) -> impl IntoView {
    let class = match layout {
        "inline" => "stat-tile stat-tile--inline",
        _ => "stat-tile",
    };
    let detail_class = format!("stat-tile__detail {detail_class}");
    view! {
        <div class=class role=role style=accent.map(|color| format!("--tile-accent:{color}"))>
            <span class="stat-tile__label">{label}</span>
            <div class="stat-tile__value-row">
                <span class="stat-tile__value">{match temperature_f {
                    Some(reading) => view! { <super::TemperatureValue value=reading/> }.into_any(),
                    None => view! { {move || value.get()} }.into_any(),
                }}</span>
                <Show when=move || temperature_f.is_none() && !unit.get().is_empty()><span class="stat-tile__unit">{move || unit.get()}</span></Show>
            </div>
            {(!detail.is_empty()).then(|| view! { <span class=detail_class>{detail}</span> })}
        </div>
    }
}
