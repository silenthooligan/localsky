// SettingsSchedules. Operator surface for `Config.manual_schedules`.
//
// The scheduler tick lives in src/scheduler/manual.rs; this page just
// builds the list. Save round-trips through GET/PUT /api/config, which swaps
// the schedule set into the dispatcher's live handle (W1.5 ArcSwap); the
// dispatcher loads that handle at the top of every tick and is spawned
// unconditionally at boot, so an added (including the FIRST) or edited
// schedule takes effect on the next tick without a container restart.
//
// Mirrors the editing-state pattern from settings/zones.rs +
// settings/restrictions.rs: `editing_id: Option<String>` switches the
// form panel between Add and Edit, the Save button label flips, and on
// submit the matching entry in the Vec is replaced in-place.
//
// This page also owns the UI half of the per-schedule weather waiver
// (`ignore_weather_safety`): the switch that arms it, the ConfirmSheet
// that gates arming it, and the danger badge that keeps an armed
// schedule visible in the list without opening its editor. The other
// half, letting a waived schedule dispatch past the freeze, wind,
// rain-now and live-data holds, is the scheduler's
// (src/scheduler/manual.rs); this file only states the choice and shows
// it. A schedule the scheduler does not understand simply stays gated.

use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;

use super::page::SettingsPage;
use super::zones::{zone_name, zone_options};
use crate::components::config_rows::{new_row_id, row_name, sanitize_name, ConfigRows};
use crate::components::settings_ui::{BadgeTone, SettingsBadge, SettingsCard, SettingsKv};
use crate::components::ui::{
    day_short, fixed, row_style, Button, Choice, ConfirmSheet, Days, FormActions, FormField,
    NumberInput, Panel, Sheet, SheetVariant, SkeletonRows, Toggle,
};
use crate::timefmt::{hhmm_minute, minute_hhmm, minute_label};

/// Where the schedules are in the configuration.
const LIST: &str = "/manual_schedules";

/// Config key for the per-schedule weather waiver. Named once so the
/// switch that writes it and the list badge that reads it cannot drift
/// apart, and so a rename is one edit.
const WAIVER_KEY: &str = "ignore_weather_safety";

/// What LocalSky's own plan does for the zone on the days of a schedule.
const MODES: &[(&str, &str)] = &[
    ("override", "Off for this zone"),
    ("floor", "Adds what is still missing"),
];

/// The badge an armed schedule wears in the list.
const WAIVER_BADGE: &str = "Ignores weather";

/// Is this saved schedule armed to water through the weather holds?
///
/// Only a literal `true` counts. A missing key (every schedule written
/// before the waiver existed), a null, a string, a number: all read as
/// OFF. A config shape this page cannot make sense of must never be the
/// reason a valve opens into a freeze, so every ambiguity fails toward
/// NOT watering.
fn schedule_waives_weather(schedule: &serde_json::Value) -> bool {
    schedule
        .get(WAIVER_KEY)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// The list marker for an armed schedule: `Some(label)` when the waiver
/// is on, `None` otherwise. The marker is the whole point of the badge.
/// Someone scanning this list six months from now has to see which
/// schedule ignores a freeze without opening each editor.
fn waiver_badge_label(schedule: &serde_json::Value) -> Option<&'static str> {
    if schedule_waives_weather(schedule) {
        Some(WAIVER_BADGE)
    } else {
        None
    }
}

/// Does moving the waiver switch from `current` to `requested` need
/// the confirmation sheet?
///
/// Only arming it does. Turning it back off makes the schedule safer,
/// and a confirmation in front of the safer choice is just practice at
/// clicking through confirmations.
fn waiver_needs_confirm(current: bool, requested: bool) -> bool {
    requested && !current
}

/// Write the waiver onto a schedule entry about to be saved. Always
/// writes the key, armed or not, so a saved schedule states its weather
/// stance outright instead of leaving it to be inferred from an absent
/// key.
fn stamp_waiver(entry: &mut serde_json::Value, waived: bool) {
    entry[WAIVER_KEY] = serde_json::Value::Bool(waived);
}

/// The "Weather" details row for a schedule card.
fn waiver_effect_line(waived: bool) -> &'static str {
    if waived {
        "Waters even in a freeze, wind or rain, and without live weather"
    } else {
        "A freeze, wind, rain or missing weather data can stop it"
    }
}

#[component]
pub fn SettingsSchedules() -> impl IntoView {
    let rows = ConfigRows::new(None);
    let config_json = rows.config;

    let add_open = RwSignal::new(false);
    let editing_id: RwSignal<Option<String>> = RwSignal::new(None);
    let new_id = RwSignal::new(String::new());
    let new_name = RwSignal::new(String::new());
    let new_zone = RwSignal::new(String::new());
    let new_enabled = RwSignal::new(true);
    let new_weekdays: RwSignal<Vec<u8>> = RwSignal::new(Vec::new());
    let new_start_hour = RwSignal::new(5u32);
    let new_start_minute = RwSignal::new(0u32);
    let new_duration = RwSignal::new(30u32);
    let new_mode = RwSignal::new("override".to_string());
    // The weather waiver starts OFF on every draft. Arming it is always
    // a deliberate act taken inside the editor, never a default and
    // never inherited from the schedule edited before this one.
    let new_ignore_weather = RwSignal::new(false);
    // A waiver must never survive a drawer the operator walked away from.
    // The "+ Add schedule" toggle resets the draft, but the drawer's own
    // three exits (its X, Escape, the scrim) do not, so an armed checkbox
    // that was confirmed and then abandoned came back armed on the next
    // Add. Disarm on the closing edge, whichever exit produced it. An
    // edit rehydrates the real value when it opens, so this cannot erase
    // a saved waiver.
    //
    // In the component body, NOT inside view!: an Effect written as a
    // bare block there renders as a node on one side of hydration and
    // panics the renderer.
    Effect::new(move |was_open: Option<bool>| {
        let open = add_open.get();
        if was_open == Some(true) && !open {
            new_ignore_weather.set(false);
        }
        open
    });

    rows.load(move |cfg| {
        // The form starts on the first zone, and keeps the one that was picked.
        if new_zone.with_untracked(String::is_empty) {
            if let Some(slug) = cfg
                .get("zones")
                .and_then(|z| z.as_object())
                .and_then(|m| m.keys().next())
            {
                new_zone.set(slug.clone());
            }
        }
    });

    let schedules_view = move || {
        let cfg = config_json.get();
        if cfg.is_null() {
            // Not here yet, or refused: the line under the list says why.
            return rows
                .result_msg
                .with(String::is_empty)
                .then(|| view! { <li><SkeletonRows count=2/></li> })
                .into_any();
        }
        let arr = cfg
            .get("manual_schedules")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if arr.is_empty() {
            return view! {
                <li class="empty-note">
                    "No schedules yet. LocalSky waters on the mornings a zone needs it. Add a schedule for a zone that runs at a fixed time instead."
                </li>
            }
            .into_any();
        }
        let items = arr
            .into_iter()
            .filter_map(|s| {
                let id = s.get("id").and_then(|v| v.as_str())?.to_string();
                Some(view! {
                    <ScheduleCard
                        id=id
                        schedule=s
                        new_id=new_id
                        new_name=new_name
                        new_zone=new_zone
                        new_enabled=new_enabled
                        new_weekdays=new_weekdays
                        new_start_hour=new_start_hour
                        new_start_minute=new_start_minute
                        new_duration=new_duration
                        new_mode=new_mode
                        new_ignore_weather=new_ignore_weather
                        editing_id=editing_id
                        add_open=add_open
                        rows=rows
                    />
                })
            })
            .collect_view();
        view! { <>{items}</> }.into_any()
    };

    view! {
        <SettingsPage
            title="Manual schedules"
            help="schedules"
            intro="Runs at a fixed day and time, beside the watering LocalSky plans itself."
        >
            <Panel title="Your schedules" badge=view! {
                <Button variant=Signal::derive(move || if add_open.get() { "secondary" } else { "primary" }.to_string()) size="sm" on_click=Callback::new(move |_| {
                    // An edit that was dismissed leaves what it held behind.
                    if editing_id.get_untracked().is_some() {
                        reset_schedule_draft(
                            editing_id,
                            new_id,
                            new_name,
                            new_weekdays,
                            new_duration,
                            new_start_hour,
                            new_start_minute,
                            new_mode,
                            new_ignore_weather,
                        );
                    }
                    add_open.set(true);
                })>
                    "+ Add schedule"
                </Button>
            }.into_any()>
                <ul class="settings-card-list">{schedules_view}</ul>
            </Panel>

            <Sheet
                open=add_open
                title=Signal::derive(move || match editing_id.get() {
                    Some(id) => format!("Edit {}", config_json.with(|cfg| schedule_name(cfg, &id))),
                    None => "Add a schedule".to_string(),
                })
                variant=SheetVariant::Drawer
            >
                <ScheduleForm
                    config_json=config_json
                    new_id=new_id
                    new_name=new_name
                    new_zone=new_zone
                    new_enabled=new_enabled
                    new_weekdays=new_weekdays
                    new_start_hour=new_start_hour
                    new_start_minute=new_start_minute
                    new_duration=new_duration
                    new_mode=new_mode
                    new_ignore_weather=new_ignore_weather
                    editing_id=editing_id
                    add_open=add_open
                    rows=rows
                />
            </Sheet>

            {rows.result()}
        </SettingsPage>
    }
}

/// What people call the schedule with this id.
fn schedule_name(cfg: &serde_json::Value, id: &str) -> String {
    cfg.pointer(LIST)
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .find(|row| row.get("id").and_then(|v| v.as_str()) == Some(id))
        .map_or_else(|| id.to_string(), |row| sanitize_name(row_name(row)))
}

/// Add/edit form for a single manual schedule, extracted out of the page
/// component so the page is a thin shell (header + list + save bar) and
/// this whole view tree compiles inside its own
/// monomorphization boundary instead of nesting into the page. Owns the
/// "add to in-memory config" handler and the zone-picker options derived
/// from config_json; the page still owns the load (Effect) and the
/// persist (Save all changes -> PUT).
#[component]
fn ScheduleForm(
    config_json: RwSignal<serde_json::Value>,
    new_id: RwSignal<String>,
    new_name: RwSignal<String>,
    new_zone: RwSignal<String>,
    new_enabled: RwSignal<bool>,
    new_weekdays: RwSignal<Vec<u8>>,
    new_start_hour: RwSignal<u32>,
    new_start_minute: RwSignal<u32>,
    new_duration: RwSignal<u32>,
    new_mode: RwSignal<String>,
    new_ignore_weather: RwSignal<bool>,
    editing_id: RwSignal<Option<String>>,
    add_open: RwSignal<bool>,
    rows: ConfigRows,
) -> impl IntoView {
    // Why it cannot be saved as it is. It is gone when the drawer closes.
    let why = RwSignal::new(String::new());
    Effect::new(move |_| {
        if !add_open.get() {
            why.set(String::new());
        }
    });
    // What a schedule without a name of its own is called.
    let automatic_name = move || {
        let zone = config_json.with(|cfg| zone_name(cfg, &new_zone.get()));
        let start = minute_hhmm(new_start_hour.get() * 60 + new_start_minute.get());
        format!("{zone} {start}").trim().to_string()
    };

    // The waiver's confirmation, on the shared ConfirmSheet idiom: the
    // sheet is always mounted at the bottom of this form and its
    // visibility is owned here. The switch only opens it; `arm_waiver`
    // is the single thing that turns the draft flag on, and it runs from
    // the sheet's Confirm.
    let waiver_confirm = RwSignal::new(false);
    let arm_waiver = Callback::new(move |()| new_ignore_weather.set(true));

    let on_add = move |_| {
        let refuse = |reason: &str| why.set(reason.to_string());
        if new_zone.get().is_empty() {
            return refuse("Choose a zone. With none in the list, add one under Settings, Zones.");
        }
        if new_weekdays.get().is_empty() {
            return refuse("Choose at least one day.");
        }
        if new_duration.get() == 0 {
            return refuse("Enter how many minutes it runs.");
        }
        let name = match new_name.get().trim() {
            "" => automatic_name(),
            name => name.to_string(),
        };
        // The id is made from the name once, and stays when the name changes:
        // the runs in History are stored under it.
        let id = match editing_id.get() {
            Some(id) => id,
            None => config_json.with(|cfg| new_row_id(cfg, LIST, &name, "schedule")),
        };
        let mut entry = serde_json::json!({
            "id": id,
            "name": name,
            "zone_slug": new_zone.get(),
            "enabled": new_enabled.get(),
            "weekdays": new_weekdays.get(),
            "start_hour": new_start_hour.get(),
            "start_minute": new_start_minute.get(),
            "duration_minutes": new_duration.get(),
            "mode": new_mode.get(),
        });
        // Written on every save, armed or not: an edit that clears the
        // box has to persist as a stated "no", not as a missing key.
        stamp_waiver(&mut entry, new_ignore_weather.get());

        let was_edit = editing_id.get().is_some();
        config_json.update(|cfg| {
            let arr = cfg.as_object_mut().and_then(|o| {
                o.entry("manual_schedules")
                    .or_insert(serde_json::json!([]))
                    .as_array_mut()
            });
            if let Some(arr) = arr {
                if was_edit {
                    let target = editing_id.get().unwrap_or_default();
                    if let Some(idx) = arr
                        .iter()
                        .position(|s| s.get("id").and_then(|v| v.as_str()) == Some(target.as_str()))
                    {
                        arr[idx] = entry;
                    } else {
                        arr.push(entry);
                    }
                } else {
                    arr.push(entry);
                }
            }
        });

        reset_schedule_draft(
            editing_id,
            new_id,
            new_name,
            new_weekdays,
            new_duration,
            new_start_hour,
            new_start_minute,
            new_mode,
            new_ignore_weather,
        );
        add_open.set(false);
        // Commit immediately instead of staging for a separate "Save".
        rows.save();
    };

    let on_cancel = move |_| {
        reset_schedule_draft(
            editing_id,
            new_id,
            new_name,
            new_weekdays,
            new_duration,
            new_start_hour,
            new_start_minute,
            new_mode,
            new_ignore_weather,
        );
        add_open.set(false);
    };

    view! {
        <div id="schedule-form-panel">
            <FormField label="Name">
                <input
                    type="text"
                    class="ui-input"
                    placeholder=automatic_name
                    prop:value=move || new_name.get()
                    on:input=move |ev| new_name.set(event_target_value(&ev))
                />
            </FormField>

            <FormField label="Zone">
                <Choice
                    value=new_zone
                    options=Signal::derive(move || config_json.with(zone_options))
                />
            </FormField>

            <FormField label="Days">
                <Days value=new_weekdays name="Days"/>
            </FormField>

            <div class="u-grid-two">
                <FormField label="Starts at">
                    <input
                        type="time"
                        class="ui-input"
                        prop:value=move || minute_hhmm(new_start_hour.get() * 60 + new_start_minute.get())
                        on:input=move |ev| {
                            // Half a time gives nothing; what is stored waits
                            // for the rest.
                            if let Some(minute) = hhmm_minute(&event_target_value(&ev)) {
                                new_start_hour.set(minute / 60);
                                new_start_minute.set(minute % 60);
                            }
                        }
                    />
                </FormField>
                <FormField label="Runs for (minutes)">
                    <NumberInput
                        value=Signal::derive(move || Some(f64::from(new_duration.get())).filter(|v| *v > 0.0))
                        on_input=Callback::new(move |v: Option<f64>| {
                            new_duration.set(v.map_or(0, |v| v.round().max(0.0) as u32))
                        })
                        min=1.0
                        step=1.0
                    />
                </FormField>
            </div>
            <p class="form-effect">"A watering restriction can still stop a run or cut it short."</p>

            <FormField label="LocalSky\u{2019}s own watering on these days">
                <Choice value=new_mode options=fixed(MODES)/>
            </FormField>

            <Toggle
                checked=new_enabled
                label="Switched on"
                helptext="Off keeps it in the list without running it."
            />

            // The weather waiver. The only control on this page that can open a
            // valve into a freeze, so the only one with a question in front of
            // it: the switch asks, the sheet decides. Turning it off makes the
            // schedule safer and is never worth an interruption.
            <Toggle
                checked=new_ignore_weather
                label="Water even in freezing or windy weather"
                helptext="Weather normally stops a schedule. Only for one that must run regardless."
                on_press=Callback::new(move |()| {
                    let on = new_ignore_weather.get_untracked();
                    if waiver_needs_confirm(on, !on) {
                        waiver_confirm.set(true);
                    } else {
                        new_ignore_weather.set(!on);
                    }
                })
            />

            <FormActions why=why>
                <Button
                    variant="secondary"
                    on_click=Callback::new(on_cancel)
                >
                    "Cancel"
                </Button>
                <Button
                    variant="primary"
                    on_click=Callback::new(on_add)
                >
                    {move || if editing_id.get().is_some() {
                        "Save schedule changes"
                    } else {
                        "Add schedule"
                    }}
                </Button>
            </FormActions>

            // Arming the waiver is a two-step. Cancel leaves the draft
            // (and the switch) off; only Confirm arms it. Clearing the
            // waiver never opens this sheet.
            <ConfirmSheet
                visible=waiver_confirm
                title="Water even in freezing or windy weather?"
                body=Signal::derive(|| {
                    "Watering in a freeze can damage plants and burst pipes. \
                     While this is on, this schedule fires anyway: in a freeze \
                     or on frozen ground, in high wind, in rain, and when live \
                     weather data is missing."
                        .to_string()
                })
                confirm_label=Signal::derive(|| "Yes, water anyway".to_string())
                danger=true
                on_confirm=arm_waiver
            />
        </div>
    }
}

/// Reset the schedule draft signals back to a blank "new schedule"
/// state. Shared by the page's Cancel toggle and the form's post-add
/// cleanup so the two stay in sync. Leaves `new_zone` and `new_enabled`
/// untouched, matching the original inline reset behavior.
///
/// The weather waiver IS cleared here, unlike those two. A draft that
/// kept the last edited schedule's waiver would arm the next schedule to
/// water through a freeze without anyone having chosen that, which is
/// the one mistake the confirmation exists to make impossible.
fn reset_schedule_draft(
    editing_id: RwSignal<Option<String>>,
    new_id: RwSignal<String>,
    new_name: RwSignal<String>,
    new_weekdays: RwSignal<Vec<u8>>,
    new_duration: RwSignal<u32>,
    new_start_hour: RwSignal<u32>,
    new_start_minute: RwSignal<u32>,
    new_mode: RwSignal<String>,
    new_ignore_weather: RwSignal<bool>,
) {
    editing_id.set(None);
    new_id.set(String::new());
    new_name.set(String::new());
    new_weekdays.set(Vec::new());
    new_duration.set(30);
    new_start_hour.set(5);
    new_start_minute.set(0);
    new_mode.set("override".to_string());
    new_ignore_weather.set(false);
}

/// Single manual-schedule row. Own component so its view tree is
/// contained inside one monomorphization boundary.
#[component]
fn ScheduleCard(
    id: String,
    schedule: serde_json::Value,
    new_id: RwSignal<String>,
    new_name: RwSignal<String>,
    new_zone: RwSignal<String>,
    new_enabled: RwSignal<bool>,
    new_weekdays: RwSignal<Vec<u8>>,
    new_start_hour: RwSignal<u32>,
    new_start_minute: RwSignal<u32>,
    new_duration: RwSignal<u32>,
    new_mode: RwSignal<String>,
    new_ignore_weather: RwSignal<bool>,
    editing_id: RwSignal<Option<String>>,
    add_open: RwSignal<bool>,
    rows: ConfigRows,
) -> impl IntoView {
    let row = row_style("schedule", &id);
    let raw_name = schedule
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|n| !n.is_empty())
        .unwrap_or(&id)
        .to_string();
    let name = sanitize_name(&raw_name);
    let zone = rows.config.with_untracked(|cfg| {
        zone_name(
            cfg,
            schedule
                .get("zone_slug")
                .and_then(|v| v.as_str())
                .unwrap_or_default(),
        )
    });
    let enabled = schedule
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let h = schedule
        .get("start_hour")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let m = schedule
        .get("start_minute")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let dur = schedule
        .get("duration_minutes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let mode = schedule
        .get("mode")
        .and_then(|v| v.as_str())
        .unwrap_or("override")
        .to_string();
    // Both Copy, so the badge closure reads them without cloning the
    // whole schedule into itself.
    let waives_weather = schedule_waives_weather(&schedule);
    let waiver_badge = waiver_badge_label(&schedule);
    let weekdays = schedule
        .get("weekdays")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_u64())
                .map(|x| day_short(x as u8))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let start = minute_label((h * 60 + m) as u32);
    let subtitle = format!("{zone} \u{00b7} {weekdays} \u{00b7} {start} \u{00b7} {dur} min");
    let zone_kv = zone.clone();
    let weekdays_kv = if weekdays.is_empty() {
        "None".to_string()
    } else {
        weekdays.clone()
    };
    let time_kv = start;
    let dur_kv = format!("{dur} min");
    let waiver_kv = waiver_effect_line(waives_weather).to_string();
    // An Override schedule suppresses smart watering for its zone on its
    // days. That was the unlabelled default and nothing said it out loud,
    // so a schedule added as a workaround silently locked smart out.
    let suppression_kv = if enabled && mode == "override" && !weekdays.is_empty() {
        format!("Off for {zone} on {weekdays}")
    } else if enabled && mode == "floor" {
        // A run of this kind feeds the weekly balance and starts the zone's
        // pause between runs like any other, so a schedule that runs as often
        // as the zone's own sessions leaves no morning to add water on.
        "Adds what is still missing, after the zone\u{2019}s usual pause between runs".to_string()
    } else {
        "Not changed by this schedule".to_string()
    };
    let id_kv = id.clone();
    let id_for_edit = id.clone();
    let id_for_delete = id.clone();
    let (edit_label, delete_label) = (
        format!("Edit schedule {name}"),
        format!("Delete schedule {name}"),
    );
    let s_for_edit = schedule.clone();

    let on_edit = move |_| {
        let s = &s_for_edit;
        new_id.set(id_for_edit.clone());
        new_name.set(
            s.get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(&id_for_edit)
                .to_string(),
        );
        new_zone.set(
            s.get("zone_slug")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
        );
        new_enabled.set(s.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true));
        new_weekdays.set(
            s.get("weekdays")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_u64())
                        .map(|x| x as u8)
                        .collect()
                })
                .unwrap_or_default(),
        );
        new_start_hour.set(s.get("start_hour").and_then(|v| v.as_u64()).unwrap_or(5) as u32);
        new_start_minute.set(s.get("start_minute").and_then(|v| v.as_u64()).unwrap_or(0) as u32);
        new_duration.set(
            s.get("duration_minutes")
                .and_then(|v| v.as_u64())
                .unwrap_or(30) as u32,
        );
        new_mode.set(
            s.get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("override")
                .to_string(),
        );
        // Loaded through the same reader the badge uses, so an editor
        // opened on an armed schedule shows the box already checked and
        // saving it again does not silently disarm it.
        new_ignore_weather.set(schedule_waives_weather(s));
        editing_id.set(Some(id_for_edit.clone()));
        add_open.set(true);
    };
    let on_delete = move |_| rows.delete(LIST, &id_for_delete);

    view! {
        <li class="settings-card-list__item" style=row>
            <SettingsCard
                icon="calendar".into()
                title=name
                subtitle=subtitle
                badges=Box::new(move || view! {
                    {if enabled {
                        view! { <SettingsBadge label="On".into() tone=BadgeTone::Good/> }.into_any()
                    } else {
                        view! { <SettingsBadge label="Off".into() tone=BadgeTone::Muted/> }.into_any()
                    }}
                    // The waiver's persistent marker. It rides the card
                    // itself, not the editor, so a schedule armed to
                    // ignore a freeze is legible while scanning the list.
                    {waiver_badge.map(|label| view! {
                        <SettingsBadge label=label.to_string() tone=BadgeTone::Danger/>
                    })}
                }.into_any())
                details=Box::new(move || view! {
                    <SettingsKv label="Zone" value=zone_kv/>
                    <SettingsKv label="Days" value=weekdays_kv/>
                    <SettingsKv label="Starts at" value=time_kv/>
                    <SettingsKv label="Runs for" value=dur_kv/>
                    <SettingsKv label="LocalSky\u{2019}s own watering" value=suppression_kv/>
                    <SettingsKv label="Weather" value=waiver_kv/>
                    <SettingsKv label="Stored as" value=id_kv/>
                }.into_any())
                actions=Box::new(move || view! {
                    <Button
                        variant="ghost"
                        aria_label=edit_label
                        on_click=Callback::new(on_edit)
                    >
                        "Edit"
                    </Button>
                    <Button
                        variant="ghost"
                        aria_label=delete_label
                        disabled=rows.busy
                        on_click=Callback::new(on_delete)
                    >
                        "Delete"
                    </Button>
                }.into_any())
            />
        </li>
    }
}

#[cfg(test)]
mod waiver_tests {
    use super::{
        schedule_waives_weather, stamp_waiver, waiver_badge_label, waiver_effect_line,
        waiver_needs_confirm, WAIVER_BADGE,
    };

    /// Only a literal `true` arms the waiver.
    ///
    /// Everything else reads as OFF: a schedule written before the
    /// waiver existed, a null, the STRING "true", a 1. This is the
    /// direction the ambiguity has to fail in, and it is the reason the
    /// page never tests the key inline: one `!= false` written somewhere
    /// in a view would arm every legacy schedule at once.
    #[test]
    fn only_a_literal_true_arms_the_waiver() {
        let armed = serde_json::json!({ "id": "back_yard", "ignore_weather_safety": true });
        assert!(schedule_waives_weather(&armed));

        for ambiguous in [
            serde_json::json!({ "id": "back_yard" }),
            serde_json::json!({ "ignore_weather_safety": null }),
            serde_json::json!({ "ignore_weather_safety": "true" }),
            serde_json::json!({ "ignore_weather_safety": 1 }),
            serde_json::json!({ "ignore_weather_safety": false }),
        ] {
            assert!(
                !schedule_waives_weather(&ambiguous),
                "{ambiguous} must not arm the waiver"
            );
        }
    }

    /// An armed schedule is marked in the LIST, not only in its editor.
    ///
    /// This is the assertion that fails against the page as it was: the
    /// card rendered exactly two badges, Enabled and Disabled, so a
    /// schedule set to water through a freeze looked identical to one
    /// that would hold, and the only way to find it was to open every
    /// editor in turn.
    #[test]
    fn an_armed_schedule_is_marked_in_the_list() {
        let armed = serde_json::json!({ "id": "back_yard", "ignore_weather_safety": true });
        assert_eq!(waiver_badge_label(&armed), Some(WAIVER_BADGE));
        assert!(waiver_effect_line(true).starts_with("Waters even in a freeze"));

        let normal = serde_json::json!({ "id": "back_yard" });
        assert_eq!(waiver_badge_label(&normal), None);
        assert!(waiver_effect_line(false).contains("can stop it"));
    }

    /// Arming asks; disarming does not.
    ///
    /// Fails against the shape every other boolean in this form uses:
    /// Enabled is a plain Toggle bound straight to its draft signal, and
    /// a waiver wired that way would arm on the click itself, with no
    /// question in front of it and nothing to cancel.
    #[test]
    fn arming_asks_and_disarming_does_not() {
        assert!(waiver_needs_confirm(false, true), "arming must ask");
        assert!(
            !waiver_needs_confirm(true, false),
            "disarming must not interrupt"
        );
        assert!(!waiver_needs_confirm(true, true));
        assert!(!waiver_needs_confirm(false, false));
    }

    /// A save states the waiver either way, so clearing the box persists
    /// as a stated "no" rather than as an absent key.
    #[test]
    fn a_save_states_the_waiver_either_way() {
        let mut entry = serde_json::json!({ "id": "back_yard", "mode": "override" });

        stamp_waiver(&mut entry, true);
        assert_eq!(entry["ignore_weather_safety"], serde_json::json!(true));
        assert!(schedule_waives_weather(&entry));

        stamp_waiver(&mut entry, false);
        assert_eq!(entry["ignore_weather_safety"], serde_json::json!(false));
        assert!(!schedule_waives_weather(&entry));
    }
}
