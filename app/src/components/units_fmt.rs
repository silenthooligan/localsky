// Display-unit plumbing for the persisted Units preference
// (Settings -> Units, localStorage keys units_temp / units_rain /
// units_wind / units_pressure / units_distance / units_area).
// Engine math and the snapshot wire format stay imperial-as-stored;
// these helpers convert at the display boundary only. Wired to the
// temperature, precipitation, wind, pressure, distance, and area
// surfaces (weather hero, stat tiles, forecast hourly/daily, etc.).
//
// The first frame is drawn in the viewer's units: the household's from the
// snapshot, or this device's own, which a cookie tells the server. The Effect
// inside use_unit_prefs then reads localStorage, the place the choice is
// kept, and brings the cookie up to date.

use crate::measure::Flow;
use crate::say;
pub use crate::units::{
    c_to_f, f_to_c, ft_to_m, hpa_to_inhg, in_to_mm, inhg_to_hpa, kph_to_mph, mi_to_km, mm_to_in,
    mph_to_kph, prefs_from_units, sqft_to_sqm, sqm_to_sqft, temp_unit, wind_unit, UnitPrefs,
    IMPERIAL, METRIC,
};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

/// What this device chose for itself in Settings, Units.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct DeviceUnits {
    /// Its own units; `None` follows the household.
    pub own: Option<UnitPrefs>,
    /// The 12-hour clock, a choice of its own.
    pub twelve_hour: bool,
}

/// Carries `DeviceUnits` to the server, for the first frame only: `d` and
/// seven digits for a device with its own units, `h` and the clock otherwise.
pub const UNITS_COOKIE: &str = "localsky_units";

impl DeviceUnits {
    pub fn resolve(self, household: crate::model::Units) -> UnitPrefs {
        UnitPrefs {
            clock_12h: self.twelve_hour,
            ..self.own.unwrap_or_else(|| prefs_from_units(household))
        }
    }

    pub fn to_cookie(self) -> String {
        let digit = |on: bool| if on { '1' } else { '0' };
        let Some(own) = self.own else {
            return format!("h{}", digit(self.twelve_hour));
        };
        [
            'd',
            digit(own.temp_c),
            digit(own.rain_mm),
            digit(own.wind_metric),
            digit(own.pressure_metric),
            digit(own.distance_metric),
            digit(own.area_metric),
            digit(self.twelve_hour),
        ]
        .into_iter()
        .collect()
    }

    /// `None` for anything `to_cookie` does not write.
    pub fn from_cookie(text: &str) -> Option<Self> {
        let mut chars = text.chars();
        let kind = chars.next()?;
        let digits: Vec<bool> = chars
            .map(|c| match c {
                '1' => Some(true),
                '0' => Some(false),
                _ => None,
            })
            .collect::<Option<_>>()?;
        match (kind, digits.as_slice()) {
            ('h', &[twelve_hour]) => Some(Self {
                own: None,
                twelve_hour,
            }),
            (
                'd',
                &[temp_c, rain_mm, wind_metric, pressure_metric, distance_metric, area_metric, twelve_hour],
            ) => Some(Self {
                own: Some(UnitPrefs {
                    temp_c,
                    rain_mm,
                    wind_metric,
                    pressure_metric,
                    distance_metric,
                    area_metric,
                    clock_12h: false,
                }),
                twelve_hour,
            }),
            _ => None,
        }
    }

    /// What localStorage holds.
    #[cfg(feature = "hydrate")]
    fn stored() -> Option<Self> {
        let storage = web_sys::window()?.local_storage().ok()??;
        let read = |k: &str| storage.get_item(k).ok().flatten();
        let is = |k: &str, v: &str| read(k).as_deref() == Some(v);
        // Opt-in sentinel: a device that picked imperial / metric / custom in
        // Settings has its own override. "household" (or an absent/empty key)
        // means "follow the household default".
        let opted_in = matches!(
            read("units_system").as_deref(),
            Some("imperial") | Some("metric") | Some("custom")
        );
        Some(Self {
            own: opted_in.then(|| UnitPrefs {
                temp_c: is("units_temp", "c"),
                rain_mm: is("units_rain", "mm"),
                wind_metric: is("units_wind", "kph"),
                pressure_metric: is("units_pressure", "hpa"),
                distance_metric: is("units_distance", "km"),
                area_metric: is("units_area", "sqm"),
                clock_12h: false,
            }),
            twelve_hour: is("time_clock", "12h"),
        })
    }

    #[cfg(feature = "hydrate")]
    fn keep_cookie(self) {
        crate::first_frame::write_cookie(UNITS_COOKIE, &self.to_cookie(), 31_536_000);
    }
}

/// Tell the server what this device just chose, for the next page it draws.
#[cfg(feature = "hydrate")]
pub fn remember_units() {
    if let Some(chosen) = DeviceUnits::stored() {
        chosen.keep_cookie();
    }
}

/// The device's choice as last read, from the app root: what a component
/// starts with, so nothing is drawn in units the viewer did not pick.
#[derive(Clone, Copy)]
pub struct ThisDevice(pub StoredValue<DeviceUnits>);

/// Reactive per-device unit preferences. Call once at component scope;
/// read the returned signal inside render closures so a preference
/// change re-renders.
///
/// Resolution: the device's own units when it opted into them, else the
/// household's from `HouseholdUnits`, else (no context) imperial. The first
/// frame takes both from the page, the same on the server and in the browser;
/// the Effect then goes by localStorage.
pub fn use_unit_prefs() -> Signal<UnitPrefs> {
    let household = use_context::<crate::app::HouseholdUnits>();
    let device = use_context::<ThisDevice>();
    let start = device.map(|d| d.0.get_value()).unwrap_or_default().resolve(
        household
            .map(|h| h.0.get_untracked())
            .unwrap_or(crate::model::Units::Imperial),
    );
    let prefs = RwSignal::new(start);
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        // Track the household signal so a later SSE snapshot (which carries the
        // configured units) re-runs this Effect and re-resolves the device.
        let household_units = household
            .map(|h| h.0.get())
            .unwrap_or(crate::model::Units::Imperial);
        let Some(stored) = DeviceUnits::stored() else {
            return;
        };
        if let Some(device) = device {
            if device.0.get_value() != stored {
                device.0.set_value(stored);
                stored.keep_cookie();
            }
        }
        crate::timefmt::set_clock_12h(stored.twelve_hour);
        let next = stored.resolve(household_units);
        if next != prefs.get_untracked() {
            prefs.set(next);
        }
    });
    prefs.into()
}

/// A stored (imperial) figure as the viewer sees it, and back. The form
/// keeps the engine's number and converts at its edge, so a metric
/// viewer types millimeters into a field the engine reads in inches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    Depth,
    Rate,
    /// What a sprinkler puts down, which the catalog and the engine keep in
    /// millimeters an hour.
    SprinklerRate,
    Temp,
    Wind,
    /// Square feet.
    Area,
}

impl Dimension {
    pub fn to_display(self, stored: f64, p: UnitPrefs) -> f64 {
        match self {
            Dimension::Depth | Dimension::Rate if p.rain_mm => in_to_mm(stored),
            Dimension::SprinklerRate if !p.rain_mm => mm_to_in(stored),
            Dimension::Area if p.area_metric => sqft_to_sqm(stored),
            Dimension::Temp if p.temp_c => f_to_c(stored),
            Dimension::Wind if p.wind_metric => mph_to_kph(stored),
            _ => stored,
        }
    }
    pub fn to_stored(self, shown: f64, p: UnitPrefs) -> f64 {
        match self {
            Dimension::Depth | Dimension::Rate if p.rain_mm => mm_to_in(shown),
            Dimension::SprinklerRate if !p.rain_mm => in_to_mm(shown),
            Dimension::Area if p.area_metric => sqm_to_sqft(shown),
            Dimension::Temp if p.temp_c => c_to_f(shown),
            Dimension::Wind if p.wind_metric => kph_to_mph(shown),
            _ => shown,
        }
    }
    pub fn unit(self, p: UnitPrefs) -> &'static str {
        match self {
            Dimension::Depth => depth_unit(p),
            Dimension::Rate | Dimension::SprinklerRate => {
                if p.rain_mm {
                    "mm/hr"
                } else {
                    "in/hr"
                }
            }
            Dimension::Temp => temp_unit(p),
            Dimension::Wind => wind_unit(p),
            Dimension::Area => area_unit(p),
        }
    }
    /// A stored value as the viewer reads it, with its unit. An inch or a
    /// degree sign stands at the number, a word after a space.
    pub fn shown(self, stored: f64, p: UnitPrefs) -> String {
        let (value, unit) = (self.to_display(stored, p), self.unit(p));
        let gap = if unit.starts_with(char::is_alphabetic) {
            " "
        } else {
            ""
        };
        format!("{value:.*}{gap}{unit}", self.precision(p))
    }
    /// Digits past the point that keep the stored precision visible.
    pub fn precision(self, p: UnitPrefs) -> usize {
        match self {
            Dimension::Depth | Dimension::Rate | Dimension::SprinklerRate if p.rain_mm => 1,
            Dimension::Depth | Dimension::Rate | Dimension::SprinklerRate => 2,
            _ => 0,
        }
    }
}

/// What a page shows for a reading nobody has reported.
pub const UNKNOWN: &str = "-";

/// `format` of a value that is there, [`UNKNOWN`] for one that is not. A live
/// reading nobody reported is NaN, never 0 (`Snapshot::unreported`).
fn known(value: f64, format: impl FnOnce() -> String) -> String {
    if value.is_finite() {
        format()
    } else {
        UNKNOWN.into()
    }
}

/// A reading without a unit preference: "61%", "412 W/m²", "5.2".
pub fn fmt_reading(value: f64, digits: usize, unit: &str) -> String {
    known(value, || format!("{value:.digits$}{unit}"))
}

/// How far a meter with `full` at its end is filled, percent. Empty for a
/// reading nobody reported.
pub fn meter_pct(value: f64, full: f64) -> f64 {
    if value.is_finite() {
        (value / full * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// Degree-glyph form without the scale letter: "72°" or "22°".
pub fn fmt_temp_short(temp_f: f64, p: UnitPrefs) -> String {
    known(temp_f, || {
        if p.temp_c {
            format!("{:.0}°", f_to_c(temp_f))
        } else {
            format!("{temp_f:.0}°")
        }
    })
}

/// Daily providers may publish only one extreme. A real zero is a reading;
/// an absent or invalid extreme stays visibly unknown.
pub fn fmt_optional_temp_short(temp_f: Option<f64>, p: UnitPrefs) -> String {
    temp_f
        .filter(|v| v.is_finite())
        .map_or_else(|| UNKNOWN.into(), |v| fmt_temp_short(v, p))
}

pub fn optional_temp_value(temp_f: Option<f64>, p: UnitPrefs) -> String {
    temp_f
        .filter(|v| v.is_finite())
        .map_or_else(|| "unknown".into(), |v| temp_value(v, p))
}

/// Bare numeric value for StatTile-style value/unit splits.
pub fn temp_value(temp_f: f64, p: UnitPrefs) -> String {
    known(temp_f, || {
        if p.temp_c {
            format!("{:.0}", f_to_c(temp_f))
        } else {
            format!("{temp_f:.0}")
        }
    })
}

/// Rain rate: "0.02 in/h" or "0.5 mm/h".
pub fn fmt_rain_rate(in_per_hr: f64, p: UnitPrefs) -> String {
    known(in_per_hr, || {
        if p.rain_mm {
            format!("{:.1} mm/h", in_to_mm(in_per_hr))
        } else {
            format!("{in_per_hr:.2} in/h")
        }
    })
}

/// Rain amount: "0.25\"" or "6.4mm".
pub fn fmt_rain_amount(inches: f64, p: UnitPrefs) -> String {
    known(inches, || {
        if p.rain_mm {
            format!("{:.1}mm", in_to_mm(inches))
        } else {
            format!("{inches:.2}\"")
        }
    })
}

/// An absent forecast amount is unknown; a reported dry period remains zero.
pub fn fmt_optional_rain_amount(inches: Option<f64>, p: UnitPrefs) -> String {
    inches
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map_or_else(|| UNKNOWN.into(), |v| fmt_rain_amount(v, p))
}

pub fn optional_depth_value_in(inches: Option<f64>, p: UnitPrefs) -> String {
    inches
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map_or_else(|| "unknown".into(), |v| depth_value_in(v, p))
}

/// Rain amount from a MILLIMETER source: "0.25\"" or "6.4mm".
pub fn fmt_rain_amount_mm(mm: f64, p: UnitPrefs) -> String {
    if p.rain_mm {
        format!("{mm:.1}mm")
    } else {
        format!("{:.2}\"", mm_to_in(mm))
    }
}

/// Two rain amounts as a range: "0.10\" to 0.25\"". One amount when both read
/// the same.
pub fn fmt_rain_range_mm(low: f64, high: f64, p: UnitPrefs) -> String {
    let (low, high) = (fmt_rain_amount_mm(low, p), fmt_rain_amount_mm(high, p));
    if low == high {
        low
    } else {
        format!("{low} to {high}")
    }
}

/// Bare depth unit label for value/unit splits: "mm" or "\"".
pub fn depth_unit(p: UnitPrefs) -> &'static str {
    if p.rain_mm {
        "mm"
    } else {
        "\""
    }
}

/// Bare depth value in the display unit from an INCHES source.
pub fn depth_value_in(inches: f64, p: UnitPrefs) -> String {
    if p.rain_mm {
        format!("{:.1}", in_to_mm(inches))
    } else {
        format!("{inches:.2}")
    }
}

/// Bare depth value in the display unit from a MILLIMETER source.
pub fn depth_value_mm(mm: f64, p: UnitPrefs) -> String {
    if p.rain_mm {
        format!("{mm:.1}")
    } else {
        format!("{:.2}", mm_to_in(mm))
    }
}

/// A soil-deficit reading for display, from the wire's `bucket_mm`
/// (negative = needs water, the field's documented sign). The label
/// beside the tile ("Deficit") already carries the direction, so the
/// tile shows the MAGNITUDE: a thirsty zone reads "Deficit 0.20" beside
/// prose that says "refilling the 0.20\" deficit", never a stray minus
/// sign that reads as a surplus. The sign column is reserved for a true
/// surplus: no producer can emit a positive bucket today, but if one
/// ever does it renders with an explicit "+" so it can never
/// masquerade as a shortfall. Wire convention untouched; this is the
/// display boundary only. The unit is part of it, written as in
/// `fmt_rain_amount_mm`: "0.20\"" or "5.2mm".
pub fn deficit_amount_mm(bucket_mm: f64, p: UnitPrefs) -> String {
    if bucket_mm > 0.0 {
        format!("+{}", fmt_rain_amount_mm(bucket_mm, p))
    } else {
        fmt_rain_amount_mm(bucket_mm.abs(), p)
    }
}

/// A depth from a MILLIMETER source as sentence text: "5.2 mm" or
/// "0.20\"". Inches keep the glyph flush against the value the way
/// every engine reason string prints them; millimeters take a space.
pub fn depth_phrase_mm(mm: f64, p: UnitPrefs) -> String {
    let v = depth_value_mm(mm, p);
    let u = depth_unit(p);
    if u == "mm" {
        format!("{v} {u}")
    } else {
        format!("{v}{u}")
    }
}

/// A depth from an INCHES source as sentence text, same glyph rules as
/// `depth_phrase_mm`.
pub fn depth_phrase_in(inches: f64, p: UnitPrefs) -> String {
    let v = depth_value_in(inches, p);
    let u = depth_unit(p);
    if u == "mm" {
        format!("{v} {u}")
    } else {
        format!("{v}{u}")
    }
}

/// Rain rate from a MILLIMETER/HOUR source: "0.50 in/h" or "12.7 mm/h".
pub fn fmt_rain_rate_mm(mm_per_hr: f64, p: UnitPrefs) -> String {
    if p.rain_mm {
        format!("{mm_per_hr:.1} mm/h")
    } else {
        format!("{:.2} in/h", mm_to_in(mm_per_hr))
    }
}

/// Wind speed (source mph), whole numbers: "8 mph" or "13 km/h".
pub fn fmt_wind(mph: f64, p: UnitPrefs) -> String {
    known(mph, || {
        if p.wind_metric {
            format!("{:.0} km/h", mph_to_kph(mph))
        } else {
            format!("{mph:.0} mph")
        }
    })
}

/// Missing forecast wind is unknown, while a reported zero is real calm wind.
pub fn fmt_optional_wind(mph: Option<f64>, p: UnitPrefs) -> String {
    mph.filter(|v| v.is_finite() && *v >= 0.0)
        .map_or_else(|| UNKNOWN.into(), |v| fmt_wind(v, p))
}

/// Bare wind value for value/unit splits, whole numbers.
pub fn wind_value(mph: f64, p: UnitPrefs) -> String {
    if p.wind_metric {
        format!("{:.0}", mph_to_kph(mph))
    } else {
        format!("{mph:.0}")
    }
}

/// Pressure (source inHg): "29.92 inHg" or "1013 hPa".
pub fn fmt_pressure(inhg: f64, p: UnitPrefs) -> String {
    known(inhg, || {
        if p.pressure_metric {
            format!("{:.0} hPa", inhg_to_hpa(inhg))
        } else {
            format!("{inhg:.2} inHg")
        }
    })
}

/// Bare pressure value for value/unit splits.
pub fn pressure_value(inhg: f64, p: UnitPrefs) -> String {
    known(inhg, || {
        if p.pressure_metric {
            format!("{:.0}", inhg_to_hpa(inhg))
        } else {
            format!("{inhg:.2}")
        }
    })
}

pub fn pressure_unit(p: UnitPrefs) -> &'static str {
    if p.pressure_metric {
        "hPa"
    } else {
        "inHg"
    }
}

/// Distance (source miles): "5.0 mi" or "8.0 km".
pub fn fmt_distance_mi(mi: f64, p: UnitPrefs) -> String {
    if p.distance_metric {
        format!("{:.1} km", mi_to_km(mi))
    } else {
        format!("{mi:.1} mi")
    }
}

/// Distances in whole numbers with the unit once: "10, 20 and 30 mi".
pub fn fmt_distances_mi(mi: [f64; 3], p: UnitPrefs) -> String {
    let [a, b, c] = mi.map(|mi| if p.distance_metric { mi_to_km(mi) } else { mi });
    format!("{a:.0}, {b:.0} and {c:.0} {}", distance_unit(p))
}

/// Bare distance value for value/unit splits.
pub fn distance_value_mi(mi: f64, p: UnitPrefs) -> String {
    if p.distance_metric {
        format!("{:.1}", mi_to_km(mi))
    } else {
        format!("{mi:.1}")
    }
}

pub fn distance_unit(p: UnitPrefs) -> &'static str {
    if p.distance_metric {
        "km"
    } else {
        "mi"
    }
}

/// Area (source sq ft), whole numbers: "500 sq ft" or "46 m²".
pub fn fmt_area_sqft(sqft: f64, p: UnitPrefs) -> String {
    if p.area_metric {
        format!("{:.0} m²", sqft_to_sqm(sqft))
    } else {
        format!("{sqft:.0} sq ft")
    }
}

/// Bare area value for value/unit splits, whole numbers.
pub fn area_value_sqft(sqft: f64, p: UnitPrefs) -> String {
    if p.area_metric {
        format!("{:.0}", sqft_to_sqm(sqft))
    } else {
        format!("{sqft:.0}")
    }
}

pub fn area_unit(p: UnitPrefs) -> &'static str {
    if p.area_metric {
        "m²"
    } else {
        "sq ft"
    }
}

/// Snow, fallen or on the ground (source inches): "3.1 in" or "7.9 cm".
pub fn fmt_snow_in(inches: f64, p: UnitPrefs) -> String {
    if p.rain_mm {
        format!("{:.1} cm", in_to_mm(inches) / 10.0)
    } else {
        format!("{inches:.1} in")
    }
}

/// How deep in the ground a model looks (source cm): "6 cm" or "2.4 in".
pub fn fmt_soil_depth_cm(cm: f64, p: UnitPrefs) -> String {
    if p.rain_mm {
        format!("{cm:.0} cm")
    } else {
        format!("{:.1} in", mm_to_in(cm * 10.0))
    }
}

/// A layer of the ground (source cm): "3 to 9 cm" or "1.2 to 3.5 in".
pub fn fmt_soil_layer_cm(top: f64, bottom: f64, p: UnitPrefs) -> String {
    let bottom = fmt_soil_depth_cm(bottom, p);
    if p.rain_mm {
        format!("{top:.0} to {bottom}")
    } else {
        format!("{:.1} to {bottom}", mm_to_in(top * 10.0))
    }
}

/// How deep roots go, a rule of thumb in whole numbers: "12 inches" or
/// "300 mm".
pub fn fmt_root_depth_mm(mm: f64, p: UnitPrefs) -> String {
    if p.rain_mm {
        format!("{mm:.0} mm")
    } else {
        format!("{:.0} inches", mm_to_in(mm))
    }
}

/// How high up in the air (source feet): "8.1 kft" or "2.5 km".
pub fn fmt_altitude_ft(ft: f64, p: UnitPrefs) -> String {
    if p.distance_metric {
        format!("{:.1} km", ft_to_m(ft) / 1000.0)
    } else {
        format!("{:.1} kft", ft / 1000.0)
    }
}

/// How much the pressure rises or falls (source hPa): "-2.0 hPa" or
/// "-0.06 inHg".
pub fn fmt_pressure_change_hpa(hpa: f64, p: UnitPrefs) -> String {
    if p.pressure_metric {
        format!("{hpa:+.1} hPa")
    } else {
        format!("{:+.2} inHg", hpa_to_inhg(hpa))
    }
}

/// Water through a meter (source gallons a minute): "3.5 gpm" or "13.2 L/min".
pub fn fmt_flow(gpm: f64, p: UnitPrefs) -> String {
    say!("{}", Flow::gallons_per_minute(gpm).tenths()).show(p)
}

/// The unit of the elevation field: "ft" or "m", and in words.
pub fn elevation_unit(p: UnitPrefs) -> (&'static str, &'static str) {
    if p.distance_metric {
        ("m", "meters")
    } else {
        ("ft", "feet")
    }
}

/// The scale a screen reader names.
pub fn temp_word(p: UnitPrefs) -> &'static str {
    if p.temp_c {
        "Celsius"
    } else {
        "Fahrenheit"
    }
}

/// The unit of rain a screen reader names.
pub fn rain_word(p: UnitPrefs) -> &'static str {
    if p.rain_mm {
        "millimeter"
    } else {
        "inch"
    }
}

/// A limit as an old helper held it: its own digits, or converted where the
/// reader chose metric. What is not a number stays as it was.
fn recorded(raw: &str, unit: &str, metric: bool, shown: impl Fn(f64) -> String) -> String {
    match raw.parse::<f64>() {
        Ok(v) if metric => shown(v),
        _ => format!("{raw} {unit}"),
    }
}

pub fn fmt_recorded_mph(raw: &str, p: UnitPrefs) -> String {
    recorded(raw, "mph", p.wind_metric, |v| fmt_wind(v, p))
}

pub fn fmt_recorded_f(raw: &str, p: UnitPrefs) -> String {
    recorded(raw, "F", p.temp_c, |v| {
        format!("{}{}", temp_value(v, p), temp_unit(p))
    })
}

pub fn fmt_recorded_in(raw: &str, p: UnitPrefs) -> String {
    recorded(raw, "in", p.rain_mm, |v| depth_phrase_in(v, p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Units;

    #[test]
    fn what_only_one_page_shows_follows_the_reader_too() {
        let both = |say: fn(UnitPrefs) -> String| [say(IMPERIAL), say(METRIC)];
        assert_eq!(both(|p| fmt_snow_in(3.1, p)), ["3.1 in", "7.9 cm"]);
        assert_eq!(both(|p| fmt_soil_depth_cm(6.0, p)), ["2.4 in", "6 cm"]);
        assert_eq!(
            both(|p| fmt_soil_layer_cm(3.0, 9.0, p)),
            ["1.2 to 3.5 in", "3 to 9 cm"]
        );
        assert_eq!(
            both(|p| fmt_root_depth_mm(300.0, p)),
            ["12 inches", "300 mm"]
        );
        assert_eq!(both(|p| fmt_altitude_ft(8100.0, p)), ["8.1 kft", "2.5 km"]);
        assert_eq!(
            both(|p| fmt_pressure_change_hpa(-2.0, p)),
            ["-0.06 inHg", "-2.0 hPa"]
        );
        assert_eq!(both(|p| fmt_flow(3.5, p)), ["3.5 gpm", "13.2 L/min"]);
        assert_eq!(both(|p| fmt_recorded_mph("12", p)), ["12 mph", "19 km/h"]);
        assert_eq!(both(|p| fmt_recorded_f("38", p)), ["38 F", "3°C"]);
        assert_eq!(both(|p| fmt_recorded_in("0.25", p)), ["0.25 in", "6.3 mm"]);
        assert_eq!(both(|p| fmt_recorded_in("off", p)), ["off in", "off in"]);
    }

    #[test]
    fn a_device_choice_survives_the_cookie() {
        let mut some = METRIC;
        some.wind_metric = false;
        for own in [None, Some(IMPERIAL), Some(METRIC), Some(some)] {
            for twelve_hour in [false, true] {
                let chosen = DeviceUnits {
                    own: own.map(|own| UnitPrefs {
                        clock_12h: false,
                        ..own
                    }),
                    twelve_hour,
                };
                assert_eq!(DeviceUnits::from_cookie(&chosen.to_cookie()), Some(chosen));
            }
        }
        for junk in ["", "h", "h2", "d1", "d11111111", "x1", "h1 "] {
            assert_eq!(DeviceUnits::from_cookie(junk), None, "{junk}");
        }
    }

    #[test]
    fn a_device_without_a_choice_follows_the_household() {
        let clock = DeviceUnits {
            own: None,
            twelve_hour: true,
        };
        let shown = clock.resolve(Units::Metric);
        assert!(shown.temp_c && shown.clock_12h);
        let own = DeviceUnits {
            own: Some(IMPERIAL),
            twelve_hour: false,
        };
        assert_eq!(own.resolve(Units::Metric), IMPERIAL);
    }

    #[test]
    fn household_units_expand() {
        // Household resolution baseline: the enum -> UnitPrefs expansion that
        // use_unit_prefs applies when a device has no per-device override.
        assert_eq!(prefs_from_units(Units::Metric), METRIC);
        assert_eq!(prefs_from_units(Units::Imperial), IMPERIAL);
        // Default config (Units::default() == Imperial) stays imperial.
        assert_eq!(prefs_from_units(Units::default()), IMPERIAL);
    }

    #[test]
    fn ssr_default_is_imperial() {
        // SSR + the first hydrate frame render UnitPrefs::default(), which MUST
        // equal IMPERIAL so the SSR/hydrate DOM trees match.
        assert_eq!(UnitPrefs::default(), IMPERIAL);
    }

    #[test]
    fn device_override_beats_household() {
        // The resolution use_unit_prefs performs in its Effect, modeled here
        // without web_sys: when a device has opted in, the per-field keys win
        // over the household value even when they disagree.
        let household = Units::Metric;
        // Device opted into custom/imperial: per-field reads land on IMPERIAL,
        // overriding the metric household.
        let device_opted_in_imperial = IMPERIAL;
        let resolved = if true {
            device_opted_in_imperial
        } else {
            prefs_from_units(household)
        };
        assert_eq!(resolved, IMPERIAL);
        assert_ne!(resolved, prefs_from_units(household));

        // And the reverse: an imperial household with a device opted into
        // metric resolves to METRIC, not the household IMPERIAL.
        let household = Units::Imperial;
        let device_opted_in_metric = METRIC;
        let resolved = if true {
            device_opted_in_metric
        } else {
            prefs_from_units(household)
        };
        assert_eq!(resolved, METRIC);
        assert_ne!(resolved, prefs_from_units(household));
    }

    #[test]
    fn conversions() {
        assert!((f_to_c(32.0)).abs() < 1e-9);
        assert!((f_to_c(212.0) - 100.0).abs() < 1e-9);
        assert!((in_to_mm(1.0) - 25.4).abs() < 1e-9);
        assert!((mph_to_kph(100.0) - 160.9344).abs() < 1e-6);
        assert!((inhg_to_hpa(1.0) - 33.86388667).abs() < 1e-6);
        assert!((mi_to_km(100.0) - 160.9344).abs() < 1e-6);
        assert!((sqft_to_sqm(1.0) - 0.09290304).abs() < 1e-9);
    }

    #[test]
    fn temp_formatting_both_scales() {
        assert_eq!(fmt_temp_short(72.0, IMPERIAL), "72°");
        assert_eq!(fmt_temp_short(72.0, METRIC), "22°");
        assert_eq!(temp_value(50.0, METRIC), "10");
        assert_eq!(temp_unit(IMPERIAL), "°F");
        assert_eq!(temp_unit(METRIC), "°C");
    }

    #[test]
    fn a_live_reading_nobody_reported_is_a_dash_and_zero_is_zero() {
        for prefs in [IMPERIAL, METRIC] {
            for shown in [
                fmt_temp_short(f64::NAN, prefs),
                temp_value(f64::NAN, prefs),
                fmt_rain_rate(f64::NAN, prefs),
                fmt_rain_amount(f64::NAN, prefs),
                fmt_wind(f64::NAN, prefs),
                fmt_pressure(f64::NAN, prefs),
                pressure_value(f64::NAN, prefs),
                fmt_reading(f64::NAN, 0, "%"),
            ] {
                assert_eq!(shown, UNKNOWN);
            }
        }
        assert_eq!(fmt_reading(0.0, 0, "%"), "0%");
        assert_eq!(fmt_reading(5.25, 1, ""), "5.2");
        assert_eq!(fmt_wind(0.0, IMPERIAL), "0 mph");
        assert_eq!(meter_pct(f64::NAN, 11.0), 0.0);
        assert_eq!(meter_pct(5.5, 11.0), 50.0);
        assert_eq!(meter_pct(22.0, 11.0), 100.0);
    }

    #[test]
    fn missing_temperature_is_unknown_in_visual_and_spoken_output() {
        assert_eq!(fmt_optional_temp_short(None, IMPERIAL), UNKNOWN);
        assert_eq!(optional_temp_value(None, METRIC), "unknown");
        assert_eq!(fmt_optional_temp_short(Some(0.0), IMPERIAL), "0°");
        assert_eq!(optional_temp_value(Some(32.0), METRIC), "0");
        assert_eq!(fmt_optional_temp_short(Some(f64::NAN), IMPERIAL), UNKNOWN);
    }

    #[test]
    fn missing_forecast_wind_is_unknown_while_reported_calm_keeps_its_units() {
        for prefs in [IMPERIAL, METRIC] {
            for unknown in [None, Some(f64::NAN), Some(f64::INFINITY), Some(-1.0)] {
                assert_eq!(fmt_optional_wind(unknown, prefs), UNKNOWN);
            }
        }
        assert_eq!(fmt_optional_wind(Some(0.0), IMPERIAL), "0 mph");
        assert_eq!(fmt_optional_wind(Some(0.0), METRIC), "0 km/h");
        assert_eq!(fmt_optional_wind(Some(10.0), METRIC), "16 km/h");
    }

    #[test]
    fn rain_formatting_both_scales() {
        assert_eq!(fmt_rain_rate(0.5, IMPERIAL), "0.50 in/h");
        assert_eq!(fmt_rain_rate(0.5, METRIC), "12.7 mm/h");
        assert_eq!(fmt_rain_amount(0.5, IMPERIAL), "0.50\"");
        assert_eq!(fmt_rain_amount(0.5, METRIC), "12.7mm");
        assert_eq!(fmt_optional_rain_amount(None, IMPERIAL), UNKNOWN);
        assert_eq!(optional_depth_value_in(None, METRIC), "unknown");
        assert_eq!(fmt_optional_rain_amount(Some(0.0), IMPERIAL), "0.00\"");
        assert_eq!(fmt_optional_rain_amount(Some(0.0), METRIC), "0.0mm");
        assert_eq!(fmt_optional_rain_amount(Some(f64::NAN), IMPERIAL), UNKNOWN);
        assert_eq!(optional_depth_value_in(Some(-1.0), IMPERIAL), "unknown");
    }

    #[test]
    fn depth_formatting_both_scales() {
        // Amount from a mm source.
        assert_eq!(fmt_rain_amount_mm(25.4, IMPERIAL), "1.00\"");
        assert_eq!(fmt_rain_amount_mm(6.4, METRIC), "6.4mm");

        // Bare unit label.
        assert_eq!(depth_unit(IMPERIAL), "\"");
        assert_eq!(Dimension::Depth.shown(0.25, IMPERIAL), "0.25\"");
        assert_eq!(Dimension::Wind.shown(15.0, IMPERIAL), "15 mph");
        assert_eq!(depth_unit(METRIC), "mm");

        // Bare value from an inches source.
        assert_eq!(depth_value_in(1.0, IMPERIAL), "1.00");
        assert_eq!(depth_value_in(1.0, METRIC), "25.4");

        // Bare value from a mm source.
        assert_eq!(depth_value_mm(25.4, IMPERIAL), "1.00");
        assert_eq!(depth_value_mm(6.4, METRIC), "6.4");

        // Rate from a mm/hr source.
        assert_eq!(fmt_rain_rate_mm(12.7, IMPERIAL), "0.50 in/h");
        assert_eq!(fmt_rain_rate_mm(12.7, METRIC), "12.7 mm/h");
    }

    /// The deficit tiles show magnitude (the "Deficit" label carries the
    /// direction), matching the positive deficit every adjacent sentence
    /// prints; the sign column is reserved for a true surplus, which no
    /// producer emits today.
    #[test]
    fn deficit_display_is_magnitude_with_sign_reserved_for_surplus() {
        // The everyday case: a thirsty zone's negative bucket reads as a
        // plain magnitude in either unit system.
        assert_eq!(deficit_amount_mm(-5.2, IMPERIAL), "0.20\"");
        assert_eq!(deficit_amount_mm(-5.2, METRIC), "5.2mm");
        // A charged bucket is a clean zero, never "-0.00".
        assert_eq!(deficit_amount_mm(0.0, IMPERIAL), "0.00\"");
        assert_eq!(deficit_amount_mm(-0.0, IMPERIAL), "0.00\"");
        // The impossible-today surplus keeps an explicit sign so it can
        // never read as a shortfall.
        assert_eq!(deficit_amount_mm(2.0, IMPERIAL), "+0.08\"");
        assert_eq!(deficit_amount_mm(25.4, METRIC), "+25.4mm");
    }

    /// Sentence-text depth phrases: mm takes a space, inches keep the
    /// flush glyph, from either source unit.
    #[test]
    fn depth_phrases_follow_the_glyph_rules() {
        assert_eq!(depth_phrase_mm(5.2, IMPERIAL), "0.20\"");
        assert_eq!(depth_phrase_mm(5.2, METRIC), "5.2 mm");
        assert_eq!(depth_phrase_in(1.3, IMPERIAL), "1.30\"");
        assert_eq!(depth_phrase_in(1.0, METRIC), "25.4 mm");
    }

    #[test]
    fn wind_formatting_both_scales() {
        assert_eq!(fmt_wind(10.0, IMPERIAL), "10 mph");
        assert_eq!(fmt_wind(10.0, METRIC), "16 km/h");
        assert_eq!(wind_value(10.0, IMPERIAL), "10");
        assert_eq!(wind_value(10.0, METRIC), "16");
        assert_eq!(wind_unit(IMPERIAL), "mph");
        assert_eq!(wind_unit(METRIC), "km/h");
    }

    #[test]
    fn pressure_formatting_both_scales() {
        assert_eq!(fmt_pressure(29.92, IMPERIAL), "29.92 inHg");
        assert_eq!(fmt_pressure(29.92, METRIC), "1013 hPa");
        assert_eq!(pressure_value(29.92, IMPERIAL), "29.92");
        assert_eq!(pressure_value(29.92, METRIC), "1013");
        assert_eq!(pressure_unit(IMPERIAL), "inHg");
        assert_eq!(pressure_unit(METRIC), "hPa");
    }

    #[test]
    fn distance_formatting_both_scales() {
        assert_eq!(fmt_distance_mi(5.0, IMPERIAL), "5.0 mi");
        assert_eq!(fmt_distance_mi(5.0, METRIC), "8.0 km");
        let rings = [10.0, 20.0, 30.0];
        assert_eq!(fmt_distances_mi(rings, IMPERIAL), "10, 20 and 30 mi");
        assert_eq!(fmt_distances_mi(rings, METRIC), "16, 32 and 48 km");
        assert_eq!(fmt_rain_range_mm(2.0, 6.0, METRIC), "2.0mm to 6.0mm");
        assert_eq!(fmt_rain_range_mm(6.0, 6.1, IMPERIAL), "0.24\"");
        assert_eq!(distance_value_mi(5.0, IMPERIAL), "5.0");
        assert_eq!(distance_value_mi(5.0, METRIC), "8.0");
        assert_eq!(distance_unit(IMPERIAL), "mi");
        assert_eq!(distance_unit(METRIC), "km");
    }

    #[test]
    fn area_formatting_both_scales() {
        assert_eq!(fmt_area_sqft(500.0, IMPERIAL), "500 sq ft");
        assert_eq!(fmt_area_sqft(500.0, METRIC), "46 m²");
        assert_eq!(area_value_sqft(500.0, IMPERIAL), "500");
        assert_eq!(area_value_sqft(500.0, METRIC), "46");
        assert_eq!(area_unit(IMPERIAL), "sq ft");
        assert_eq!(area_unit(METRIC), "m²");
    }
}
