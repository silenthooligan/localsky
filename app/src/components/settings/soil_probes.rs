// The soil probes of a zone, in the zone's form: which ones count, how several
// make one reading, and how old a reading may be.

use crate::components::ui::{fixed, Button, Choice, FormField, FormRow, Opt, Switch};
use crate::config::{SoilAggregation, SoilProbeConfig};
use leptos::prelude::*;

/// How long a reading counts, in seconds.
const AGES: &[(u64, &str)] = &[
    (900, "15 minutes"),
    (1_800, "30 minutes"),
    (3_600, "1 hour"),
    (10_800, "3 hours"),
    (21_600, "6 hours"),
    (43_200, "12 hours"),
    (86_400, "1 day"),
    (172_800, "2 days"),
    (604_800, "1 week"),
];

/// The ages to choose from, with the stored one in its place if it is another.
fn ages(stored: u64) -> Vec<Opt> {
    let mut all: Vec<(u64, String)> = AGES.iter().map(|(s, l)| (*s, l.to_string())).collect();
    if !all.iter().any(|(s, _)| *s == stored) {
        let label = match stored % 60 {
            0 => format!("{} minutes", stored / 60),
            _ => format!("{stored} seconds"),
        };
        all.push((stored, label));
        all.sort_by_key(|(s, _)| *s);
    }
    all.into_iter()
        .map(|(s, l)| Opt::new(s.to_string(), l))
        .collect()
}

fn aggregation_key(how: SoilAggregation) -> &'static str {
    match how {
        SoilAggregation::Median => "median",
        SoilAggregation::Average => "average",
        SoilAggregation::Minimum => "minimum",
    }
}

/// One probe: does it count, and for how long one of its readings does.
#[component]
fn Probe(
    id: String,
    probes: RwSignal<Vec<SoilProbeConfig>>,
    name: Signal<String>,
) -> impl IntoView {
    let id = StoredValue::new(id);
    let row = Memo::new(move |_| {
        probes.with(|rows| {
            rows.iter()
                .find(|p| id.with_value(|id| p.sensor_id == *id))
                .cloned()
        })
    });
    let change = move |change: &dyn Fn(&mut SoilProbeConfig)| {
        probes.update(|rows| {
            if let Some(p) = rows
                .iter_mut()
                .find(|p| id.with_value(|id| p.sensor_id == *id))
            {
                change(p);
            }
        })
    };
    let counts = Signal::derive(move || row.get().is_some_and(|p| !p.excluded_from_decisions));
    let stored_age = Memo::new(move |_| row.get().map_or(86_400, |p| p.stale_after_s));
    let age = RwSignal::new(stored_age.get_untracked().to_string());
    Effect::new(move |_| age.set(stored_age.get().to_string()));
    view! {
        <FormRow
            name=name
            on_remove=Callback::new(move |_| {
                probes.update(|rows| rows.retain(|p| id.with_value(|id| p.sensor_id != *id)))
            })
        >
            <FormField label="A reading counts for">
                <Choice
                    value=age
                    options=Signal::derive(move || ages(stored_age.get()))
                    on_change=Callback::new(move |picked: String| {
                        if let Ok(seconds) = picked.parse::<u64>() {
                            change(&|p| p.stale_after_s = seconds);
                        }
                    })
                />
            </FormField>
            <FormField label="Counts for this zone">
                <Switch
                    on=counts
                    on_press=Callback::new(move |_| {
                        let off = counts.get_untracked();
                        change(&|p| p.excluded_from_decisions = off);
                    })
                />
            </FormField>
        </FormRow>
    }
}

#[component]
pub fn SoilProbeEditor(
    probes: RwSignal<Vec<SoilProbeConfig>>,
    aggregation: RwSignal<SoilAggregation>,
    options: RwSignal<Vec<(String, String, Option<f64>, String)>>,
) -> impl IntoView {
    let typed_id = RwSignal::new(String::new());
    let add = move |id: String| {
        let id = id.trim();
        if !id.is_empty() {
            probes.update(|rows| {
                if !rows.iter().any(|p| p.sensor_id == id) {
                    rows.push(SoilProbeConfig::new(id));
                }
            });
        }
    };
    let count = Memo::new(move |_| probes.with(Vec::len));
    let several = move || count.get() > 1;
    let together = RwSignal::new(aggregation_key(aggregation.get_untracked()).to_string());
    Effect::new(move |_| together.set(aggregation_key(aggregation.get()).to_string()));

    // A probe goes in as soon as it is picked, and the list is back at its
    // first line for the next one.
    let picked = RwSignal::new(String::new());
    let left = Signal::derive(move || {
        let taken =
            probes.with(|rows| rows.iter().map(|p| p.sensor_id.clone()).collect::<Vec<_>>());
        let mut all = vec![Opt::new("", "Choose a probe")];
        all.extend(options.with(|options| {
            options
                .iter()
                .filter(|(id, ..)| !taken.contains(id))
                .map(|(id, label, ..)| Opt::new(id.clone(), label.clone()))
                .collect::<Vec<_>>()
        }));
        all
    });

    view! {
        <p class="form-part__intro">
            {move || match count.get() {
                0 => "Without a probe the zone waters by its water balance.",
                _ => "While none of the probes has a reading that counts, the zone is not watered.",
            }}
        </p>
        <For
            each=move || probes.with(|rows| rows.iter().map(|p| p.sensor_id.clone()).collect::<Vec<_>>())
            key=|id| id.clone()
            let:id
        >
            {
                // The probe's readable name: its line in the list, else the
                // topic or entity its channel id stands for. Never the bare
                // id, which a screen reader would spell out.
                let label_id = id.clone();
                let name = Signal::derive(move || {
                    options
                        .with(|all| all.iter().find(|(key, ..)| *key == label_id).map(|(_, label, ..)| label.clone()))
                        .or_else(|| {
                            let (_, key) = label_id.strip_prefix("source:")?.split_once(':')?;
                            crate::config::soil::probe_label(key)
                        })
                        .unwrap_or_else(|| label_id.clone())
                });
                view! { <Probe id=id probes=probes name=name/> }
            }
        </For>
        <Show when=several>
            <FormField label="Several probes count as" helptext="The middle one is not misled by a single odd reading.">
                <Choice
                    value=together
                    options=fixed(&[
                        ("median", "The one in the middle"),
                        ("average", "Their average"),
                        ("minimum", "The driest one"),
                    ])
                    on_change=Callback::new(move |picked: String| aggregation.set(match picked.as_str() {
                        "average" => SoilAggregation::Average,
                        "minimum" => SoilAggregation::Minimum,
                        _ => SoilAggregation::Median,
                    }))
                />
            </FormField>
        </Show>
        <FormField label="Add a probe">
            <Choice
                value=picked
                options=left
                on_change=Callback::new(move |id: String| {
                    add(id);
                    picked.set(String::new());
                })
            />
        </FormField>
        // For a probe the list does not have, such as one in a Home Assistant
        // that cannot be reached right now.
        <div class="nerd-only">
            <FormField label="Add a probe by its ID">
                <span class="station-by-hand">
                    <input
                        type="text"
                        class="ui-input"
                        placeholder="ha:sensor.soil_moisture"
                        prop:value=move || typed_id.get()
                        on:input=move |ev| typed_id.set(event_target_value(&ev))
                    />
                    <Button
                        variant="secondary"
                        on_click=Callback::new(move |_| {
                            add(typed_id.get());
                            typed_id.set(String::new());
                        })
                    >
                        "Add"
                    </Button>
                </span>
            </FormField>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_age_is_always_in_the_list() {
        let labels =
            |stored| -> Vec<String> { ages(stored).into_iter().map(|o| o.label).collect() };
        assert_eq!(labels(86_400).len(), AGES.len());
        let odd = labels(1_200);
        assert_eq!(odd[1], "20 minutes");
        assert_eq!(odd.len(), AGES.len() + 1);
        assert!(labels(95).contains(&"95 seconds".to_string()));
    }
}
