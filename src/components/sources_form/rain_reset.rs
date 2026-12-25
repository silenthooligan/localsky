// "Resets at": the time of day a rain gauge starts its daily total over.
//
// Shown on a mapping whose reading is Rain today, for the kinds where the
// user maps the reading by hand (MQTT, webhook, REST poll, Home Assistant).
// The gauges LocalSky reads natively report minutes or a midnight total.
//
// The pure half (parse, write, fill in, check) is shared by the mapping forms,
// the editor's Save and the notice on the Devices page.

use leptos::prelude::*;

use crate::components::ui::{Button, FormField};
use crate::timefmt::{hhmm_minute, local_minute_of_day, minute_hhmm, minute_label};
use crate::weather::rain_reset::{is_rain_today, CLOCK_TOLERANCE_S};

const HELP: &str = "LocalSky counts rain by calendar day. It rebuilds that total from this gauge, \
                    so a reset at another time is fine.";
const TIME_HELP: &str = "On this installation's clock, 24-hour. For example 09:00.";
const TIME_ERROR: &str = "Use HH:MM, from 00:00 to 23:59. For example 09:00.";

/// A mapping row's reset time while it is edited.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RainReset {
    /// `None` is midnight; otherwise the text as typed.
    pub at: Option<String>,
    /// The user has left the time field, so a mistake may be pointed out.
    pub left: bool,
}

impl RainReset {
    /// Read a stored mapping's `key`.
    pub fn from_json(mapping: &serde_json::Value, key: &str) -> Self {
        Self {
            at: mapping
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::to_string),
            left: false,
        }
    }

    /// Write the time to `key`, or remove the key for midnight and for a
    /// mapping that is not rain today (`applies` is false).
    pub fn write(&self, mapping: &mut serde_json::Value, key: &str, applies: bool) {
        let Some(obj) = mapping.as_object_mut() else {
            return;
        };
        match &self.at {
            Some(at) if applies => {
                obj.insert(key.into(), serde_json::Value::String(at.trim().to_string()));
            }
            _ => {
                obj.remove(key);
            }
        }
    }

    fn problem(&self) -> Option<&'static str> {
        self.at
            .as_deref()
            .filter(|at| self.left && hhmm_minute(at).is_none())
            .map(|_| TIME_ERROR)
    }
}

/// "9:00", "0900", "9" and "9:00 am" all mean 09:00. Anything unclear stays
/// as typed, for the user to correct.
fn tidy_time(text: &str) -> String {
    let lower = text.trim().to_ascii_lowercase().replace('.', ":");
    let (body, half) = match lower.strip_suffix("am") {
        Some(rest) => (rest, Some(false)),
        None => match lower.strip_suffix("pm") {
            Some(rest) => (rest, Some(true)),
            None => (lower.as_str(), None),
        },
    };
    let body = body.trim();
    let split = match body.split_once(':') {
        Some(parts) => parts,
        None if body.is_ascii() && body.len() > 2 => body.split_at(body.len() - 2),
        None => (body, "00"),
    };
    let number = |s: &str| {
        (matches!(s.len(), 1 | 2) && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let (Some(hour), Some(minute)) = (number(split.0), number(split.1)) else {
        return text.trim().to_string();
    };
    let hour = match half {
        Some(_) if !(1..=12).contains(&hour) => return text.trim().to_string(),
        Some(afternoon) => hour % 12 + if afternoon { 12 } else { 0 },
        None => hour,
    };
    if hour > 23 || minute > 59 || split.1.len() != 2 {
        return text.trim().to_string();
    }
    minute_hhmm(hour * 60 + minute)
}

/// The mappings of a source entry that carry a reset time, and its key: the
/// row itself for a list of mappings, the config for Home Assistant.
fn reset_slots(entry: &mut serde_json::Value) -> (Vec<&mut serde_json::Value>, &'static str) {
    let kind = entry
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let Some(config) = entry.get_mut("config") else {
        return (Vec::new(), "resets_at");
    };
    let list = match kind.as_str() {
        "mqtt" => "subscriptions",
        "http_webhook" | "rest_poll" => "fields",
        "ha_passthrough" => {
            let mapped = config
                .get("field_map")
                .and_then(|m| m.as_object())
                .is_some_and(|m| m.keys().any(|k| is_rain_today(k)));
            return (
                mapped.then_some(config).into_iter().collect(),
                "rain_resets_at",
            );
        }
        _ => return (Vec::new(), "resets_at"),
    };
    let text = |row: &serde_json::Value, key: &str| {
        row.get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let rows = config
        .get_mut(list)
        .and_then(|v| v.as_array_mut())
        .map(|rows| {
            rows.iter_mut()
                .filter(|row| {
                    is_rain_today(&text(row, "field")) && text(row, "zone_slug").is_empty()
                })
                .collect()
        })
        .unwrap_or_default();
    (rows, "resets_at")
}

/// Fill `minute` in as the reset time of every rain-today mapping of a source
/// entry. Answers whether there was one.
pub fn with_reset_time(entry: &mut serde_json::Value, minute: u32) -> bool {
    let (slots, key) = reset_slots(entry);
    let found = !slots.is_empty();
    for slot in slots {
        slot[key] = serde_json::Value::String(minute_hhmm(minute));
    }
    found
}

/// The reset time stored on a source entry's rain-today mapping: `None` when
/// it has no such mapping, `Some(None)` for midnight.
fn stored_reset(entry: &serde_json::Value) -> Option<Option<u32>> {
    let mut entry = entry.clone();
    let (slots, key) = reset_slots(&mut entry);
    slots
        .first()
        .map(|slot| slot.get(key).and_then(|v| v.as_str()).and_then(hhmm_minute))
}

/// Why this source entry cannot be saved, if a reset time in it is not one.
pub fn reset_time_problem(entry: &serde_json::Value) -> Option<String> {
    let mut entry = entry.clone();
    let (slots, key) = reset_slots(&mut entry);
    slots
        .iter()
        .filter_map(|slot| slot.get(key).and_then(|v| v.as_str()))
        .any(|at| hhmm_minute(at).is_none())
        .then(|| format!("The reset time under Rain today is not a time. {TIME_ERROR}"))
}

/// The quarter hour at or before a fall: gauges reset on one, and the fall is
/// seen a little after it. Never later than the fall, because a set time later
/// than the gauge's own reset can count rain twice.
fn quarter_before(minute: u32) -> u32 {
    minute / 15 * 15
}

/// The reset time the notice offers for a fall at `minute`: the quarter hour
/// before it, or the fall's own minute when that quarter is the time already
/// stored and the fall was too late to count as its reset. (A fall in minute 10
/// is too late by seconds, or there would be no notice.)
fn proposed_reset(minute: u32, stored: Option<u32>) -> u32 {
    let quarter = quarter_before(minute);
    if stored == Some(quarter) && i64::from(minute - quarter) * 60 >= CLOCK_TOLERANCE_S {
        minute
    } else {
        quarter
    }
}

/// The "Resets at" choice and, for any time but midnight, the time itself.
/// Row state lives with the caller, because a mapping form redraws its rows
/// on every edit.
#[component]
pub fn RainResetField(value: RainReset, on_change: Callback<RainReset>) -> impl IntoView {
    let set = value.at.is_some();
    let choose = move |ev: leptos::ev::Event| {
        on_change.run(RainReset {
            at: (event_target_value(&ev) == "time").then(String::new),
            left: false,
        });
    };
    let time = value.at.clone().unwrap_or_default();
    let problem = value.problem();
    view! {
        <h3 class="rain-reset__title">"Daily rain total"</h3>
        <FormField
            label="Resets at".to_string()
            helptext=HELP.to_string()
            error=Signal::derive(|| None::<String>)
        >
            <select class="ui-input" data-rain-reset="choice" on:change=choose>
                <option value="midnight" selected=!set>"Midnight"</option>
                <option value="time" selected=set>"Another time"</option>
            </select>
        </FormField>
        {set.then(|| view! {
            <FormField
                label="Reset time".to_string()
                helptext=TIME_HELP.to_string()
                error=Signal::derive(move || problem.map(str::to_string))
            >
                <input
                    type="text"
                    class="ui-input"
                    placeholder="09:00"
                    autocomplete="off"
                    data-rain-reset="time"
                    prop:value=time
                    on:input=move |ev| on_change.run(RainReset {
                        at: Some(event_target_value(&ev)),
                        left: false,
                    })
                    on:blur=move |ev| on_change.run(RainReset {
                        at: Some(tidy_time(&event_target_value(&ev))),
                        left: true,
                    })
                />
            </FormField>
        })}
    }
}

/// Move the cursor to an open editor's reset time, or to the choice while it is
/// midnight, and bring it to the middle of the window: focus alone may stop
/// under the phone's bottom bar.
#[cfg(feature = "hydrate")]
pub fn focus_reset_field() {
    use wasm_bindgen::JsCast;
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let find = |which: &str| {
        doc.query_selector(&format!("[data-rain-reset='{which}']"))
            .ok()
            .flatten()
            .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    };
    if let Some(field) = find("time").or_else(|| find("choice")) {
        let _ = field.focus();
        let opts = web_sys::ScrollIntoViewOptions::new();
        opts.set_block(web_sys::ScrollLogicalPosition::Center);
        field.scroll_into_view_with_scroll_into_view_options(&opts);
    }
}

/// The source with this id in the config, and the reset time it has stored.
fn reset_of(config: &serde_json::Value, id: &str) -> Option<Option<u32>> {
    config
        .get("sources")?
        .as_array()?
        .iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id))
        .and_then(stored_reset)
}

/// When the source's daily total starts over, on its row, with the way to the
/// field that sets it. Nothing for a source the setting does not apply to.
#[component]
pub fn RainResetLine(
    source_id: String,
    /// The source's name, for the button's spoken label.
    name: String,
    config: RwSignal<serde_json::Value>,
    /// Open the source's editor at the field.
    on_change: Callback<String>,
) -> impl IntoView {
    move || {
        let at = config.with(|cfg| reset_of(cfg, &source_id))?;
        let when = at.map_or_else(|| "midnight".to_string(), minute_label);
        let id = source_id.clone();
        Some(view! {
            <p class="device-row__reset">
                <span>{format!("Rain total resets at {when}")}</span>
                <Button
                    variant="secondary"
                    size="sm"
                    aria_label=format!("Change when the rain total of {name} resets")
                    on_click=Callback::new(move |_| on_change.run(id.clone()))
                >
                    "Change"
                </Button>
            </p>
        })
    }
}

/// What the Devices page knows about a fall in today's rain, and what the
/// notice's button does with it.
#[derive(Clone, Copy)]
pub struct RainFall {
    /// The source whose total fell, and when (UNIX epoch).
    pub seen: RwSignal<Option<(String, i64)>>,
    /// The deployment's time zone.
    pub timezone: RwSignal<String>,
    /// Open the source's editor with this minute filled in.
    pub on_set: Callback<(String, u32)>,
}

impl RainFall {
    /// Read the live snapshot for a fall, after a load or a save.
    #[cfg(feature = "hydrate")]
    pub async fn refresh(self) {
        use gloo_net::http::Request;
        if let Ok(resp) = Request::get("/api/v1/irrigation/snapshot").send().await {
            if let Ok(s) = resp.json::<serde_json::Value>().await {
                if let Some(tz) = s.get("timezone").and_then(|v| v.as_str()) {
                    self.timezone.set(tz.to_string());
                }
            }
        }
        if let Ok(resp) = Request::get("/api/v1/snapshot").send().await {
            if let Ok(s) = resp.json::<serde_json::Value>().await {
                self.seen.set(fall_in(&s));
            }
        }
    }
}

/// The source and time of a fall, out of a live snapshot.
#[cfg_attr(not(any(feature = "hydrate", test)), allow(dead_code))]
fn fall_in(snapshot: &serde_json::Value) -> Option<(String, i64)> {
    Some((
        snapshot
            .get("rain_today_suspect_source")?
            .as_str()?
            .to_string(),
        snapshot.get("rain_today_suspect_epoch")?.as_i64()?,
    ))
}

/// What the notice says about a fall at `minute`, given the time stored now.
fn fall_text(minute: u32, stored: Option<u32>) -> String {
    let at = minute_label(minute);
    match stored {
        None => format!(
            "Rain today from this source went down at {at}. If your gauge resets its daily total \
             at a set time, tell LocalSky when."
        ),
        Some(set) => format!(
            "Rain today from this source went down at {at}, not at its reset time of {}. If the \
             gauge resets at another time, change it.",
            minute_label(set)
        ),
    }
}

/// The notice on the card of the source whose total fell. Nothing for any
/// other source, or for one without a mapping to set the time on.
#[component]
pub fn RainFallNotice(
    /// The id of the source this card shows.
    source_id: String,
    config: RwSignal<serde_json::Value>,
    fall: RainFall,
) -> impl IntoView {
    move || {
        let (id, epoch) = fall.seen.get()?;
        if id != source_id {
            return None;
        }
        let minute = local_minute_of_day(epoch, &fall.timezone.get())?;
        let stored = config.with(|cfg| reset_of(cfg, &id))?;
        let proposed = proposed_reset(minute, stored);
        Some(view! {
            <div class="rain-fall-notice" role="status">
                <p>{fall_text(minute, stored)}</p>
                <Button
                    variant="secondary"
                    on_click=Callback::new(move |_| fall.on_set.run((id.clone(), proposed)))
                >
                    {format!("Fill in {} as the reset time", minute_label(proposed))}
                </Button>
            </div>
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_time_is_tidied_or_left_for_the_user() {
        for (typed, tidy) in [
            ("09:00", "09:00"),
            ("9:00", "09:00"),
            ("0900", "09:00"),
            ("900", "09:00"),
            ("9", "09:00"),
            ("9.30", "09:30"),
            ("9:00 AM", "09:00"),
            ("9 pm", "21:00"),
            ("12:15 am", "00:15"),
            ("12 pm", "12:00"),
        ] {
            assert_eq!(tidy_time(typed), tidy, "{typed}");
        }
        for unclear in ["", "25:00", "09:60", "9:5", "13 pm", "morning", "\u{0669}"] {
            assert_eq!(tidy_time(unclear), unclear);
            assert!(hhmm_minute(&tidy_time(unclear)).is_none(), "{unclear}");
        }
    }

    #[test]
    fn a_mistake_is_pointed_out_once_the_field_is_left() {
        let typing = RainReset {
            at: Some("9:".into()),
            left: false,
        };
        assert_eq!(typing.problem(), None);
        let left = RainReset {
            left: true,
            ..typing
        };
        assert_eq!(left.problem(), Some(TIME_ERROR));
        assert_eq!(RainReset::default().problem(), None);
    }

    fn entry(kind: &str, config: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "id": "gauge", "kind": kind, "config": config })
    }

    #[test]
    fn the_time_lands_on_the_rain_mapping_of_each_kind() {
        let rows = serde_json::json!([
            {"field": "air_temp_f"},
            {"field": "RainTodayIn", "zone_slug": null},
            {"field": "rain_today_in", "zone_slug": "bed"}
        ]);
        for (kind, list) in [
            ("mqtt", "subscriptions"),
            ("http_webhook", "fields"),
            ("rest_poll", "fields"),
        ] {
            let mut e = entry(kind, serde_json::json!({ list: rows }));
            assert_eq!(stored_reset(&e), Some(None));
            assert!(with_reset_time(&mut e, 540));
            assert_eq!(e["config"][list][1]["resets_at"], "09:00");
            for other in [0, 2] {
                assert!(e["config"][list][other].get("resets_at").is_none());
            }
            assert_eq!(stored_reset(&e), Some(Some(540)));
            assert_eq!(reset_time_problem(&e), None);
            e["config"][list][1]["resets_at"] = "9am".into();
            assert!(reset_time_problem(&e).unwrap().contains("HH:MM"));
        }
        let mut ha = entry(
            "ha_passthrough",
            serde_json::json!({"field_map": {"rain_today_in": "sensor.rain"}}),
        );
        assert!(with_reset_time(&mut ha, 540));
        assert_eq!(ha["config"]["rain_resets_at"], "09:00");
        ha["config"]["rain_resets_at"] = "".into();
        assert!(reset_time_problem(&ha).is_some());

        let mut none = entry("mqtt", serde_json::json!({"subscriptions": []}));
        assert!(!with_reset_time(&mut none, 540));
        assert_eq!(stored_reset(&none), None);
        assert_eq!(
            stored_reset(&entry("lacrosse", serde_json::json!({}))),
            None
        );
    }

    #[test]
    fn the_notice_proposes_the_quarter_hour_before_the_fall() {
        assert_eq!(quarter_before(9 * 60 + 2), 540);
        for minute in 8..=14 {
            assert_eq!(quarter_before(9 * 60 + minute), 540);
        }
        assert_eq!(quarter_before(9 * 60 + 15), 555);
        assert_eq!(quarter_before(8 * 60 + 53), 8 * 60 + 45);
        for minute in 0..15 {
            assert_eq!(quarter_before(minute), 0);
        }
        assert_eq!(quarter_before(23 * 60 + 55), 23 * 60 + 45);
        assert_eq!(
            fall_text(542, None),
            "Rain today from this source went down at 09:02. If your gauge resets its daily total \
             at a set time, tell LocalSky when."
        );
        assert!(fall_text(902, Some(540))
            .contains("went down at 15:02, not at its reset time of 09:00"));
    }

    /// The time is set on a quarter hour and the total falls 10 to 14 minutes
    /// after it: the quarter hour would be the time that is already set.
    #[test]
    fn the_notice_never_proposes_the_time_already_set() {
        let nine = 9 * 60;
        for late in 10..=14 {
            assert_eq!(proposed_reset(nine + late, Some(nine)), nine + late);
            // Any other stored time leaves the quarter hour as the proposal.
            assert_eq!(proposed_reset(nine + late, None), nine);
            assert_eq!(proposed_reset(nine + late, Some(8 * 60)), nine);
        }
        // Within 10 minutes it is the reset itself, and brings no notice.
        assert_eq!(proposed_reset(nine + 5, Some(nine)), nine);
        assert_eq!(proposed_reset(nine + 15, Some(nine)), nine + 15);
    }

    #[test]
    fn a_fall_needs_its_source_and_its_time() {
        let mut snap = serde_json::json!({
            "rain_today_suspect_source": "gauge", "rain_today_suspect_epoch": 1_790_000_000
        });
        assert_eq!(fall_in(&snap), Some(("gauge".into(), 1_790_000_000)));
        snap["rain_today_suspect_epoch"] = serde_json::Value::Null;
        assert_eq!(fall_in(&snap), None);
    }
}
