// WelcomeStep. One question: weather and watering, or weather alone. The
// answer decides which steps follow (shell.rs).

use leptos::prelude::*;

use crate::components::setup::shell::{use_setup, SetupFooter};
use crate::components::ui::Icon;

#[component]
pub fn WelcomeStep() -> impl IntoView {
    let weather_only = use_setup().weather_only;
    let draft = RwSignal::new(serde_json::Value::Null);

    // The answer goes into the draft, and with it the license: it is a note,
    // not a gate, so reaching this step is the acceptance. The server refuses
    // to finish a setup without it. Nothing is written before the draft is
    // loaded, or the loaded `false` would win.
    // The demo keeps no draft.
    let demo = crate::install_facts::InstallFacts::current().demo;
    let store = move || {
        if demo {
            return;
        }
        let mut changed = false;
        draft.update(|d| {
            let Some(d) = d.as_object_mut() else {
                return;
            };
            for (key, value) in [
                ("license_accepted", true),
                ("weather_only", weather_only.get_untracked()),
            ] {
                if d.get(key).and_then(|v| v.as_bool()) != Some(value) {
                    d.insert(key.into(), value.into());
                    changed = true;
                }
            }
        });
        if !changed {
            return;
        }
        let candidate = draft.get_untracked();
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            let _ = crate::components::setup::draft::save(&candidate).await;
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = candidate;
    };

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            if let Some(d) = crate::components::setup::draft::fetch().await {
                draft.set(d);
                store();
            }
        });
    });

    let choice = move |without_watering: bool,
                       icon: &'static str,
                       title: &'static str,
                       says: &'static str| {
        view! {
            <label class="setup-way__card">
                <input
                    type="radio"
                    name="setup-way"
                    prop:checked=move || weather_only.get() == without_watering
                    on:change=move |_| {
                        weather_only.set(without_watering);
                        store();
                    }
                />
                <Icon name=icon size=22/>
                <strong>{title}</strong>
                <span>{says}</span>
            </label>
        }
    };

    view! {
        <div class="setup-step">
            <div class="setup-hero">
                <h2 class="setup-hero__title">"What should LocalSky do for you?"</h2>
                <p class="setup-hero__sub">
                    "Weather alone needs no hardware. You can add watering later."
                </p>
            </div>

            <div class="setup-way" role="radiogroup" aria-label="What should LocalSky do for you?">
                {choice(
                    false,
                    "droplet",
                    "Weather and watering",
                    "Your weather, and sprinklers that run when the yard needs it.",
                )}
                {choice(true, "weather", "Weather only", "The weather at your place.")}
            </div>

            <p class="setup-license">
                "Free and open source under Apache 2.0. No account or email signup required."
            </p>

            <SetupFooter step="welcome"/>
        </div>
    }
}
