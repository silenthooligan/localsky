// SettingsRestrictions: the days and hours an area allows watering. The engine
// keeps to them in crates/localsky-model/src/engine/restrictions.rs; the page
// reads and writes them through /api/config like every other settings page.
//
//   1. The restrictions in place, each with its editor in a drawer.
//   2. The house number, odd or even (deployment.address_parity): it picks the
//      row of days a rule holds for this household.
//   3. Common rules to start from.

use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;
use serde_json::{json, Value};

use super::page::SettingsPage;
use super::zones::{sprinkler_label, zone_name, zone_options, SPRINKLERS};
use crate::components::config_rows::{new_row_id, row_name, sanitize_name, ConfigRows};
use crate::components::settings_ui::{BadgeTone, SettingsBadge, SettingsCard, SettingsKv};
use crate::components::ui::{
    day_short, fixed, row_style, text_number, Button, Checks, Choice, Days, FormActions, FormField,
    FormPart, Icon, NumberInput, Opt, Panel, SegmentedControl, Sheet, SheetVariant, SkeletonRows,
    Toggle,
};
use crate::timefmt::minute_label;

/// Where the restrictions are in the configuration.
const LIST: &str = "/engine/watering_restrictions";

/// When in the year a rule holds.
const SEASONS: &[(&str, &str)] = &[
    ("all_year", "All year"),
    ("dst_only", "Summer time (US daylight saving)"),
    ("standard_only", "Winter time (US standard time)"),
    ("date_range", "Between two dates"),
];

const ROTATIONS: &[(&str, &str)] = &[
    ("off", "None"),
    (
        "match_address",
        "Odd house numbers on odd dates, even on even",
    ),
    ("odd_dates", "Everyone on odd dates"),
    ("even_dates", "Everyone on even dates"),
];

const MONTHS: &[(&str, &str)] = &[
    ("1", "January"),
    ("2", "February"),
    ("3", "March"),
    ("4", "April"),
    ("5", "May"),
    ("6", "June"),
    ("7", "July"),
    ("8", "August"),
    ("9", "September"),
    ("10", "October"),
    ("11", "November"),
    ("12", "December"),
];

fn text_of(row: &Value, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_str).map(str::to_string)
}

fn digits_of(row: &Value, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_u64).map(|n| n.to_string())
}

fn strings_of(row: &Value, key: &str) -> Vec<String> {
    let list = row.get(key).and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// A list of weekdays, 0 for Sunday, in the order of the week.
fn days_of(row: &Value, key: &str) -> Vec<u8> {
    let list = row.get(key).and_then(Value::as_array);
    let mut days: Vec<u8> = list
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
        .collect();
    days.sort_unstable();
    days.dedup();
    days
}

/// The restriction in the editor.
///
/// A field that is absent from a rule written before it existed stays absent
/// unless it is set here, so an older rule grows no keys it never used.
#[derive(Clone, Copy)]
struct Draft {
    editing: RwSignal<Option<String>>,
    name: RwSignal<String>,
    enabled: RwSignal<bool>,
    season: RwSignal<String>,
    /// The season exactly as it was loaded, so one this form has no fields for
    /// goes back as it came.
    loaded_season: RwSignal<Option<Value>>,
    start_month: RwSignal<String>,
    start_day: RwSignal<String>,
    end_month: RwSignal<String>,
    end_day: RwSignal<String>,
    /// The days for every house number.
    days: RwSignal<Vec<u8>>,
    days_odd: RwSignal<Vec<u8>>,
    days_even: RwSignal<Vec<u8>>,
    rotation: RwSignal<String>,
    skip_31st: RwSignal<bool>,
    days_per_week: RwSignal<String>,
    /// Whole hours, 0 to 24. Both or neither.
    dry_from: RwSignal<String>,
    dry_until: RwSignal<String>,
    max_minutes: RwSignal<String>,
    zones: RwSignal<Vec<String>>,
    spared: RwSignal<Vec<String>>,
}

impl Draft {
    fn new() -> Self {
        let draft = Self {
            editing: RwSignal::new(None),
            name: RwSignal::default(),
            enabled: RwSignal::new(true),
            season: RwSignal::default(),
            loaded_season: RwSignal::new(None),
            start_month: RwSignal::default(),
            start_day: RwSignal::default(),
            end_month: RwSignal::default(),
            end_day: RwSignal::default(),
            days: RwSignal::default(),
            days_odd: RwSignal::default(),
            days_even: RwSignal::default(),
            rotation: RwSignal::default(),
            skip_31st: RwSignal::new(false),
            days_per_week: RwSignal::default(),
            dry_from: RwSignal::default(),
            dry_until: RwSignal::default(),
            max_minutes: RwSignal::default(),
            zones: RwSignal::default(),
            spared: RwSignal::default(),
        };
        draft.reset();
        draft
    }

    /// Ready for a new restriction.
    fn reset(self) {
        self.load(&Value::Null);
    }

    fn load(self, row: &Value) {
        let text = |key: &str| text_of(row, key);
        self.editing.set(text("id"));
        self.name.set(text("name").unwrap_or_default());
        self.enabled
            .set(row.get("enabled").and_then(Value::as_bool).unwrap_or(true));

        let season = row.get("effective").cloned();
        let of_season = |key: &str, usual: &str| {
            season
                .as_ref()
                .and_then(|s| digits_of(s, key))
                .unwrap_or_else(|| usual.to_string())
        };
        self.start_month.set(of_season("start_month", "3"));
        self.start_day.set(of_season("start_day", "8"));
        self.end_month.set(of_season("end_month", "11"));
        self.end_day.set(of_season("end_day", "1"));
        self.season.set(
            season
                .as_ref()
                .and_then(|s| text_of(s, "kind"))
                .unwrap_or_else(|| "all_year".to_string()),
        );
        self.loaded_season.set(season);

        self.days.set(days_of(row, "allowed_weekdays"));
        self.days_odd.set(days_of(row, "allowed_weekdays_odd"));
        self.days_even.set(days_of(row, "allowed_weekdays_even"));
        self.rotation
            .set(text("date_parity").unwrap_or_else(|| "off".to_string()));
        self.skip_31st.set(
            row.get("skip_31st")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        );
        let digits = |key: &str| digits_of(row, key).unwrap_or_default();
        self.days_per_week.set(digits("max_days_per_week"));
        self.dry_from.set(digits("forbidden_hour_start"));
        self.dry_until.set(digits("forbidden_hour_end"));
        self.max_minutes.set(digits("max_minutes_per_zone"));
        self.zones.set(strings_of(row, "zones"));
        self.spared.set(strings_of(row, "exempt_sprinklers"));
    }

    /// The restriction to store, or what is still missing.
    fn entry(self, cfg: &Value) -> Result<Value, &'static str> {
        let name = self.name.get_untracked().trim().to_string();
        if name.is_empty() {
            return Err(
                "Give the restriction a name. It is shown as the reason when it stops a run.",
            );
        }
        let (from, until) = dry_hours(
            &self.dry_from.get_untracked(),
            &self.dry_until.get_untracked(),
        )?;
        let within = |value: RwSignal<String>, low: u32, high: u32| {
            number(&value.get_untracked()).filter(|n| (low..=high).contains(n))
        };
        let season = self.season.get_untracked();
        let dates = if season == "date_range" {
            match (
                within(self.start_month, 1, 12),
                within(self.start_day, 1, 31),
                within(self.end_month, 1, 12),
                within(self.end_day, 1, 31),
            ) {
                (Some(a), Some(b), Some(c), Some(d)) => (a, b, c, d),
                _ => return Err("Enter the first and the last day it holds, from 1 to 31."),
            }
        } else {
            (1, 1, 12, 31)
        };
        // The id is made from the name once, and stays when the name changes.
        let id = match self.editing.get_untracked() {
            Some(id) => id,
            None => new_row_id(cfg, LIST, &name, "restriction"),
        };
        let mut entry = json!({
            "id": id,
            "name": name,
            "enabled": self.enabled.get_untracked(),
            "effective": self
                .loaded_season
                .with_untracked(|loaded| resolve_effective_window(&season, loaded.as_ref(), dates)),
            "allowed_weekdays_odd": self.days_odd.get_untracked(),
            "allowed_weekdays_even": self.days_even.get_untracked(),
            "forbidden_hour_start": from,
            "forbidden_hour_end": until,
            "max_minutes_per_zone": number(&self.max_minutes.get_untracked()),
        });
        let rotation = self.rotation.get_untracked();
        if rotation != "off" {
            entry["date_parity"] = json!(rotation);
        }
        if self.skip_31st.get_untracked() {
            entry["skip_31st"] = json!(true);
        }
        if let Some(n) = within(self.days_per_week, 1, 7) {
            entry["max_days_per_week"] = json!(n);
        }
        let days = self.days.get_untracked();
        if !days.is_empty() {
            entry["allowed_weekdays"] = json!(days);
        }
        for (key, list) in [("exempt_sprinklers", self.spared), ("zones", self.zones)] {
            let list = list.get_untracked();
            if !list.is_empty() {
                entry[key] = json!(list);
            }
        }
        Ok(entry)
    }
}

fn number(text: &str) -> Option<u32> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|n| *n >= 0.0)
        .map(|n| n.round() as u32)
}

/// The hours without watering as they are stored: both, or neither. The engine
/// keeps to no hours while one of the two is missing, and to none from an hour
/// to the same hour.
fn dry_hours(from: &str, until: &str) -> Result<(Option<u32>, Option<u32>), &'static str> {
    match (number(from), number(until)) {
        (None, None) => Ok((None, None)),
        (Some(from), Some(until)) if from != until => Ok((Some(from), Some(until))),
        (Some(_), Some(_)) => {
            Err("The hours without watering start and end at the same time. For a whole day, choose 00:00 to midnight.")
        }
        _ => Err("Choose both hours, or none for both."),
    }
}

/// A rule depends on the house number when its odd and even rows name
/// different days, or when it rotates dates by address.
fn rule_needs_parity(row: &Value) -> bool {
    let odd = days_of(row, "allowed_weekdays_odd");
    let even = days_of(row, "allowed_weekdays_even");
    let by_address = row.get("date_parity").and_then(Value::as_str) == Some("match_address");
    odd != even || by_address
}

/// "Wed, Sat", or what no chosen day means.
fn day_list(days: &[u8]) -> String {
    if days.is_empty() {
        return "Any day".to_string();
    }
    let names: Vec<&str> = days.iter().map(|day| day_short(*day)).collect();
    names.join(", ")
}

/// Whole hours the way the viewer writes them. 24 is the end of the day.
fn hour_name(hour: u32) -> String {
    if hour == 24 {
        "Midnight".to_string()
    } else {
        minute_label(hour * 60)
    }
}

fn dry_hours_line(row: &Value) -> Option<String> {
    let hour = |key: &str| {
        row.get(key)
            .and_then(Value::as_u64)
            .and_then(|h| u32::try_from(h).ok())
    };
    let (from, until) = (hour("forbidden_hour_start")?, hour("forbidden_hour_end")?);
    Some(format!("{} to {}", hour_name(from), hour_name(until)))
}

fn season_line(row: &Value) -> String {
    let season = row.get("effective").unwrap_or(&Value::Null);
    match season.get("kind").and_then(Value::as_str) {
        None | Some("all_year") => "All year".to_string(),
        Some("dst_only") => "Summer time".to_string(),
        Some("standard_only") => "Winter time".to_string(),
        Some("date_range") => {
            let date = |month: &str, day: &str| {
                let month = digits_of(season, month).unwrap_or_default();
                let name = MONTHS.iter().find(|(number, _)| *number == month);
                format!(
                    "{} {}",
                    name.map_or("?", |(_, name)| name),
                    digits_of(season, day).unwrap_or_default()
                )
            };
            format!(
                "{} to {}",
                date("start_month", "start_day"),
                date("end_month", "end_day")
            )
        }
        Some(_) => "Its own dates".to_string(),
    }
}

/// What a rule limits, name by name, for its card. A row it does not limit is
/// not listed.
fn rule_facts(row: &Value, zone: impl Fn(&str) -> String) -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();
    let (days, odd, even) = (
        days_of(row, "allowed_weekdays"),
        days_of(row, "allowed_weekdays_odd"),
        days_of(row, "allowed_weekdays_even"),
    );
    if !days.is_empty() || odd == even {
        let both: Vec<u8> = match (days.is_empty(), odd.is_empty()) {
            (true, _) => odd.clone(),
            (false, true) => days.clone(),
            // Two rows that both hold: a day has to be on each of them.
            (false, false) if odd == even => {
                days.iter().copied().filter(|d| odd.contains(d)).collect()
            }
            (false, false) => days.clone(),
        };
        // Two rows without a day in common leave none, which is not "any".
        let none = both.is_empty() && !(days.is_empty() && odd.is_empty());
        let allowed = if none {
            "None".to_string()
        } else {
            day_list(&both)
        };
        facts.push(("Allowed days", allowed));
    }
    if odd != even {
        facts.push(("Odd house numbers", day_list(&odd)));
        facts.push(("Even house numbers", day_list(&even)));
    }
    match row.get("date_parity").and_then(Value::as_str) {
        Some("match_address") => facts.push(("Dates", "Odd or even, by house number".into())),
        Some("odd_dates") => facts.push(("Dates", "Odd dates only".into())),
        Some("even_dates") => facts.push(("Dates", "Even dates only".into())),
        _ => {}
    }
    if row.get("skip_31st").and_then(Value::as_bool) == Some(true) {
        facts.push(("The 31st", "Nobody waters".into()));
    }
    if let Some(n) = row.get("max_days_per_week").and_then(Value::as_u64) {
        let s = if n == 1 { "" } else { "s" };
        facts.push(("In a week", format!("At most {n} day{s}")));
    }
    if let Some(hours) = dry_hours_line(row) {
        facts.push(("No watering", hours));
    }
    if let Some(n) = row.get("max_minutes_per_zone").and_then(Value::as_u64) {
        facts.push(("Longest run", format!("{n} min per zone")));
    }
    let zones = strings_of(row, "zones");
    if !zones.is_empty() {
        let names: Vec<String> = zones.iter().map(|slug| zone(slug)).collect();
        facts.push(("Only for", names.join(", ")));
    }
    let spared = strings_of(row, "exempt_sprinklers");
    if !spared.is_empty() {
        let names: Vec<&str> = spared.iter().map(|kind| sprinkler_label(kind)).collect();
        facts.push(("Does not hold for", names.join(", ")));
    }
    facts.push(("When in the year", season_line(row)));
    facts
}

/// The line under a rule's name: its days, its hours and its season.
fn rule_line(row: &Value) -> String {
    let (days, odd, even) = (
        days_of(row, "allowed_weekdays"),
        days_of(row, "allowed_weekdays_odd"),
        days_of(row, "allowed_weekdays_even"),
    );
    let days = if odd != even {
        format!("Odd {}, even {}", day_list(&odd), day_list(&even))
    } else if days.is_empty() {
        day_list(&odd)
    } else {
        day_list(&days)
    };
    let mut parts = vec![days];
    if let Some(hours) = dry_hours_line(row) {
        parts.push(format!("no watering {hours}"));
    }
    parts.push(season_line(row));
    parts.join(" \u{00b7} ")
}

/// The effective window to save, given the picker's kind and the window
/// this rule was loaded with.
///
/// Split out of the save closure so it can be tested. It used to end in
/// `_ => all_year`, which meant a window the form has no control for was
/// rewritten to year-round the moment anyone touched the rule, even to
/// rename it or switch it off. That turns a seasonal legal restriction
/// into a permanent one, silently, and a compliance rule is the worst
/// possible thing to quietly change.
pub fn resolve_effective_window(
    kind: &str,
    loaded: Option<&Value>,
    date_range: (u32, u32, u32, u32),
) -> Value {
    let (start_month, start_day, end_month, end_day) = date_range;
    match kind {
        "dst_only" => json!({ "kind": "dst_only" }),
        "standard_only" => json!({ "kind": "standard_only" }),
        "date_range" => json!({
            "kind": "date_range",
            "start_month": start_month,
            "start_day": start_day,
            "end_month": end_month,
            "end_day": end_day,
        }),
        "all_year" => json!({ "kind": "all_year" }),
        // Anything else is a window this form cannot author, such as a
        // jurisdiction's own floating seasonal dates. Carry it through
        // byte for byte.
        other => loaded
            .filter(|o| o.get("kind").and_then(Value::as_str) == Some(other))
            .cloned()
            .unwrap_or_else(|| json!({ "kind": "all_year" })),
    }
}

/// The restrictions of a configuration, put there when it has none yet.
fn restrictions_mut(cfg: &mut Value) -> Option<&mut Vec<Value>> {
    cfg.as_object_mut()?
        .entry("engine")
        .or_insert(json!({}))
        .as_object_mut()?
        .entry("watering_restrictions")
        .or_insert(json!([]))
        .as_array_mut()
}

/// Put a restriction in the place of the one with its id, or at the end.
fn put_restriction(cfg: &mut Value, entry: Value) {
    let Some(list) = restrictions_mut(cfg) else {
        return;
    };
    match list.iter().position(|row| row.get("id") == entry.get("id")) {
        Some(at) => list[at] = entry,
        None => list.push(entry),
    }
}

#[component]
pub fn SettingsRestrictions() -> impl IntoView {
    let add_open = RwSignal::new(false);
    let draft = Draft::new();
    let parity = RwSignal::new("not_applicable".to_string());

    // The answer to the house number goes out with every save, and names
    // written before the encoding fix are healed on the way.
    let finish = Callback::new(move |mut cfg: Value| {
        if let Some(dep) = cfg.get_mut("deployment").and_then(|d| d.as_object_mut()) {
            dep.insert("address_parity".into(), json!(parity.get_untracked()));
        }
        for r in cfg
            .pointer_mut(LIST)
            .and_then(|v| v.as_array_mut())
            .into_iter()
            .flatten()
        {
            if let Some(Value::String(name)) = r.get_mut("name") {
                *name = sanitize_name(name);
            }
        }
        cfg
    });
    let rows = ConfigRows::new(Some(finish));
    let config_json = rows.config;
    rows.load(move |cfg| {
        if let Some(p) = cfg
            .pointer("/deployment/address_parity")
            .and_then(|v| v.as_str())
        {
            parity.set(p.to_string());
        }
    });

    let restrictions_view = move || {
        let cfg = config_json.get();
        if cfg.is_null() {
            // Not here yet, or refused: the line under the list says why.
            return rows
                .result_msg
                .with(String::is_empty)
                .then(|| view! { <li><SkeletonRows count=2/></li> })
                .into_any();
        }
        let list = cfg
            .pointer(LIST)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if list.is_empty() {
            return view! {
                <li class="empty-note">
                    "No restrictions yet. Add your area\u{2019}s allowed days and hours, or start from a common rule below."
                </li>
            }
            .into_any();
        }
        list.into_iter()
            .filter(|row| row.get("id").is_some_and(Value::is_string))
            .map(|row| view! { <RestrictionCard restriction=row draft=draft add_open=add_open rows=rows/> })
            .collect_view()
            .into_any()
    };

    // Adding the same common rule again puts it back as it was, never twice.
    let add_starter = Callback::new(move |restriction: Value| {
        config_json.update(|cfg| put_restriction(cfg, restriction));
        rows.save();
    });

    // A rule that is on and goes by the house number, and no number chosen.
    // Odd and even rows that agree bind on their own.
    let needs_parity = move || {
        parity.with(|p| p == "not_applicable")
            && config_json.with(|cfg| {
                cfg.pointer(LIST)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .any(|r| {
                        r.get("enabled").and_then(Value::as_bool).unwrap_or(false)
                            && rule_needs_parity(r)
                    })
            })
    };

    view! {
        <SettingsPage
            title="Watering restrictions"
            help="restrictions"
            intro="The days and hours your area allows watering, which every run keeps to."
        >
            <Show when=needs_parity>
                <div class="setup-result setup-result--err" role="alert">
                    <strong>"Choose Odd or Even under House number. "</strong>
                    "A restriction here goes by it, and does not limit the days until then."
                </div>
            </Show>

            <Panel title="Your restrictions" badge=view! {
                <Button variant=Signal::derive(move || if add_open.get() { "secondary" } else { "primary" }.to_string()) size="sm"
                    on_click=Callback::new(move |_| {
                        // What was begun for a new one is still there when
                        // the drawer was only put aside.
                        if draft.editing.with(Option::is_some) {
                            draft.reset();
                        }
                        add_open.set(true);
                    })>
                    "+ Add restriction"
                </Button>
            }.into_any()>
                <ul class="settings-card-list">{restrictions_view}</ul>
            </Panel>

            <Panel title="House number">
                <p class="settings-note">
                    "For the rules that split the days by it."
                </p>
                <SegmentedControl
                    value=parity
                    options=vec![
                        ("not_applicable".into(), "Does not matter".into()),
                        ("odd".into(), "Odd".into()),
                        ("even".into(), "Even".into()),
                    ]
                    aria_label="House number".to_string()
                    on_change=Callback::new(move |_| rows.save())
                />
            </Panel>

            <Panel title="Common rules">
                <p class="settings-note">
                    "Adds the rule to the list above, to edit until it matches yours. Your water utility has the exact rules."
                </p>
                <ul class="device-choices">
                    {starter("No midday watering", "Any day, but not from 10:00 to 16:00.", move || add_starter.run(json!({
                        "id": "starter_no_midday", "name": "No midday watering", "enabled": true,
                        "effective": { "kind": "all_year" },
                        "forbidden_hour_start": 10, "forbidden_hour_end": 16,
                    })))}
                    {starter("Two days a week", "Wednesday and Saturday, not from 10:00 to 16:00.", move || add_starter.run(json!({
                        "id": "starter_two_days", "name": "Two days a week", "enabled": true,
                        "effective": { "kind": "all_year" },
                        "allowed_weekdays": [3, 6],
                        "forbidden_hour_start": 10, "forbidden_hour_end": 16,
                    })))}
                    {starter("Odd/even address days", "Odd house numbers on Wednesday and Saturday, even ones on Thursday and Sunday.", move || add_starter.run(json!({
                        "id": "starter_odd_even", "name": "Odd/even address days", "enabled": true,
                        "effective": { "kind": "all_year" },
                        "allowed_weekdays_odd": [3, 6], "allowed_weekdays_even": [4, 0],
                    })))}
                </ul>
            </Panel>

            <Sheet
                open=add_open
                title=Signal::derive(move || match draft.editing.get() {
                    Some(id) => format!("Edit {}", config_json.with(|cfg| restriction_name(cfg, &id))),
                    None => "Add a restriction".to_string(),
                })
                variant=SheetVariant::Drawer
            >
                <RestrictionForm draft=draft add_open=add_open rows=rows/>
            </Sheet>

            {rows.result()}
        </SettingsPage>
    }
}

/// What people call the restriction with this id.
fn restriction_name(cfg: &Value, id: &str) -> String {
    cfg.pointer(LIST)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
        .map_or_else(|| id.to_string(), |row| sanitize_name(row_name(row)))
}

/// One common rule: what it is called, and the days and hours it allows.
fn starter(
    name: &'static str,
    allows: &'static str,
    add: impl Fn() + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <li>
            <button type="button" class="device-choice" on:click=move |_| add()>
                <span class="device-choice__name">{name}</span>
                " "
                <span class="device-choice__for">{allows}</span>
                <Icon name="plus" size=18u32/>
            </button>
        </li>
    }
}

/// The hours from `first` to `last`, with a line for none. In a signal of its
/// own, because the names follow the viewer's clock.
fn hour_options(first: u32, last: u32) -> Signal<Vec<Opt>> {
    Signal::derive(move || {
        let hours = (first..=last).map(|hour| Opt::new(hour.to_string(), hour_name(hour)));
        std::iter::once(Opt::new("", "None")).chain(hours).collect()
    })
}

/// The editor of one restriction. A component of its own, so its view compiles
/// inside its own boundary instead of growing the page's type.
#[component]
fn RestrictionForm(draft: Draft, add_open: RwSignal<bool>, rows: ConfigRows) -> impl IntoView {
    let config_json = rows.config;
    // Why it cannot be saved as it is. It is gone when the drawer closes.
    let why = RwSignal::new(String::new());
    Effect::new(move |_| {
        if !add_open.get() {
            why.set(String::new());
        }
    });
    let close = move || {
        draft.reset();
        add_open.set(false);
    };
    let on_save = move |_| match config_json.with_untracked(|cfg| draft.entry(cfg)) {
        Err(reason) => why.set(reason.to_string()),
        Ok(entry) => {
            config_json.update(|cfg| put_restriction(cfg, entry));
            close();
            rows.save();
        }
    };

    // A season this form has no fields for keeps a line of its own.
    let seasons = Signal::derive(move || {
        let mut list: Vec<Opt> = SEASONS.iter().map(|(v, l)| Opt::new(*v, *l)).collect();
        let kind = draft
            .loaded_season
            .with(|season| season.as_ref().and_then(|s| text_of(s, "kind")));
        if let Some(kind) = kind.filter(|kind| list.iter().all(|line| line.value != *kind)) {
            list.push(Opt::new(kind, "Its own dates, kept as they are"));
        }
        list
    });
    let zones = Memo::new(move |_| config_json.with(zone_options));
    let date = move |month: RwSignal<String>, day: RwSignal<String>, first: bool| {
        let (value, on_input) = text_number(day);
        let (month_label, day_label) = if first {
            ("First month", "First day")
        } else {
            ("Last month", "Last day")
        };
        view! {
            <div class="u-grid-two">
                <FormField label=month_label>
                    <Choice value=month options=fixed(MONTHS)/>
                </FormField>
                <FormField label=day_label>
                    <NumberInput value=value on_input=on_input min=1.0 max=31.0 step=1.0/>
                </FormField>
            </div>
        }
    };
    let (per_week, set_per_week) = text_number(draft.days_per_week);
    let (minutes, set_minutes) = text_number(draft.max_minutes);

    view! {
        <div id="restriction-form-panel">
            <FormField label="Name" helptext="Shown as the reason when it stops a run.">
                <input
                    type="text"
                    class="ui-input"
                    placeholder="City summer rules"
                    prop:value=move || draft.name.get()
                    on:input=move |ev| draft.name.set(event_target_value(&ev))
                />
            </FormField>
            <Toggle
                checked=draft.enabled
                label="Switched on"
                helptext="Off keeps it in the list without keeping to it."
            />
            <FormField label="When in the year">
                <Choice value=draft.season options=seasons/>
            </FormField>
            <Show when=move || draft.season.with(|season| season == "date_range")>
                {date(draft.start_month, draft.start_day, true)}
                {date(draft.end_month, draft.end_day, false)}
            </Show>

            <FormPart title="Allowed days" intro="Choose none where the rule does not limit the days.">
                <FormField label="Every house number">
                    <Days value=draft.days name="Every house number"/>
                </FormField>
                <FormField label="Odd house numbers">
                    <Days value=draft.days_odd name="Odd house numbers"/>
                </FormField>
                <FormField label="Even house numbers">
                    <Days value=draft.days_even name="Even house numbers"/>
                </FormField>
                <FormField label="By the date">
                    <Choice value=draft.rotation options=fixed(ROTATIONS)/>
                </FormField>
                <Toggle checked=draft.skip_31st id="restriction-skip-31st" label="Nobody waters on the 31st"/>
                <FormField label="Days per week at most" helptext="Counted from Sunday to Saturday.">
                    <NumberInput value=per_week on_input=set_per_week min=1.0 max=7.0 step=1.0 placeholder="No limit"/>
                </FormField>
            </FormPart>

            <FormPart title="Hours without watering">
                <div class="u-grid-two">
                    <FormField label="From">
                        <Choice value=draft.dry_from options=hour_options(0, 23)/>
                    </FormField>
                    <FormField label="Until">
                        <Choice value=draft.dry_until options=hour_options(1, 24)/>
                    </FormField>
                </div>
            </FormPart>

            <FormPart title="What it holds for">
                <FormField label="Zones" helptext="With none checked, the whole yard.">
                    <Show
                        when=move || zones.with(|zones| !zones.is_empty())
                        fallback=|| view! { <p class="empty-note">"No zones yet."</p> }
                    >
                        <Checks value=draft.zones options=zones name="Zones"/>
                    </Show>
                </FormField>
                <FormField
                    label="Sprinklers it leaves out"
                    helptext="Many areas leave out drip. A pause for the whole yard still stops them."
                >
                    <Checks value=draft.spared options=fixed(SPRINKLERS) name="Sprinklers it leaves out"/>
                </FormField>
                <FormField
                    label="Longest run per zone (minutes)"
                    helptext="The zone\u{2019}s own limit still counts."
                >
                    <NumberInput value=minutes on_input=set_minutes min=1.0 step=1.0 placeholder="No limit"/>
                </FormField>
            </FormPart>

            <FormActions why=why>
                <Button variant="secondary" on_click=Callback::new(move |_| close())>
                    "Cancel"
                </Button>
                <Button variant="primary" on_click=Callback::new(on_save)>
                    {move || if draft.editing.get().is_some() {
                        "Save restriction changes"
                    } else {
                        "Add restriction"
                    }}
                </Button>
            </FormActions>
        </div>
    }
}

/// One restriction in the list. A component of its own for the same reason as
/// the editor.
#[component]
fn RestrictionCard(
    restriction: Value,
    draft: Draft,
    add_open: RwSignal<bool>,
    rows: ConfigRows,
) -> impl IntoView {
    let id = text_of(&restriction, "id").unwrap_or_default();
    let row = row_style("restriction", &id);
    let name = sanitize_name(row_name(&restriction));
    let enabled = restriction
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let subtitle = rule_line(&restriction);
    let facts = rows
        .config
        .with_untracked(|cfg| rule_facts(&restriction, |slug| zone_name(cfg, slug)));
    let (edit_label, delete_label) = (
        format!("Edit restriction {name}"),
        format!("Delete restriction {name}"),
    );
    let id_kv = id.clone();
    let on_edit = move |_| {
        draft.load(&restriction);
        add_open.set(true);
    };
    let on_delete = move |_| rows.delete(LIST, &id);

    view! {
        <li class="settings-card-list__item" style=row>
            <SettingsCard
                icon="ban".into()
                title=name
                subtitle=subtitle
                badges=Box::new(move || view! {
                    {if enabled {
                        view! { <SettingsBadge label="On".into() tone=BadgeTone::Good/> }.into_any()
                    } else {
                        view! { <SettingsBadge label="Off".into() tone=BadgeTone::Muted/> }.into_any()
                    }}
                }.into_any())
                details=Box::new(move || view! {
                    {facts
                        .into_iter()
                        .map(|(label, value)| view! { <SettingsKv label=label value=value/> })
                        .collect_view()}
                    <SettingsKv label="Stored as" value=id_kv/>
                }.into_any())
                actions=Box::new(move || view! {
                    <Button variant="ghost" aria_label=edit_label on_click=Callback::new(on_edit)>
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
mod form_tests {
    use super::*;

    /// What is stored comes back as it was after the editor was opened and
    /// saved without a change, the season it has no fields for included.
    #[test]
    fn a_rule_saved_without_a_change_stays_the_same() {
        let owner = Owner::new();
        owner.set();
        for stored in [
            json!({
                "id": "hoa", "name": "HOA", "enabled": false,
                "effective": { "kind": "date_range", "start_month": 5, "start_day": 1, "end_month": 9, "end_day": 30 },
                "allowed_weekdays_odd": [3, 6], "allowed_weekdays_even": [0, 4],
                "forbidden_hour_start": 22, "forbidden_hour_end": 6, "max_minutes_per_zone": 45,
                "date_parity": "match_address", "skip_31st": true, "max_days_per_week": 2,
                "allowed_weekdays": [1, 3], "exempt_sprinklers": ["drip"], "zones": ["front"],
            }),
            json!({
                "id": "old", "name": "Old", "enabled": true,
                "effective": { "kind": "floating_range", "wraps_year": true },
                "allowed_weekdays_odd": [], "allowed_weekdays_even": [],
                "forbidden_hour_start": null, "forbidden_hour_end": null, "max_minutes_per_zone": null,
            }),
        ] {
            let draft = Draft::new();
            draft.load(&stored);
            assert_eq!(draft.entry(&json!({})).as_ref(), Ok(&stored));
        }
    }

    #[test]
    fn a_new_rule_needs_a_name_and_gets_its_own_id() {
        let owner = Owner::new();
        owner.set();
        let cfg = json!({ "engine": { "watering_restrictions": [{ "id": "city_rules" }] } });
        let draft = Draft::new();
        assert!(draft.entry(&cfg).is_err());
        draft.name.set(" City rules ".into());
        let entry = draft.entry(&cfg).expect("a name is enough");
        assert_eq!(entry["name"], "City rules");
        assert_eq!(entry["id"], "city_rules_2");
    }

    #[test]
    fn hours_without_watering_are_both_or_none() {
        assert_eq!(dry_hours("", ""), Ok((None, None)));
        assert_eq!(dry_hours("10", "16"), Ok((Some(10), Some(16))));
        assert_eq!(dry_hours("0", "24"), Ok((Some(0), Some(24))));
        assert_eq!(dry_hours("22", "6"), Ok((Some(22), Some(6))));
        assert!(dry_hours("10", "").is_err());
        assert!(dry_hours("", "16").is_err());
        assert!(dry_hours("10", "10").is_err());
    }

    #[test]
    fn a_rule_takes_the_place_of_the_one_with_its_id() {
        let mut cfg = json!({});
        put_restriction(&mut cfg, json!({ "id": "a", "name": "A" }));
        put_restriction(&mut cfg, json!({ "id": "b", "name": "B" }));
        put_restriction(&mut cfg, json!({ "id": "a", "name": "A again" }));
        assert_eq!(
            cfg["engine"]["watering_restrictions"],
            json!([{ "id": "a", "name": "A again" }, { "id": "b", "name": "B" }])
        );
    }
}

#[cfg(test)]
mod card_tests {
    use super::{json, rule_facts, rule_line, rule_needs_parity};

    /// The "Two days a week" starter used to trip the alert on every
    /// default install, and the alert was right: the rule was inert. Now
    /// the rule binds on its own and the alert is for rules that cannot.
    #[test]
    fn rows_that_agree_do_not_need_a_parity() {
        let same = json!({
            "allowed_weekdays_odd": [3, 6], "allowed_weekdays_even": [6, 3]
        });
        assert!(!rule_needs_parity(&same));
        let split = json!({
            "allowed_weekdays_odd": [3, 6], "allowed_weekdays_even": [4, 0]
        });
        assert!(rule_needs_parity(&split));
        let by_date = json!({ "date_parity": "match_address" });
        assert!(rule_needs_parity(&by_date));
        let everyone = json!({ "allowed_weekdays": [3, 6] });
        assert!(!rule_needs_parity(&everyone));
    }

    #[test]
    fn a_card_lists_what_the_rule_limits() {
        let rule = json!({
            "effective": { "kind": "date_range", "start_month": 5, "start_day": 1, "end_month": 9, "end_day": 30 },
            "date_parity": "match_address", "skip_31st": true,
            "max_days_per_week": 2, "exempt_sprinklers": ["drip", "mp_rotator"],
            "forbidden_hour_start": 10, "forbidden_hour_end": 16,
            "zones": ["front"]
        });
        assert_eq!(
            rule_facts(&rule, |slug| format!("The {slug}")),
            [
                ("Allowed days", "Any day".to_string()),
                ("Dates", "Odd or even, by house number".to_string()),
                ("The 31st", "Nobody waters".to_string()),
                ("In a week", "At most 2 days".to_string()),
                ("No watering", "10:00 to 16:00".to_string()),
                ("Only for", "The front".to_string()),
                ("Does not hold for", "Drip, MP rotator".to_string()),
                ("When in the year", "May 1 to September 30".to_string()),
            ]
        );
        assert_eq!(
            rule_line(&rule),
            "Any day \u{00b7} no watering 10:00 to 16:00 \u{00b7} May 1 to September 30"
        );
        let split = json!({ "allowed_weekdays_odd": [3, 6], "allowed_weekdays_even": [0, 4] });
        assert_eq!(
            rule_line(&split),
            "Odd Wed, Sat, even Sun, Thu \u{00b7} All year"
        );
    }

    /// A season of its own never reads as all year.
    #[test]
    fn a_season_without_fields_says_so() {
        let rule = json!({ "effective": { "kind": "floating_range" }, "allowed_weekdays": [1] });
        assert_eq!(rule_line(&rule), "Mon \u{00b7} Its own dates");
    }
}

#[cfg(test)]
mod effective_window_tests {
    use super::resolve_effective_window;

    const DATES: (u32, u32, u32, u32) = (3, 1, 11, 1);

    /// The window this form cannot author must survive an edit.
    ///
    /// A southern-hemisphere district states its own seasonal dates. If
    /// the operator renames the rule, or switches it off and on, the
    /// window has to come back byte for byte. Flattening it to all_year
    /// converts a seasonal legal restriction into a permanent one, which
    /// is both wrong and invisible.
    #[test]
    fn a_window_the_form_cannot_author_survives_an_edit() {
        let sydney = serde_json::json!({
            "kind": "floating_range",
            "start": { "month": 10, "weekday": 0, "nth": "first" },
            "end": { "month": 4, "weekday": 0, "nth": "first" },
            "wraps_year": true
        });
        let saved = resolve_effective_window("floating_range", Some(&sydney), DATES);
        assert_eq!(
            saved, sydney,
            "the seasonal window must be preserved exactly"
        );
    }

    /// The windows the form DOES author are still rebuilt from the
    /// controls, so editing them actually works.
    #[test]
    fn the_authored_windows_are_rebuilt_from_the_form() {
        assert_eq!(
            resolve_effective_window("all_year", None, DATES),
            serde_json::json!({ "kind": "all_year" })
        );
        assert_eq!(
            resolve_effective_window("dst_only", None, DATES),
            serde_json::json!({ "kind": "dst_only" })
        );
        let dr = resolve_effective_window("date_range", None, (12, 1, 2, 28));
        assert_eq!(dr["kind"], "date_range");
        assert_eq!(dr["start_month"], 12);
        assert_eq!(dr["end_day"], 28);
    }

    /// Switching a preserved window TO one the form authors must take the
    /// form's answer, not the stale original.
    #[test]
    fn changing_the_kind_uses_the_form_not_the_original() {
        let sydney = serde_json::json!({ "kind": "floating_range", "wraps_year": true });
        let saved = resolve_effective_window("all_year", Some(&sydney), DATES);
        assert_eq!(saved, serde_json::json!({ "kind": "all_year" }));
    }

    /// A brand new rule with an unknown kind and nothing loaded falls
    /// back to something valid rather than writing a broken window.
    #[test]
    fn an_unknown_kind_with_no_original_is_still_valid() {
        assert_eq!(
            resolve_effective_window("something_new", None, DATES),
            serde_json::json!({ "kind": "all_year" })
        );
    }
}
