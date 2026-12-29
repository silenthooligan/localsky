// The one place a physical unit turns into another. Every adapter, the
// engine, the assembly and the views convert through these, so a factor
// is written once and a grep for `25.4` finds this file and nothing else.
//
// Conventions inside LocalSky: temperature in F, depth in inches, speed
// in mph, pressure in inHg, distance in miles; the engine's soil math is
// in millimeters. A source that reports in other units converts at its
// edge; a metric viewer is converted at the display edge.

use serde::{Deserialize, Serialize};

/// Millimeters per inch, exactly.
pub const MM_PER_IN: f64 = 25.4;
/// Kilometers per statute mile, exactly.
pub const KM_PER_MI: f64 = 1.609_344;
/// Meters per foot, exactly.
pub const M_PER_FT: f64 = 0.304_8;
/// Meters per second per mile per hour, exactly (1609.344 m / 3600 s).
pub const MS_PER_MPH: f64 = 0.447_04;
/// Hectopascals per inch of mercury (conventional, at 0 C).
pub const HPA_PER_INHG: f64 = 33.863_886_67;
/// Square meters per square foot, exactly.
pub const SQM_PER_SQFT: f64 = 0.092_903_04;
/// Liters per US gallon, exactly.
pub const L_PER_GAL: f64 = 3.785_411_784;
/// Kilometers per hour per knot, exactly.
pub const KPH_PER_KN: f64 = 1.852;
/// Feet per statute mile, exactly.
pub const FT_PER_MI: f64 = 5280.0;
/// Hectopascals per pound per square inch.
pub const HPA_PER_PSI: f64 = 68.947_572_93;
/// A step of one degree Celsius, in degrees Fahrenheit.
pub const F_PER_C: f64 = 1.8;
/// Where water freezes, in degrees Fahrenheit.
pub const F_AT_0C: f64 = 32.0;
/// Where water freezes, in kelvin.
pub const K_AT_0C: f64 = 273.15;

pub fn c_to_f(c: f64) -> f64 {
    c * 9.0 / 5.0 + 32.0
}

pub fn f_to_c(f: f64) -> f64 {
    (f - 32.0) * 5.0 / 9.0
}

/// The difference of two temperatures, which has no offset.
pub fn f_step_to_c(f: f64) -> f64 {
    f * 5.0 / 9.0
}

pub fn c_step_to_f(c: f64) -> f64 {
    c * 9.0 / 5.0
}

pub fn mm_to_in(mm: f64) -> f64 {
    mm / MM_PER_IN
}

pub fn in_to_mm(inches: f64) -> f64 {
    inches * MM_PER_IN
}

pub fn kph_to_mph(kph: f64) -> f64 {
    kph / KM_PER_MI
}

pub fn mph_to_kph(mph: f64) -> f64 {
    mph * KM_PER_MI
}

pub fn km_to_mi(km: f64) -> f64 {
    km / KM_PER_MI
}

pub fn mi_to_km(mi: f64) -> f64 {
    mi * KM_PER_MI
}

pub fn ms_to_mph(ms: f64) -> f64 {
    ms / MS_PER_MPH
}

pub fn mph_to_ms(mph: f64) -> f64 {
    mph * MS_PER_MPH
}

pub fn ms_to_kph(ms: f64) -> f64 {
    mph_to_kph(ms_to_mph(ms))
}

pub fn kph_to_ms(kph: f64) -> f64 {
    mph_to_ms(kph_to_mph(kph))
}

pub fn kn_to_mph(kn: f64) -> f64 {
    kph_to_mph(kn * KPH_PER_KN)
}

pub fn fps_to_mph(fps: f64) -> f64 {
    ms_to_mph(ft_to_m(fps))
}

pub fn hpa_to_inhg(hpa: f64) -> f64 {
    hpa / HPA_PER_INHG
}

pub fn inhg_to_hpa(inhg: f64) -> f64 {
    inhg * HPA_PER_INHG
}

pub fn psi_to_inhg(psi: f64) -> f64 {
    hpa_to_inhg(psi * HPA_PER_PSI)
}

/// A column of mercury measured in millimeters instead of inches.
pub fn mmhg_to_inhg(mmhg: f64) -> f64 {
    mm_to_in(mmhg)
}

pub fn k_to_c(k: f64) -> f64 {
    k - K_AT_0C
}

pub fn ft_to_mi(ft: f64) -> f64 {
    ft / FT_PER_MI
}

pub fn mi_to_ft(mi: f64) -> f64 {
    mi * FT_PER_MI
}

pub fn m_to_mi(m: f64) -> f64 {
    km_to_mi(m / 1000.0)
}

pub fn ft_to_in(ft: f64) -> f64 {
    ft * 12.0
}

pub fn m_to_ft(m: f64) -> f64 {
    m / M_PER_FT
}

pub fn ft_to_m(ft: f64) -> f64 {
    ft * M_PER_FT
}

pub fn sqft_to_sqm(sqft: f64) -> f64 {
    sqft * SQM_PER_SQFT
}

pub fn sqm_to_sqft(sqm: f64) -> f64 {
    sqm / SQM_PER_SQFT
}

pub fn gal_to_l(gal: f64) -> f64 {
    gal * L_PER_GAL
}

pub fn l_to_gal(l: f64) -> f64 {
    l / L_PER_GAL
}

/// The units a reader sees, field by field. What is stored stays as it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct UnitPrefs {
    /// Show temperatures in Celsius (source values are Fahrenheit).
    pub temp_c: bool,
    /// Show precipitation in millimeters (source values are inches).
    pub rain_mm: bool,
    /// Show wind speeds in km/h (source values are mph).
    pub wind_metric: bool,
    /// Show pressure in hPa (source values are inHg).
    pub pressure_metric: bool,
    /// Show distances in km (source values are miles).
    pub distance_metric: bool,
    /// Show areas in m² (source values are square feet).
    pub area_metric: bool,
    /// Render clock times as 12-hour with AM/PM (source epochs are
    /// rendered 24-hour by default). A display preference beside the
    /// units, per device.
    pub clock_12h: bool,
}

/// All-false, the `UnitPrefs::default()`: what `Units::Imperial` stands for.
pub const IMPERIAL: UnitPrefs = UnitPrefs {
    temp_c: false,
    rain_mm: false,
    wind_metric: false,
    pressure_metric: false,
    distance_metric: false,
    area_metric: false,
    clock_12h: false,
};

/// What `Units::Metric` stands for.
pub const METRIC: UnitPrefs = UnitPrefs {
    temp_c: true,
    rain_mm: true,
    wind_metric: true,
    pressure_metric: true,
    distance_metric: true,
    area_metric: true,
    clock_12h: false,
};

/// The household's units, field by field.
pub fn prefs_from_units(units: crate::model::Units) -> UnitPrefs {
    match units {
        crate::model::Units::Metric => METRIC,
        crate::model::Units::Imperial => IMPERIAL,
    }
}

pub fn temp_unit(p: UnitPrefs) -> &'static str {
    if p.temp_c {
        "°C"
    } else {
        "°F"
    }
}

pub fn wind_unit(p: UnitPrefs) -> &'static str {
    if p.wind_metric {
        "km/h"
    } else {
        "mph"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_anchors_hold() {
        assert!(close(c_to_f(100.0), 212.0));
        assert!(close(f_to_c(32.0), 0.0));
        assert!(close(in_to_mm(1.0), 25.4));
        assert!(close(mm_to_in(25.4), 1.0));
        assert!(close(mi_to_km(1.0), 1.609_344));
        assert!(close(mph_to_ms(1.0), 0.447_04));
        assert!((hpa_to_inhg(1013.25) - 29.92).abs() < 0.005);
        assert!(close(ft_to_m(1.0), 0.304_8));
        assert!(close(k_to_c(273.15), 0.0));
        assert!(close(ft_to_mi(2640.0), 0.5));
        assert!(close(mi_to_ft(0.5), 2640.0));
        assert!(close(m_to_mi(1609.344), 1.0));
        assert!(close(ft_to_in(1.5), 18.0));
        assert!(close(mmhg_to_inhg(25.4), 1.0));
        assert!(close(c_to_f(1.0) - c_to_f(0.0), F_PER_C));
        assert!(close(c_to_f(0.0), F_AT_0C));
        assert!((kn_to_mph(1.0) - 1.150_779).abs() < 1e-6);
        assert!((fps_to_mph(1.0) - 0.681_818).abs() < 1e-6);
        assert!((psi_to_inhg(1.0) - 2.036_02).abs() < 1e-5);
        assert!((ms_to_kph(1.0) - 3.6).abs() < 1e-9);
        assert!((kph_to_ms(3.6) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn every_pair_round_trips() {
        for x in [0.0, 0.37, 12.5, 1013.25, -40.0] {
            assert!(close(f_to_c(c_to_f(x)), x));
            assert!(close(mm_to_in(in_to_mm(x)), x));
            assert!(close(kph_to_mph(mph_to_kph(x)), x));
            assert!(close(km_to_mi(mi_to_km(x)), x));
            assert!(close(ms_to_mph(mph_to_ms(x)), x));
            assert!(close(inhg_to_hpa(hpa_to_inhg(x)), x));
            assert!(close(m_to_ft(ft_to_m(x)), x));
            assert!(close(sqm_to_sqft(sqft_to_sqm(x)), x));
            assert!(close(l_to_gal(gal_to_l(x)), x));
            assert!(close(f_step_to_c(c_step_to_f(x)), x));
        }
        assert!(
            close(c_to_f(-40.0), -40.0),
            "the one point both scales share"
        );
    }

    /// The folder a program file stands in and its shipped source: nothing for
    /// a file of tests.
    fn shipped() -> Vec<(String, String)> {
        let root = crate::engine::clock::program_root();
        let mut out = Vec::new();
        for path in crate::engine::clock::program_sources("") {
            let name = path.strip_prefix(root).unwrap().to_string_lossy();
            let name = name.replace('\\', "/");
            if name.ends_with("tests.rs") || name.contains("/tests/") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            out.push((name, crate::engine::clock::without_tests(&src)));
        }
        assert!(out.len() > 300, "read only {} files", out.len());
        out
    }

    /// Fails with every place in `found` that `allowed` does not name, and for
    /// every line of `allowed` that is no longer needed.
    fn refuse(found: Vec<(String, String)>, allowed: &[(&str, &str)], instead: &str) {
        let known = |file: &str| allowed.iter().any(|(name, _)| *name == file);
        let new: Vec<String> = found
            .iter()
            .filter(|(file, _)| !known(file))
            .map(|(file, place)| format!("{file}:{place}"))
            .collect();
        assert!(new.is_empty(), "{instead}:\n{}", new.join("\n"));
        for (name, why) in allowed {
            assert!(
                found.iter().any(|(file, _)| file == name),
                "{name} needs no exception any more ({why})"
            );
        }
    }

    const HERE: &str = "crates/localsky-model/src/units.rs";

    /// One definition per conversion: no adapter, engine module or view
    /// carries its own `fn c_to_f`.
    #[test]
    fn no_module_redefines_a_conversion() {
        let own = std::fs::read_to_string(crate::engine::clock::program_root().join(HERE)).unwrap();
        let names: Vec<&str> = own
            .lines()
            .filter_map(|line| line.strip_prefix("pub fn "))
            .filter_map(|line| line.split_once('('))
            .map(|(name, _)| name)
            .filter(|name| name.contains("_to_"))
            .collect();
        assert!(names.len() > 25, "found {names:?}");
        let mut found = Vec::new();
        for (file, src) in shipped().into_iter().filter(|(file, _)| file != HERE) {
            let code = crate::engine::clock::code_only(&src);
            for name in &names {
                if code.contains(&format!("fn {name}(")) {
                    found.push((file.clone(), format!(" fn {name}")));
                }
            }
        }
        refuse(found, &[], "conversions live in crate::units");
    }

    /// Numbers that look like a factor and are none, by file.
    const OWN_NUMBERS: &[(&str, &str)] = &[
        (
            "crates/localsky-model/src/agronomy.rs",
            "a crop coefficient of 0.54",
        ),
        (
            "crates/localsky-model/src/engine/et0.rs",
            "the kelvin term as FAO-56 prints it",
        ),
        (
            "crates/localsky-model/src/weather/derived.rs",
            "a coefficient of the wind chill formula",
        ),
    ];

    /// A number in `line` that turns one unit into another, or the other way
    /// around, or the steps that turn a temperature.
    fn factor_in(line: &str) -> Option<String> {
        const FACTORS: &[f64] = &[
            MM_PER_IN,
            MM_PER_IN / 10.0,
            KM_PER_MI,
            KM_PER_MI * 1000.0,
            M_PER_FT,
            MS_PER_MPH,
            HPA_PER_INHG,
            HPA_PER_PSI,
            SQM_PER_SQFT,
            L_PER_GAL,
            L_PER_GAL / 1000.0,
            KPH_PER_KN,
            KPH_PER_KN / KM_PER_MI,
            FT_PER_MI,
            F_PER_C,
            K_AT_0C,
            3.6,
        ];
        let line: String = line
            .chars()
            .filter(|c| *c != '_' && !c.is_whitespace())
            .collect();
        let steps = ["9.0/5.0", "5.0/9.0", "+32.0", "-32.0"];
        if let Some(step) = steps.iter().find(|step| line.contains(*step)) {
            return Some(step.to_string());
        }
        line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
            .filter(|number| number.contains('.'))
            .find(|number| {
                number.parse::<f64>().is_ok_and(|n| {
                    n != 0.0
                        && FACTORS.iter().any(|factor| {
                            (n / factor - 1.0).abs() < 5e-4 || (n * factor - 1.0).abs() < 5e-4
                        })
                })
            })
            .map(str::to_string)
    }

    /// The factor is written here and nowhere else in the program; the views
    /// read the clock through timefmt.
    #[test]
    fn no_bare_factor_and_no_local_clock_outside_their_owners() {
        for one in [
            "x * 25.4",
            "x / 2.54",
            "x * 0.621_371",
            "x * 2.236_94",
            "x * 0.02953",
            "x * 1.150_779",
            "x * 3.280_84",
            "x / 5280.0",
            "x * 0.264172",
            "x * 1.8 + y",
            "(k - 273.15)",
            "c * 9.0 / 5.0",
            "f - 32.0",
            "kph / 3.6",
        ] {
            assert!(factor_in(one).is_some(), "{one}");
        }
        for none in ["x * 1.15", "x * 2.0", "x.0 + 0.5", "day * 86400.0", "a.b.c"] {
            assert_eq!(factor_in(none), None, "{none}");
        }
        let (mut factors, mut clocks) = (Vec::new(), Vec::new());
        for (file, src) in shipped().into_iter().filter(|(file, _)| file != HERE) {
            for (n, line) in crate::engine::clock::code_only(&src).lines().enumerate() {
                let place = format!("{}: {}", n + 1, line.trim());
                if factor_in(line).is_some() {
                    factors.push((file.clone(), place.clone()));
                }
                if file.starts_with("src/components/") && line.contains("Local::now(") {
                    clocks.push((file.clone(), place));
                }
            }
        }
        refuse(factors, OWN_NUMBERS, "use crate::units for the factor");
        refuse(clocks, &[], "use timefmt::now_epoch for the clock");
    }

    /// Files whose words may name a unit, and why. Everywhere else a value goes
    /// into a sentence as a quantity (`measure.rs`) or onto a page through
    /// `units_fmt.rs`, so it reads in the units of whoever looks.
    const OWN_WORDS: &[(&str, &str)] = &[
        (
            "crates/localsky-model/src/config/validate.rs",
            "an error about a config key, in the unit of that key",
        ),
        (
            "crates/localsky-model/src/forecast/model_catalog.rs",
            "the names the weather services give their models",
        ),
        (
            "src/api/config.rs",
            "a refusal that names a config key, in the unit of that key",
        ),
        (
            "src/api/manifest.rs",
            "the unit a Home Assistant sensor declares for its number",
        ),
        (
            "src/components/controllers_form/fields.rs",
            "the unit a flow meter has to send",
        ),
        (
            "src/components/parts.rs",
            "samples on the page for whoever builds pages",
        ),
        (
            "src/components/settings/cloud_weather.rs",
            "our own words, which Text::from_ours reads",
        ),
        (
            "src/components/settings/search.rs",
            "words to find the units setting by",
        ),
        (
            "src/components/settings/units.rs",
            "the choice of the units",
        ),
        (
            "src/components/simulator/mod.rs",
            "the variables of a script, which have one unit each",
        ),
        (
            "src/components/sources_form/mapping.rs",
            "the units a device may report in",
        ),
        (
            "src/forecast_feed/open_meteo.rs",
            "the units the service is asked for and answers with",
        ),
        (
            "src/integrations/home_assistant/mqtt_publish.rs",
            "the unit a Home Assistant sensor declares for its number",
        ),
        (
            "src/llm/prompts.rs",
            "a fixed instruction for the AI service, which nobody reads",
        ),
        (
            "src/scheduler/manual.rs",
            "a record keeps these words, and Text::from_record reads them",
        ),
        (
            "src/sources/cloud_catalog.rs",
            "our own words, which Text::from_ours reads",
        ),
        ("src/sources/noaa_mrms.rs", "the unit the service sends"),
        ("src/sources/nws.rs", "the unit the service sends"),
        ("src/sources/units.rs", "the units a source may name"),
    ];

    /// The unit that `words` name: by itself, or behind a value or the place
    /// for one.
    fn unit_in(words: &str) -> Option<&'static str> {
        const SIGNS: &[&str] = &[
            "mph",
            "km/h",
            "kph",
            "inHg",
            "hPa",
            "mbar",
            "kft",
            "gpm",
            "L/min",
            "gal/min",
            "in/h",
            "in/hr",
            "mm/h",
            "mm/hr",
            "sq ft",
            "ft\u{b2}",
            "m\u{b2}",
            "\u{b0}F",
            "\u{b0}C",
            "Fahrenheit",
            "Celsius",
            "inch",
            "inches",
            "millimeter",
            "millimeters",
            "centimeter",
            "centimeters",
            "mile",
            "miles",
            "kilometer",
            "kilometers",
            "gallon",
            "gallons",
            "liter",
            "liters",
            "feet",
            "mm",
            "cm",
            "km",
        ];
        // Words or letters too, so they count only behind a value.
        const BEHIND_A_VALUE: &[&str] = &["in", "ft", "mi", "gal", "L", "F", "C"];
        let in_a_word = |c: char| c.is_alphanumeric() || c == '_';
        let named = SIGNS.iter().copied().find(|sign| {
            words.match_indices(sign).any(|(at, _)| {
                let before = words[..at].chars().next_back().unwrap_or(' ');
                let after = words[at + sign.len()..].chars().next().unwrap_or(' ');
                // `rain_mm` is a name, and W/m\u{b2} is one unit for everybody.
                let part_of_a_name = before.is_alphabetic() || "_/".contains(before);
                (sign.starts_with('\u{b0}') || !part_of_a_name) && !in_a_word(after) && after != '-'
            })
        });
        let values = words
            .char_indices()
            .filter(|(_, c)| c.is_ascii_digit() || *c == '}');
        named.or_else(|| {
            values.into_iter().find_map(|(at, _)| {
                let after = &words[at + 1..];
                // Behind an open quote it closes a name: \"{zone}\".
                if after.starts_with('"') && words[..at].matches('"').count().is_multiple_of(2) {
                    return Some("\"");
                }
                let after = after.strip_prefix(' ').unwrap_or(after);
                BEHIND_A_VALUE.iter().copied().find(|sign| {
                    let Some(rest) = after.strip_prefix(sign) else {
                        return false;
                    };
                    let word_too = !matches!(*sign, "ft" | "mi" | "gal");
                    rest.chars().next().is_none_or(|next| {
                        ",.;:)/".contains(next) || !(word_too || in_a_word(next))
                    })
                })
            })
        })
    }

    #[test]
    fn a_unit_in_words_is_found() {
        for words in [
            "{:.1} mm",
            "{}mm",
            "{:.2}\"",
            "rain ({:.2}\" today)",
            "{raw} in",
            "0.5 in.",
            "{:.0}F, below the floor",
            "Wind (mph)",
            "{} mi at {}",
            "about 10 miles away",
            "\u{b0}C",
            "{} sq ft",
        ] {
            assert!(unit_in(words).is_some(), "{words}");
        }
        for words in [
            "{} in the last {} days",
            "{} in use",
            "{}m ago",
            "rain_today_in",
            "temperature_2m",
            "sensors#flow-meters",
            "W/m\u{b2}",
            "a zone \"{zone}\" of 3",
            "M{x} {y} L {w} {h}",
            "{:.0}%",
            "72\u{b0}",
        ] {
            assert_eq!(unit_in(words), None, "{words}");
        }
    }

    /// A unit written into a sentence is the unit of one reader. Values go in
    /// as quantities, and the page that shows them knows who reads.
    #[test]
    fn no_sentence_names_a_unit_by_itself() {
        let owners = [
            HERE,
            "crates/localsky-model/src/measure.rs",
            "src/components/units_fmt.rs",
        ];
        let mut found = Vec::new();
        for (file, src) in shipped() {
            if owners.contains(&file.as_str()) {
                continue;
            }
            for (n, words) in crate::engine::clock::literals(&src) {
                if let Some(unit) = unit_in(&words) {
                    found.push((file.clone(), format!("{n}: {unit} in {words:?}")));
                }
            }
        }
        refuse(
            found,
            OWN_WORDS,
            "say a value with say! and a quantity, or show it through units_fmt",
        );
    }
}
