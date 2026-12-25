// SettingsEngine. The dispatch-shaping engine knobs that are not skip
// thresholds: the scheduling-model selector (weekly | soil), the
// cycle-and-soak controls (soak length + cross-zone interleaving) and the
// seasonal water-budget dial. Split out of the Skip rules page (0.7.9) so
// that page holds only the skip-ladder thresholds.
// Reads + writes via /api/config; every knob here hot-reloads through the
// watering policy, so a save applies on the next evaluation, usually within a minute.

use leptos::prelude::*;

use super::page::{FormDraft, SettingsPage};
use crate::components::settings_ui::SettingsLoadError;
use crate::components::ui::{
    ConfirmSheet, FormField, Panel, SegmentedControl, SkeletonRows, Toggle,
};

/// The model-flip confirmation body: a plain summary of what changes at
/// the next evaluation, per direction. The switch to Soil also names
/// that the soil-vs-weekly comparison line retires, because the owner
/// who used it to decide loses it on opt-in. Pure so the copy is
/// pinned.
fn model_flip_summary(to_soil: bool) -> &'static str {
    if to_soil {
        "Every zone will water when its own deficit crosses its trigger, instead of on a fixed weekly split. Zones pinned in the zone editor keep their pin. The soil-vs-weekly comparison line retires."
    } else {
        "Every zone will water toward its weekly target, split across sessions. Zones pinned in the zone editor keep their pin. The soil-vs-weekly comparison line returns."
    }
}

#[component]
pub fn SettingsEngine() -> impl IntoView {
    // Seeded from the ENGINE's own defaults rather than from numbers
    // retyped here, so this page cannot show a starting value the engine
    // does not use. The live config loads over these a moment later.
    let seed = crate::config::schema::EngineParams::default();
    let soak_minutes = RwSignal::new(seed.soak_minutes);
    let interleave_cycles = RwSignal::new(seed.interleave_cycles);
    let seasonal_adjust_pct = RwSignal::new(seed.seasonal_adjust_pct);
    // engine.scheduling_model: "soil" (the shipped default since 0.9.0)
    // | "weekly" (the original allocator, for installs that pin it).
    let scheduling_model = RwSignal::new("soil".to_string());

    let loaded = RwSignal::new(false);
    // Initial-load state: Some(err) when the config GET failed. The editor body
    // is replaced by a Retry banner in that case; `load_retry` bumps to re-run
    // the load effect.
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);
    let load_retry = RwSignal::new(0u32);
    let form = FormDraft::new(move || EngineDraft {
        soak_minutes: soak_minutes.get().clamp(5, 120),
        interleave_cycles: interleave_cycles.get(),
        seasonal_adjust_pct: seasonal_adjust_pct.get(),
        scheduling_model: scheduling_model.get(),
    });
    // An unset config (absent key = follow the shipped default) must stay
    // unset across saves of unrelated knobs, or every install would stamp an
    // explicit model indistinguishable from a deliberate choice (the 0.7.9
    // GET-PUT round-trip lesson). So the field rides a save ONLY when the
    // operator changed it on this page.
    let model_changed = move || {
        form.stored()
            .is_some_and(|stored| stored.scheduling_model != scheduling_model.get_untracked())
    };
    let fill = move |d: EngineDraft| {
        soak_minutes.set(d.soak_minutes);
        interleave_cycles.set(d.interleave_cycles);
        seasonal_adjust_pct.set(d.seasonal_adjust_pct);
        scheduling_model.set(d.scheduling_model);
    };

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            let _ = load_retry.get();
            wasm_bindgen_futures::spawn_local(async move {
                match fetch_engine().await {
                    Ok(d) => {
                        fill(d);
                        form.loaded();
                        loaded.set(true);
                        load_error.set(None);
                    }
                    Err(e) => load_error.set(Some(e)),
                }
            });
        });
    }

    // The model-flip confirmation. Switching the scheduling model is the
    // largest behavior change this page can make, and it used to confirm
    // with the same generic toast as a soak-minutes tweak; the shared
    // ConfirmSheet now states plainly what changes at the next
    // evaluation before anything writes. An unchanged model saves
    // directly, exactly as before.
    let confirm_open = RwSignal::new(false);
    let do_save = Callback::new(move |()| {
        #[cfg(feature = "hydrate")]
        {
            let model_changed = model_changed();
            form.save(move |d| patch_engine(d, model_changed));
        }
    });
    let on_save = Callback::new(move |()| {
        if model_changed() {
            confirm_open.set(true);
        } else {
            do_save.run(());
        }
    });

    view! {
        <SettingsPage
            title="Engine"
            help="irrigation-engine"
            intro="How LocalSky sizes and times the watering it runs."
        >
            // A failed initial GET replaces the whole editor with a Retry banner
            // rather than a form pre-filled with compile-time defaults (a Save
            // from which would overwrite the live values).
            <Show
                when=move || load_error.get().is_none()
                fallback=move || view! { <SettingsLoadError error=load_error retry=load_retry/> }
            >

            <Panel title="Scheduling model".to_string()>
                <FormField
                    label="Model"
                    helptext="Soil waters a zone when it is dry enough. Weekly splits a fixed amount into sessions."
                >
                    <SegmentedControl
                        value=scheduling_model
                        options=vec![
                            ("soil".into(), "Soil".into()),
                            ("weekly".into(), "Weekly".into()),
                        ]
                        aria_label="Scheduling model".to_string()
                    />
                    <p class="form-effect">
                        {move || {
                            if scheduling_model.get() == "soil" {
                                "Every zone waters by its own soil deficit unless it pins the \
                                 weekly model."
                            } else {
                                "Every zone waters toward its weekly target unless it pins the \
                                 soil model."
                            }
                        }}
                    </p>
                </FormField>
            </Panel>

            <Panel title="Cycle and soak".to_string()>
                <p class="settings-note">
                    "When sprinklers put water down faster than the soil takes it in, the run is split into short cycles with pauses between them."
                </p>
                <FormField
                    label="Soak time (minutes)"
                    helptext="LocalSky times each pause from the soil. Raise this only if water still runs off."
                >
                    <div class="seasonal-dial">
                        <input
                            type="range"
                            class="ui-slider__input"
                            min="5"
                            max="120"
                            step="5"
                            prop:value=move || soak_minutes.get().to_string()
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                    soak_minutes.set(v.clamp(5, 120));
                                }
                            }
                        />
                        <span class="seasonal-dial__value">
                            {move || format!("{} min", soak_minutes.get())}
                        </span>
                    </div>
                </FormField>
                <Toggle
                    checked=interleave_cycles
                    label="Interleave cycles across zones".to_string()
                    helptext="Water other zones during a soak so the morning finishes sooner. Turn it off on a well.".to_string()
                />
            </Panel>

            // The seasonal trust dial (moved here from Skip rules; it is
            // a run-shaping control, not a skip threshold).
            <Panel title="Water budget".to_string()>
                <FormField
                    label="Seasonal adjustment"
                    helptext="More or less water for every zone at once, like the seasonal adjust on a controller."
                >
                    <div class="seasonal-dial">
                        <input
                            type="range"
                            class="ui-slider__input"
                            min="50"
                            max="150"
                            step="5"
                            prop:value=move || seasonal_adjust_pct.get().to_string()
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                    seasonal_adjust_pct.set(v);
                                }
                            }
                        />
                        <span class="seasonal-dial__value">
                            {move || format!("{}%", seasonal_adjust_pct.get())}
                        </span>
                    </div>
                    <p class="form-effect">
                        {move || {
                            let p = seasonal_adjust_pct.get();
                            if p == 100 {
                                "Every run waters the computed depth.".to_string()
                            } else if p < 100 {
                                format!("Every run waters {p}% of the computed depth (drier).")
                            } else {
                                format!("Every run waters {p}% of the computed depth (wetter).")
                            }
                        }}
                    </p>
                </FormField>
            </Panel>

            <ConfirmSheet
                visible=confirm_open
                title="Switch the scheduling model?"
                body=Signal::derive(move || {
                    model_flip_summary(scheduling_model.get() == "soil").to_string()
                })
                confirm_label=Signal::derive(move || {
                    if scheduling_model.get() == "soil" {
                        "Switch to Soil".to_string()
                    } else {
                        "Switch to Weekly".to_string()
                    }
                })
                on_confirm=do_save
            />
            </Show>

            <Show when=move || !loaded.get() && load_error.get().is_none()>
                <SkeletonRows count=2/>
            </Show>
            {form.bar(on_save, fill)}
        </SettingsPage>
    }
}

#[derive(Clone, PartialEq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
struct EngineDraft {
    /// Lives on `engine` (engine.soak_minutes).
    soak_minutes: u32,
    /// Lives on `engine`; default on, off for low-recovery supplies.
    interleave_cycles: bool,
    /// Lives on `engine`, beside the two above.
    seasonal_adjust_pct: u32,
    /// Lives on `engine`: "weekly" (default) | "soil". Written only when it
    /// changed; an absent key on disk means "follow the shipped default" and
    /// must survive unrelated saves.
    scheduling_model: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The model flip confirms with a plain statement of what changes at
    /// the next evaluation, and the switch to Soil names that the
    /// soil-vs-weekly comparison line retires (the owner who used it to
    /// decide loses it on opt-in); the switch back names its return.
    #[test]
    fn the_model_flip_summary_states_the_change_and_the_comparison_line() {
        let to_soil = model_flip_summary(true);
        assert!(
            to_soil.starts_with("Every zone will water when its own deficit"),
            "{to_soil}"
        );
        assert!(to_soil.contains("keep their pin"), "{to_soil}");
        assert!(to_soil.contains("comparison line retires"), "{to_soil}");
        let to_weekly = model_flip_summary(false);
        assert!(
            to_weekly.starts_with("Every zone will water toward its weekly target"),
            "{to_weekly}"
        );
        assert!(to_weekly.contains("comparison line returns"), "{to_weekly}");
    }
}

/// Load the engine knobs off the shared config document. The GET goes
/// through the shared client; only the engine-table parsing lives here.
#[cfg(feature = "hydrate")]
async fn fetch_engine() -> Result<EngineDraft, String> {
    let val = crate::components::config_client::get_config().await?;
    let engine = val.get("engine");
    Ok(EngineDraft {
        soak_minutes: engine
            .and_then(|e| e.get("soak_minutes"))
            .and_then(|v| v.as_u64())
            .map(|n| n as u32)
            .unwrap_or(30),
        // Absent = the shipped default (on).
        interleave_cycles: engine
            .and_then(|e| e.get("interleave_cycles"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        seasonal_adjust_pct: engine
            .and_then(|e| e.get("seasonal_adjust_pct"))
            .and_then(|v| v.as_u64())
            .map(|n| n as u32)
            .unwrap_or(100),
        // Absent = the shipped default (soil since 0.9.0).
        scheduling_model: engine
            .and_then(|e| e.get("scheduling_model"))
            .and_then(|v| v.as_str())
            .unwrap_or("soil")
            .to_string(),
    })
}

/// Read-merge-write of the engine knobs through the shared client. Every
/// knob here hot-reloads through the watering policy, so the PUT's
/// restart reasons are not surfaced: this page's save toast already says
/// "applies on the next evaluation".
#[cfg(feature = "hydrate")]
async fn patch_engine(d: EngineDraft, model_changed: bool) -> Result<&'static str, String> {
    let mut cfg = crate::components::config_client::get_config().await?;
    let engine = cfg
        .as_object_mut()
        .and_then(|c| c.get_mut("engine"))
        .ok_or_else(|| "config missing 'engine' table".to_string())?;
    let engine_obj = engine
        .as_object_mut()
        .ok_or_else(|| "engine is not a table".to_string())?;
    // Merge ONLY the three keys this page edits into the fetched engine
    // object (never replace it wholesale): skip_rules, restrictions, and any
    // key this page does not know about must survive a save (same round-trip
    // discipline as patch_skip_rules).
    engine_obj.insert("soak_minutes".into(), serde_json::json!(d.soak_minutes));
    engine_obj.insert(
        "interleave_cycles".into(),
        serde_json::json!(d.interleave_cycles),
    );
    engine_obj.insert(
        "seasonal_adjust_pct".into(),
        serde_json::json!(d.seasonal_adjust_pct),
    );
    // The scheduling model writes ONLY when the operator changed it on
    // this page: an untouched install keeps its absent key (follow the
    // shipped default) instead of getting the default stamped in as an
    // explicit choice on every unrelated save. A previously explicit
    // value round-trips through the fetched config untouched.
    if model_changed {
        engine_obj.insert(
            "scheduling_model".into(),
            serde_json::json!(d.scheduling_model),
        );
    }
    crate::components::config_client::put_config(&cfg)
        .await
        .map(|_| crate::voice::SAVED_LIVE)
}
