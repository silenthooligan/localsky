// What the forms share that say where each reading comes from: MQTT topics, a
// webhook or a web address, YoLink and Tuya devices, Home Assistant entities,
// and the calibration of Ecowitt soil channels.
//
// Rows are read out of the source's configuration text and written back into it
// at every change, so the surrounding Save stores them.

use leptos::prelude::*;
use serde_json::Value;

use super::field_map_forms::WEATHER_FIELD_OPTIONS;
use crate::components::ui::{Choice, FormField, Opt};

/// The "Reading" of a soil probe. It exists only in the forms: a soil row is
/// stored with the zone the probe stands in, and becomes that zone's channel.
pub const SOIL_CHOICE: &str = "soil_moisture";

/// The rows of one list in the configuration text. A row has a number of its
/// own, so it keeps its fields, and the cursor in them, while it is edited.
pub struct Rows<T: Send + Sync + 'static> {
    rows: RwSignal<Vec<(u32, T)>>,
    config_text: RwSignal<String>,
    write: fn(&mut Value, &[T]),
    /// The last text written here. A row that is not finished is not written,
    /// so reading our own text back would take it away while it is filled in.
    own: StoredValue<String>,
    next: StoredValue<u32>,
}

impl<T: Send + Sync + 'static> Clone for Rows<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: Send + Sync + 'static> Copy for Rows<T> {}

impl<T: Clone + Default + PartialEq + Send + Sync + 'static> Rows<T> {
    pub fn new(
        config_text: RwSignal<String>,
        read: fn(&Value) -> Vec<T>,
        write: fn(&mut Value, &[T]),
    ) -> Self {
        let parse = move |text: &str| read(&serde_json::from_str(text).unwrap_or(Value::Null));
        let this = Self {
            rows: RwSignal::new(Vec::new()),
            config_text,
            write,
            own: StoredValue::new(String::new()),
            next: StoredValue::new(0),
        };
        this.fill(config_text.with_untracked(|text| parse(text)));
        // The text can change elsewhere: in its own field, by Discard, or by a
        // time filled in from a notice.
        Effect::new(move |_| {
            let text = config_text.get();
            if this.own.with_value(|own| *own == text) {
                return;
            }
            let stored = parse(&text);
            let same = this.rows.with_untracked(|rows| {
                rows.len() == stored.len() && rows.iter().zip(&stored).all(|((_, a), b)| a == b)
            });
            if !same {
                this.fill(stored);
            }
        });
        this
    }

    fn number(self) -> u32 {
        let number = self.next.get_value();
        self.next.set_value(number + 1);
        number
    }

    fn fill(self, stored: Vec<T>) {
        let rows = stored.into_iter().map(|row| (self.number(), row)).collect();
        self.rows.set(rows);
    }

    fn store(self) {
        let rows: Vec<T> = self
            .rows
            .with_untracked(|rows| rows.iter().map(|(_, row)| row.clone()).collect());
        let mut config = self
            .config_text
            .with_untracked(|text| serde_json::from_str(text))
            .unwrap_or_else(|_| serde_json::json!({}));
        (self.write)(&mut config, &rows);
        let text = serde_json::to_string_pretty(&config).unwrap_or_else(|_| "{}".into());
        self.own.set_value(text.clone());
        self.config_text.set(text);
    }

    pub fn numbers(self) -> Vec<u32> {
        self.rows
            .with(|rows| rows.iter().map(|(number, _)| *number).collect())
    }

    pub fn how_many(self) -> usize {
        self.rows.with_untracked(Vec::len)
    }

    /// The row as it is now. It outlives its row for a moment on removal.
    pub fn row(self, number: u32) -> Memo<T> {
        Memo::new(move |_| {
            self.rows.with(|rows| {
                rows.iter()
                    .find(|(n, _)| *n == number)
                    .map(|(_, row)| row.clone())
                    .unwrap_or_default()
            })
        })
    }

    /// Whether a row other than this one is like that.
    pub fn another(self, number: u32, like: impl Fn(&T) -> bool) -> bool {
        self.rows
            .with(|rows| rows.iter().any(|(n, row)| *n != number && like(row)))
    }

    pub fn change(self, number: u32, change: impl FnOnce(&mut T)) {
        self.rows.update(|rows| {
            if let Some((_, row)) = rows.iter_mut().find(|(n, _)| *n == number) {
                change(row);
            }
        });
        self.store();
    }

    pub fn add(self, row: T) {
        let number = self.number();
        self.rows.update(|rows| rows.push((number, row)));
        self.store();
    }

    pub fn remove(self, number: u32) {
        self.rows.update(|rows| rows.retain(|(n, _)| *n != number));
        self.store();
    }
}

/// The value of the list for a stored reading. A configuration written by hand
/// may use the long spelling ("AirTempF" for `air_temp_f`).
pub fn reading_key(stored: &str) -> String {
    let plain = |name: &str| name.replace('_', "").to_ascii_lowercase();
    WEATHER_FIELD_OPTIONS
        .iter()
        .find(|(key, _)| plain(key) == plain(stored))
        .map_or_else(|| stored.to_string(), |(key, _)| (*key).to_string())
}

/// A reading by its name, for the head of its row.
pub fn reading_name(key: &str) -> String {
    let key = reading_key(key);
    if key == SOIL_CHOICE {
        return "Soil moisture".to_string();
    }
    WEATHER_FIELD_OPTIONS
        .iter()
        .find(|(k, _)| *k == key)
        .map_or(key.clone(), |(_, name)| (*name).to_string())
}

/// What the head of a soil row says: the zone the probe stands in, once known.
pub fn soil_name(zone: &str, zones: &[(String, String)]) -> String {
    match zones.iter().find(|(slug, _)| slug == zone) {
        Some((_, name)) => format!("Soil moisture, {name}"),
        None => "Soil moisture".to_string(),
    }
}

/// Every reading a row can be, soil moisture first where the kind has it.
pub fn readings(with_soil: bool) -> Vec<Opt> {
    with_soil
        .then(|| Opt::new(SOIL_CHOICE, "Soil moisture"))
        .into_iter()
        .chain(WEATHER_FIELD_OPTIONS.iter().map(|(k, n)| Opt::new(*k, *n)))
        .collect()
}

/// One of a metric unit in the unit LocalSky keeps.
const MI_PER_KM: f64 = 1.0 / crate::units::KM_PER_MI;
const IN_PER_MM: f64 = 1.0 / crate::units::MM_PER_IN;
const MPH_PER_MS: f64 = 1.0 / crate::units::MS_PER_MPH;
const INHG_PER_HPA: f64 = 1.0 / crate::units::HPA_PER_INHG;
const MPH_PER_KN: f64 = crate::units::KPH_PER_KN / crate::units::KM_PER_MI;
const GAL_PER_L: f64 = 1.0 / crate::units::L_PER_GAL;

/// What a device may report a reading in, and the factor and amount that turn
/// it into the unit LocalSky keeps. The first is that unit itself.
pub fn reported_units(reading: &str) -> &'static [(&'static str, f64, f64)] {
    match reading {
        "air_temp_f" | "dew_point_f" => &[
            ("\u{b0}F", 1.0, 0.0),
            ("\u{b0}C", crate::units::F_PER_C, crate::units::F_AT_0C),
        ],
        "wind_mph" | "wind_gust_mph" => &[
            ("mph", 1.0, 0.0),
            ("km/h", MI_PER_KM, 0.0),
            ("m/s", MPH_PER_MS, 0.0),
            ("knots", MPH_PER_KN, 0.0),
        ],
        "pressure_in_hg" => &[("inHg", 1.0, 0.0), ("hPa or mbar", INHG_PER_HPA, 0.0)],
        "rain_today_in" => &[("inches", 1.0, 0.0), ("mm", IN_PER_MM, 0.0)],
        "rain_intensity_in_hr" => &[("inches an hour", 1.0, 0.0), ("mm an hour", IN_PER_MM, 0.0)],
        "lightning_distance_mi" => &[("miles", 1.0, 0.0), ("km", MI_PER_KM, 0.0)],
        "et0_today" => &[("mm", 1.0, 0.0), ("inches", crate::units::MM_PER_IN, 0.0)],
        "flow_gpm" => &[
            ("gallons a minute", 1.0, 0.0),
            ("liters a minute", GAL_PER_L, 0.0),
        ],
        "flow_total_gal_today" => &[
            ("gallons", 1.0, 0.0),
            ("liters", GAL_PER_L, 0.0),
            ("m\u{b3}", 1000.0 * GAL_PER_L, 0.0),
        ],
        "rh_pct" | "leaf_wetness_pct" | SOIL_CHOICE => &[("%", 1.0, 0.0), ("0 to 1", 100.0, 0.0)],
        "solar_w_m2" => &[("W/m\u{b2}", 1.0, 0.0)],
        "illuminance" => &[("lux", 1.0, 0.0)],
        "wind_bearing_deg" => &[("degrees", 1.0, 0.0)],
        _ => &[("the number itself", 1.0, 0.0)],
    }
}

/// How the number of a row is turned into LocalSky's unit.
#[derive(Clone, Debug, PartialEq)]
pub struct Scale {
    pub factor: f64,
    pub add: f64,
    /// A person asked to type the factor. Never stored.
    pub by_hand: bool,
}

impl Default for Scale {
    fn default() -> Self {
        Self {
            factor: 1.0,
            add: 0.0,
            by_hand: false,
        }
    }
}

const BY_HAND: &str = "by_hand";

impl Scale {
    pub fn read(mapping: &Value) -> Self {
        let number = |key: &str| mapping.get(key).and_then(Value::as_f64);
        Self {
            factor: number("scale").unwrap_or(1.0),
            add: number("offset").unwrap_or(0.0),
            by_hand: false,
        }
    }

    /// The unit it stands for. Factors people typed before there was a list are
    /// rounded (0.03937 for mm), so close is the same.
    pub fn unit(&self, reading: &str) -> &'static str {
        if self.by_hand {
            return BY_HAND;
        }
        reported_units(reading)
            .iter()
            .find(|(_, factor, add)| {
                (self.factor - factor).abs() <= factor.abs() * 0.002
                    && (self.add - add).abs() < 0.01
            })
            .map_or(BY_HAND, |(name, ..)| name)
    }

    /// The same number read as another reading: a factor from the list belongs
    /// to the reading it was chosen for, one typed by hand stays.
    pub fn moved(&self, from: &str, to: &str) -> Self {
        let listed = self.unit(from);
        if listed == BY_HAND || reported_units(to).iter().any(|(name, ..)| *name == listed) {
            return self.clone();
        }
        Self::default()
    }

    fn choose(&self, reading: &str, unit: &str) -> Self {
        match reported_units(reading).iter().find(|(n, ..)| *n == unit) {
            Some((_, factor, add)) => Self {
                factor: *factor,
                add: *add,
                by_hand: false,
            },
            None => Self {
                by_hand: true,
                ..self.clone()
            },
        }
    }
}

/// A list's own signal that follows the row, for `Choice`.
fn following(value: Signal<String>) -> RwSignal<String> {
    let own = RwSignal::new(value.get_untracked());
    Effect::new(move |_| {
        let now = value.get();
        if own.with_untracked(|own| *own != now) {
            own.set(now);
        }
    });
    own
}

/// What the row measures.
#[component]
pub fn ReadingField(
    #[prop(into)] value: Signal<String>,
    options: Vec<Opt>,
    on_change: Callback<String>,
) -> impl IntoView {
    view! {
        <FormField label="Reading">
            <Choice value=following(value) options=Signal::stored(options) on_change=on_change/>
        </FormField>
    }
}

/// The zone a soil probe stands in.
#[component]
pub fn ProbeZoneField(
    #[prop(into)] value: Signal<String>,
    zone_slugs: Memo<Vec<(String, String)>>,
    /// The row is filled in otherwise and still has no zone.
    #[prop(into)]
    problem: Signal<Option<String>>,
    on_change: Callback<String>,
) -> impl IntoView {
    let options = Signal::derive(move || {
        super::zone_select_options(zone_slugs.get(), &value.get())
            .into_iter()
            .map(|(slug, name, _)| Opt::new(slug, name))
            .collect::<Vec<_>>()
    });
    view! {
        <FormField label="Zone" error=problem>
            <Choice value=following(value) options=options on_change=on_change/>
        </FormField>
    }
}

/// One line of text of a row.
///
/// A row without its topic, its device or its channel is not stored. The field
/// says so when it was left empty, and at once when the rest of the row is
/// there (`needed`).
#[component]
pub fn RowText(
    #[prop(into)] label: String,
    #[prop(into, optional)] helptext: String,
    #[prop(into)] placeholder: String,
    #[prop(into)] value: Signal<String>,
    /// Given for a field the row cannot do without: whether the rest is there.
    #[prop(into, optional)]
    needed: Option<Signal<bool>>,
    on_input: Callback<String>,
) -> impl IntoView {
    let left = RwSignal::new(false);
    let problem = Signal::derive(move || {
        let missing = needed.is_some_and(|rest| rest.get() || left.get());
        (missing && value.with(|text| text.trim().is_empty()))
            .then(|| "Without this the entry is not saved.".to_string())
    });
    view! {
        <FormField label=label helptext=helptext error=problem>
            <input
                type="text"
                class="ui-input"
                autocomplete="off"
                spellcheck="false"
                placeholder=placeholder
                prop:value=move || value.get()
                on:input=move |ev| on_input.run(event_target_value(&ev))
                on:blur=move |_| left.set(true)
            />
        </FormField>
    }
}

/// The unit the device reports in, with the factor to type for any other.
#[component]
pub fn UnitFields(
    /// The reading, as the list has it.
    #[prop(into)]
    reading: Signal<String>,
    #[prop(into)] scale: Signal<Scale>,
    on_change: Callback<Scale>,
) -> impl IntoView {
    let unit = Signal::derive(move || scale.get().unit(&reading.get()).to_string());
    let options = Signal::derive(move || {
        reported_units(&reading.get())
            .iter()
            .map(|(name, ..)| Opt::new(*name, *name))
            .chain([Opt::new(BY_HAND, "Another unit")])
            .collect::<Vec<_>>()
    });
    let by_hand = Memo::new(move |_| unit.get() == BY_HAND);
    let number = move |label: &'static str, read: fn(&Scale) -> f64, write: fn(&mut Scale, f64)| {
        view! {
            <FormField label=label>
                <input
                    type="number"
                    class="ui-input"
                    step="any"
                    prop:value=move || scale.with(read).to_string()
                    on:input=move |ev| {
                        if let Ok(v) = event_target_value(&ev).parse::<f64>() {
                            let mut next = scale.get_untracked();
                            next.by_hand = true;
                            write(&mut next, v);
                            on_change.run(next);
                        }
                    }
                />
            </FormField>
        }
    };
    view! {
        <FormField label="The device reports it in">
            <Choice
                value=following(unit)
                options=options
                on_change=Callback::new(move |picked: String| {
                    on_change.run(scale.get_untracked().choose(&reading.get_untracked(), &picked));
                })
            />
        </FormField>
        <Show when=move || by_hand.get()>
            {number("Multiply by", |s| s.factor, |s, v| s.factor = v)}
            {number("Then add", |s| s.add, |s, v| s.add = v)}
        </Show>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_is_known_by_its_factor() {
        let read = |scale: f64, offset: f64| {
            Scale::read(&serde_json::json!({ "scale": scale, "offset": offset }))
        };
        assert_eq!(read(1.0, 0.0).unit("air_temp_f"), "\u{b0}F");
        assert_eq!(read(1.8, 32.0).unit("air_temp_f"), "\u{b0}C");
        // As the form suggested it before there was a list.
        assert_eq!(read(0.03937, 0.0).unit("rain_today_in"), "mm");
        assert_eq!(read(0.6214, 0.0).unit("wind_mph"), "km/h");
        assert_eq!(read(0.1, 0.0).unit("air_temp_f"), BY_HAND);
        assert_eq!(Scale::read(&serde_json::json!({})), Scale::default());
    }

    #[test]
    fn choosing_a_unit_sets_the_factor_and_by_hand_keeps_it() {
        let celsius = Scale::default().choose("air_temp_f", "\u{b0}C");
        assert_eq!((celsius.factor, celsius.add), (1.8, 32.0));
        let typed = celsius.choose("air_temp_f", BY_HAND);
        assert_eq!((typed.factor, typed.add, typed.by_hand), (1.8, 32.0, true));
        assert_eq!(typed.unit("air_temp_f"), BY_HAND);
    }

    /// Celsius chosen for a temperature must not turn a wind of 10 into 50.
    #[test]
    fn a_factor_from_the_list_does_not_follow_to_another_reading() {
        let celsius = Scale::default().choose("air_temp_f", "\u{b0}C");
        assert_eq!(celsius.moved("air_temp_f", "wind_mph"), Scale::default());
        assert_eq!(celsius.moved("air_temp_f", "dew_point_f"), celsius);
        let typed = Scale {
            factor: 0.1,
            add: 0.0,
            by_hand: false,
        };
        assert_eq!(typed.moved("air_temp_f", "wind_mph"), typed);
    }

    /// Every reading offers its own unit first, and no two units of one
    /// reading can be taken for each other.
    #[test]
    fn every_reading_has_units_that_tell_apart() {
        for (reading, _) in WEATHER_FIELD_OPTIONS {
            let units = reported_units(reading);
            assert_eq!((units[0].1, units[0].2), (1.0, 0.0), "{reading}");
            for (name, factor, add) in units {
                let scale = Scale {
                    factor: *factor,
                    add: *add,
                    by_hand: false,
                };
                assert_eq!(scale.unit(reading), *name, "{reading}");
            }
        }
    }

    #[test]
    fn a_stored_reading_is_found_in_both_spellings() {
        assert_eq!(reading_key("AirTempF"), "air_temp_f");
        assert_eq!(reading_key("rh_pct"), "rh_pct");
        assert_eq!(reading_key("RainLastMinIn"), "RainLastMinIn");
        assert_eq!(reading_name("WindGustMph"), "Wind gusts");
    }
}
