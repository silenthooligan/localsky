// Built-in skip-gate catalog: id, label, what disabling means, and
// whether the gate is protected (operator-control and safety gates can
// never be disabled). Plain data with no ssr-only dependencies so both
// the engine (ssr) and the Rule Lab UI (wasm) compile it; the engine's
// catalog_covers_every_traced_gate test pins it to the traced ladder.

pub const RESTART_REQUIRED_REASON: &str =
    "Watering waits until LocalSky uses the settings you saved";

/// Catalog of every built-in gate in the decision ladder, in evaluation
/// order: `(id, label, description, protected)`. The description is a
/// plain-language statement of what DISABLING the rule means, for the
/// settings UI. Protected entries cannot be disabled; the engine ignores
/// them if listed in `disabled_rules`.
pub fn builtin_rule_catalog() -> &'static [(&'static str, &'static str, &'static str, bool)] {
    &[
        (
            "restart_required",
            "Saved settings",
            "Watering waits while a saved change to a controller, a zone or the location is not in use yet.",
            true,
        ),
        (
            "override",
            "Manual override",
            "Your choice to run or skip comes before the weather rules.",
            true,
        ),
        (
            "pause_until",
            "Rain delay",
            "Watering is paused until the date you set.",
            true,
        ),
        (
            "paused",
            "Pause",
            "Watering is paused until you press Resume under Rain delay on the Irrigation page.",
            true,
        ),
        (
            "restrictions",
            "Watering restrictions",
            "Watering keeps to the restrictions you entered for your town or community.",
            true,
        ),
        (
            "live_data",
            "Weather data",
            "Watering waits when neither a station nor a forecast can say what the weather is.",
            true,
        ),
        (
            "soil_probe",
            "Soil probe readings",
            "A zone with its own probe waits until the probe gives a usable reading. Force does not change that.",
            true,
        ),
        (
            "planning_forecast",
            "Complete rain forecast",
            "Watering waits until the rain forecast for the next 24 hours is complete. Force does not change that.",
            true,
        ),
        (
            "rain_now",
            "Raining now",
            "Watering can start while it rains.",
            false,
        ),
        (
            "freeze_now",
            "Too cold now",
            "Watering can start while it is colder than your limit.",
            false,
        ),
        (
            "overnight_freeze",
            "Overnight freeze",
            "Watering can run even if it gets colder than your limit in the next 24 hours.",
            false,
        ),
        (
            "soil_frost",
            "Soil frost",
            "Watering can run even if the soil is colder than your limit.",
            false,
        ),
        (
            "wind_now",
            "Too windy now",
            "Watering can run in more wind than your limit, so the spray may drift.",
            false,
        ),
        (
            "wind_forecast",
            "Wind during the run",
            "Watering can run even if the forecast has more wind than your limit for that time.",
            false,
        ),
        (
            "already_wet",
            "Rain earlier today",
            "Watering can run even after it has rained today.",
            false,
        ),
        (
            "rain_today_forecast",
            "Rain later today",
            "Watering can run even if rain is expected today. Zones that water by the soil count that rain anyway.",
            false,
        ),
        (
            "observed_rain",
            "Recent rain",
            "Watering can run even after heavy rain in the last days.",
            false,
        ),
        (
            "soil_saturation",
            "Soil already wet",
            "Watering can run even if a probe reads as wet as its limit.",
            false,
        ),
        (
            "rain_next_4h",
            "Rain within 4 hours",
            "Watering can run even if rain is expected within 4 hours. Zones that water by the soil count that rain anyway.",
            false,
        ),
        (
            "tomorrow_rain",
            "Rain tomorrow",
            "Watering can run even if enough rain is expected tomorrow. Zones that water by the soil count that rain anyway.",
            false,
        ),
        (
            "rain_3day",
            "Heavy rain in 3 days",
            "Watering can run even if heavy rain is expected in the next three days. Zones that water by the soil count that rain anyway.",
            false,
        ),
        (
            "soil_floor",
            "Soil too dry",
            "Rain in the forecast can hold a zone even if its probe reads too dry.",
            false,
        ),
        (
            "dry_run",
            "Skip all watering",
            "Nothing waters while this is on. To see what LocalSky would do without watering, set your controller to Watch only instead.",
            true,
        ),
        (
            "heat_advisory",
            "Heat advisory",
            "Runs do not get longer on hot, humid, dry days. Zones that water by the soil count the heat anyway.",
            false,
        ),
    ]
}

/// The name of a built-in check, from its id. Records keep the wording of the
/// version that made them, so a page names a check through this. None for a
/// rule the person wrote, which carries its own name.
pub fn rule_name(id: &str) -> Option<&'static str> {
    builtin_rule_catalog()
        .iter()
        .find(|(key, ..)| *key == id)
        .map(|(_, name, ..)| *name)
}

/// Whether the words behind this code are the owner's: a restriction, a rule of
/// their own, or a script, which goes by its own id. A number in those is not
/// ours to convert.
pub fn is_the_owners(reason_code: &str) -> bool {
    let ours_without_a_check = matches!(
        reason_code,
        "" | "run"
            | "soil_model"
            | "water_balance"
            | "water_needed"
            | "manual_schedule"
            | "missed_window"
            | "no_controller"
            | "unknown"
    );
    reason_code == "restrictions" || (rule_name(reason_code).is_none() && !ours_without_a_check)
}

/// The name of one check in a recorded decision.
pub fn check_name(rule: &crate::model::RuleEval) -> String {
    rule_name(&rule.id).map_or_else(|| rule.label.clone(), str::to_string)
}

/// What FAMILY a skip belongs to, from the gate id that decided it. Two
/// surfaces render this: the 7-day strip as a short tag, the Week page as
/// a row label and accent colour. They each carried their own list of
/// gate ids, and the lists had already drifted: a zone skipping because
/// its soil is saturated fell through the Week page's list into the plain
/// grey "Skipped" bucket, even though that page's own older prose
/// fallback put a saturated skip in the water family, where it belongs.
/// One list here, two renderings of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateFamily {
    /// A jurisdictional watering restriction.
    Restriction,
    Freeze,
    Wind,
    /// Rain, forecast rain, or soil that already holds water.
    Water,
    Pause,
    /// The soil model waters through a gate the weekly plan skips on.
    SoilModel,
    /// No live weather to decide on, so the engine fails safe. Not a
    /// weather condition: a data outage, which reads differently to an
    /// operator and is worth saying rather than showing a grey row.
    NoData,
    /// A skip with no id, or one no surface classifies.
    Other,
}

/// Classify a skip-check reason code. An empty code means an older
/// payload with no id, which callers handle by reading the sentence.
pub fn gate_family(reason_code: &str) -> GateFamily {
    match reason_code {
        "restrictions" => GateFamily::Restriction,
        "freeze_now" | "overnight_freeze" | "soil_frost" => GateFamily::Freeze,
        "wind_now" | "wind_forecast" => GateFamily::Wind,
        "rain_now"
        | "already_wet"
        | "rain_today_forecast"
        | "observed_rain"
        | "rain_next_4h"
        | "tomorrow_rain"
        | "rain_3day"
        | "soil_saturation" => GateFamily::Water,
        "paused" | "pause_until" | "restart_required" => GateFamily::Pause,
        "soil_model" => GateFamily::SoilModel,
        "live_data" | "soil_probe" | "planning_forecast" => GateFamily::NoData,
        // Both decide a RUN rather than a skip: the dry-soil floor
        // overrides a forecast-rain skip, and the heat advisory extends a
        // run. They carry no skip family, and the coverage test exempts
        // them for that reason rather than by omission.
        "soil_floor" | "heat_advisory" => GateFamily::Other,
        _ => GateFamily::Other,
    }
}

/// Which water gate, for the surfaces that word "recent rain", "rain
/// forecast" and "soil still moist" differently. Every water family code
/// falls in one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaterKind {
    /// Rain that already fell, or is falling.
    Recent,
    /// Rain in the forecast.
    Forecast,
    /// The soil already holds the water.
    Soil,
}

impl GateFamily {
    /// The one legacy ladder: classify an older row that carries no reason
    /// code from the sentence the engine baked. Every surface that used to
    /// keep its own substring list reads this instead.
    pub fn from_prose(reason: &str) -> GateFamily {
        let r = reason.to_ascii_lowercase();
        // A pause first. Its sentence goes on with a day and a time, and no
        // word in those may file it under another family.
        if r.starts_with("paused") {
            GateFamily::Pause
        } else if r.contains("no live") || r.contains("no weather data") || r.contains("no data") {
            GateFamily::NoData
        } else if r.contains("restrict")
            || r.contains("allowed day")
            || r.contains("watering day")
            || r.contains("forbidden")
        {
            GateFamily::Restriction
        } else if r.contains("freez") || r.contains("frost") {
            GateFamily::Freeze
        } else if r.contains("wind") {
            GateFamily::Wind
        } else if r.contains("saturat")
            || r.contains("moist")
            || r.contains("already wet")
            || r.contains("rain")
            || r.contains("wet")
        {
            GateFamily::Water
        } else if r.contains("paus") || r.contains("vacation") {
            GateFamily::Pause
        } else {
            GateFamily::Other
        }
    }

    /// The family of a skip: the reason code when the row has one, the
    /// sentence when it does not.
    pub fn of(reason_code: &str, reason: &str) -> GateFamily {
        // Rain rungs retain their scope when their operand is missing. This is
        // presentation only: do not relabel their unavailable hold as wet weather.
        if matches!(
            reason_code,
            "rain_now" | "rain_today_forecast" | "rain_next_4h" | "tomorrow_rain" | "rain_3day"
        ) && reason.contains("unavailable")
        {
            GateFamily::NoData
        } else if reason_code.is_empty() {
            GateFamily::from_prose(reason)
        } else {
            gate_family(reason_code)
        }
    }

    /// A short noun phrase for the family, the vocabulary every surface
    /// shares ("high wind", "freeze risk", "watering restrictions").
    pub fn short_phrase(self) -> &'static str {
        match self {
            GateFamily::Restriction => "watering restrictions",
            GateFamily::Freeze => "freeze risk",
            GateFamily::Wind => "high wind",
            GateFamily::Water => "rain",
            GateFamily::Pause => "paused",
            GateFamily::SoilModel => "the soil model",
            GateFamily::NoData => "unavailable weather or sensor data",
            GateFamily::Other => "current conditions",
        }
    }

    /// The one-word suffix a stylesheet modifier or a tally bucket keys on.
    pub fn css_modifier(self) -> &'static str {
        match self {
            GateFamily::Restriction => "law",
            GateFamily::Freeze => "freeze",
            GateFamily::Wind => "wind",
            GateFamily::Water => "rain",
            GateFamily::Pause => "pause",
            GateFamily::SoilModel => "soil",
            GateFamily::NoData => "nodata",
            GateFamily::Other => "",
        }
    }
}

/// Which water the water family is talking about, from the code when
/// there is one and from the sentence otherwise.
pub fn water_kind(reason_code: &str, reason: &str) -> WaterKind {
    match reason_code {
        "soil_saturation" => return WaterKind::Soil,
        "already_wet" | "observed_rain" | "rain_now" => return WaterKind::Recent,
        "rain_next_4h" | "tomorrow_rain" | "rain_3day" => return WaterKind::Forecast,
        _ => {}
    }
    let r = reason.to_ascii_lowercase();
    if r.contains("saturat") || r.contains("moist") {
        WaterKind::Soil
    } else if r.contains("already wet") || r.contains("currently raining") || r.contains("observed")
    {
        WaterKind::Recent
    } else {
        WaterKind::Forecast
    }
}

/// The noun phrase a skip condenses to on the hero and in the explainer:
/// the family's phrase, with the water family split into recent rain, a
/// rain forecast and moist soil.
pub fn skip_phrase(reason_code: &str, reason: &str) -> &'static str {
    match GateFamily::of(reason_code, reason) {
        GateFamily::Water => match water_kind(reason_code, reason) {
            WaterKind::Recent => "recent rain",
            WaterKind::Forecast => "rain forecast",
            WaterKind::Soil => "soil still moist",
        },
        f => f.short_phrase(),
    }
}

#[cfg(test)]
mod prose_tests {
    use super::*;

    #[test]
    fn the_legacy_ladder_and_the_code_agree() {
        for (code, sentence) in [
            ("freeze_now", "Freeze risk now (30F < 38F)"),
            ("wind_now", "Too windy right now (22 mph)"),
            (
                "already_wet",
                "Already wet (0.30\" rain in the last 2 days)",
            ),
            ("soil_saturation", "Soil saturated at 61%"),
            ("restrictions", "Watering restrictions: not an allowed day"),
            ("paused", "Paused until Monday (vacation mode)"),
            ("paused", "Paused (vacation mode)"),
            ("pause_until", "Paused (vacation until Wed Dec 30, 09:00)"),
            ("paused", crate::engine::skip_rules::PAUSED_REASON),
            ("pause_until", "Paused until Wed Dec 30, 09:00"),
        ] {
            assert_eq!(
                gate_family(code),
                GateFamily::from_prose(sentence),
                "{code} / {sentence}"
            );
        }
        assert_eq!(
            GateFamily::from_prose("Skipping: budget met"),
            GateFamily::Other
        );
    }

    #[test]
    fn the_phrase_splits_the_water_family() {
        assert_eq!(skip_phrase("already_wet", ""), "recent rain");
        assert_eq!(skip_phrase("rain_3day", ""), "rain forecast");
        assert_eq!(skip_phrase("soil_saturation", ""), "soil still moist");
        assert_eq!(skip_phrase("", "Currently raining"), "recent rain");
        assert_eq!(skip_phrase("", "Rain likely tomorrow"), "rain forecast");
        assert_eq!(skip_phrase("", "Soil moist enough"), "soil still moist");
        assert_eq!(skip_phrase("wind_forecast", ""), "high wind");
        assert_eq!(skip_phrase("", "something else"), "current conditions");
    }

    #[test]
    fn unavailable_rain_holds_are_not_described_as_rain_forecasts() {
        for code in [
            "rain_now",
            "rain_today_forecast",
            "rain_next_4h",
            "tomorrow_rain",
            "rain_3day",
            "planning_forecast",
        ] {
            assert_eq!(
                GateFamily::of(code, "Rain forecast unavailable; watering skipped"),
                GateFamily::NoData
            );
            assert_eq!(
                skip_phrase(code, "Rain forecast unavailable; watering skipped"),
                "unavailable weather or sensor data"
            );
        }
    }
}

#[cfg(test)]
mod family_tests {
    use super::*;

    /// Every check of ours is ours, but for the restriction, whose words the
    /// owner typed. A script goes by its own id.
    #[test]
    fn the_owner_wrote_restrictions_rules_and_scripts() {
        for (code, ..) in builtin_rule_catalog() {
            assert_eq!(is_the_owners(code), *code == "restrictions", "{code}");
        }
        for ours in ["", "run", "soil_model", "water_balance", "missed_window"] {
            assert!(!is_the_owners(ours), "{ours}");
        }
        for theirs in ["condition", "heat_rule", "hold_before_party"] {
            assert!(is_the_owners(theirs), "{theirs}");
        }
    }

    /// Every gate the engine can decide on has a family, so no skip can
    /// land in the unclassified bucket and render as a grey "Skipped"
    /// with no explanation of what stopped the yard. The two surfaces
    /// that render families (the 7-day strip and the Week page) both read
    /// this function, so a gate added to the catalog without a family
    /// here fails the build rather than showing up blank on two screens.
    #[test]
    fn every_catalog_gate_has_a_family() {
        // Control gates decide a RUN, not a skip, so they are allowed to
        // be unclassified: no skip family applies to them.
        const DECIDES_A_RUN: [&str; 4] = ["override", "dry_run", "soil_floor", "heat_advisory"];
        for (id, label, _, _) in builtin_rule_catalog() {
            if DECIDES_A_RUN.contains(id) {
                continue;
            }
            assert_ne!(
                gate_family(id),
                GateFamily::Other,
                "gate {id} ({label}) has no family: a skip on it renders as an unexplained grey row"
            );
        }
    }

    /// Saturated soil belongs to the water family: the yard is skipping
    /// BECAUSE it holds water. The Week page's structured path used to
    /// miss this id and drop such a skip into the grey bucket, while its
    /// own prose fallback got it right.
    #[test]
    fn a_saturated_zone_reads_as_water_not_as_a_bare_skip() {
        assert_eq!(gate_family("soil_saturation"), GateFamily::Water);
        assert_eq!(gate_family("rain_3day"), GateFamily::Water);
        assert_eq!(gate_family(""), GateFamily::Other);
    }
}
