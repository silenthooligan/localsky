use leptos::prelude::*;

use super::page::{FormDraft, SettingsPage};
use crate::components::settings_ui::SettingsLoadError;
use crate::components::ui::{ConfirmSheet, FormField, Panel, SkeletonRows};

fn days(value: &str) -> Result<u32, String> {
    value
        .trim()
        .parse::<u32>()
        .map_err(|_| "Enter a whole number of days, or 0 to keep forever.".to_string())
}

fn shortens(previous: u32, next: u32) -> bool {
    next > 0 && (previous == 0 || next < previous)
}

#[cfg(feature = "hydrate")]
fn limits(config: &serde_json::Value) -> Result<(u32, u32), String> {
    let section = &config["persistence"];
    let parse = |name: &str| {
        section[name]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| "History settings could not be read. Reload and try again.".to_string())
    };
    Ok((parse("retention_days")?, parse("runs_retention_days")?))
}

/// The two fields for a stored configuration.
#[cfg(feature = "hydrate")]
fn fields_of(config: &serde_json::Value) -> (String, String) {
    limits(config)
        .map(|(sensor, runs)| (sensor.to_string(), runs.to_string()))
        .unwrap_or_default()
}

#[cfg(feature = "hydrate")]
fn write_limits(
    config: &mut serde_json::Value,
    (sensor, runs): (String, String),
) -> Result<(), String> {
    config["persistence"]["retention_days"] = serde_json::json!(days(&sensor)?);
    config["persistence"]["runs_retention_days"] = serde_json::json!(days(&runs)?);
    Ok(())
}

#[component]
pub fn SettingsHistory() -> impl IntoView {
    let sensor_days = RwSignal::new(String::new());
    let run_days = RwSignal::new(String::new());
    let loaded = RwSignal::new(false);
    let load_error = RwSignal::new(None::<String>);
    let retry = RwSignal::new(0u32);
    let form = FormDraft::new(move || (sensor_days.get(), run_days.get()));
    let fill = move |(sensor, runs): (String, String)| {
        sensor_days.set(sensor);
        run_days.set(runs);
    };
    let confirm_open = RwSignal::new(false);
    let pending = RwSignal::new(None::<(u32, u32)>);

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let _ = retry.get();
        leptos::task::spawn_local(async move {
            let result = crate::components::config_client::get_config()
                .await
                .and_then(|v| limits(&v).map(|_| fields_of(&v)));
            match result {
                Ok(fields) => {
                    fill(fields.clone());
                    form.loaded(fields);
                    loaded.set(true);
                    load_error.set(None);
                }
                Err(e) => {
                    loaded.set(false);
                    load_error.set(Some(e));
                }
            }
        });
    });

    let do_save = Callback::new(move |()| {
        #[cfg(feature = "hydrate")]
        form.save(fill, fields_of, write_limits, |outcome| {
            outcome.save_confirmation()
        });
    });

    let on_save = Callback::new(move |()| {
        let both = |(sensor, runs): (String, String)| -> Result<(u32, u32), String> {
            Ok((days(&sensor)?, days(&runs)?))
        };
        let Some(Ok(previous)) = form.stored().map(both) else {
            return;
        };
        match both((sensor_days.get(), run_days.get())) {
            Ok(next) => {
                pending.set(Some(next));
                if shortens(previous.0, next.0) || shortens(previous.1, next.1) {
                    confirm_open.set(true);
                } else {
                    do_save.run(());
                }
            }
            Err(e) => form.fail(e),
        }
    });

    view! {
        <SettingsPage title="History retention" intro="How long LocalSky keeps your data.">
            <Show when=move || load_error.get().is_none()
                fallback=move || view! { <SettingsLoadError error=load_error retry=retry/> }>
                <Show when=move || loaded.get() fallback=|| view! { <SkeletonRows count=3/> }>
                    <Panel title="Keep history">
                        <p class="settings-note">"0 keeps everything. A shorter limit deletes the older records for good; only a backup brings them back."</p>
                        <FormField label="Sensor readings (days)" helptext="Temperature, rain, wind and the other raw readings.">
                            <input class="ui-input" type="number" min="0" max="4294967295" step="1" required
                                prop:value=move || sensor_days.get() on:input=move |ev| sensor_days.set(event_target_value(&ev))/>
                        </FormField>
                        <FormField label="Watering history (days)" helptext="Runs, skips and the reasons for them. Comparing years needs at least 365.">
                            <input class="ui-input" type="number" min="0" max="4294967295" step="1" required
                                prop:value=move || run_days.get() on:input=move |ev| run_days.set(event_target_value(&ev))/>
                        </FormField>
                        <a href="/api/v1/backup" download>"Download a backup"</a>
                    </Panel>
                </Show>
            </Show>
            <ConfirmSheet visible=confirm_open title="Shorten history retention?"
                body=Signal::derive(move || {
                    let Some((sensor, runs)) = pending.get() else { return String::new(); };
                    let describe = |v| if v == 0 { "forever".to_string() } else { format!("{v} days") };
                    format!("Keep sensor readings for {} and watering history for {}. Older records will be permanently deleted during cleanup. Download a backup first if you need them.", describe(sensor), describe(runs))
                }) confirm_label=Signal::derive(|| "Save shorter limits".to_string()) danger=true on_confirm=do_save/>
            {form.bar(on_save, fill)}
        </SettingsPage>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_shorter_finite_limits_need_confirmation() {
        assert!(shortens(0, 90));
        assert!(shortens(365, 90));
        assert!(!shortens(90, 365));
        assert!(!shortens(90, 0));
        assert!(!shortens(0, 0));
        for invalid in ["", "-1", "1.5", "4294967296", "NaN"] {
            assert!(days(invalid).is_err());
        }
        assert_eq!(days("0"), Ok(0));
    }
}
