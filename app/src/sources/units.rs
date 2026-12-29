// Single seam for normalizing a source's reading to LocalSky's canonical
// internal unit (imperial, per the WeatherField enum: AirTempF, WindMph,
// PressureInHg, RainTodayIn, LightningDistanceMi, FlowGpm...).
//
// Every source adapter is contractually required to emit canonical-imperial
// values on the bus. Adapters whose upstream can report metric (HA passthrough
// reading a `°C` sensor, an Ecowitt gateway configured for Celsius/hPa/mm,
// Open-Meteo with a metric unit param) MUST route each reading through
// `to_canonical` with the upstream's declared unit so the engine's ET/skip math
// and the dashboard never see a Celsius number treated as Fahrenheit.
//
// Unknown or absent units pass through unchanged (assume already canonical), so
// a US/imperial source is never double-converted.

use crate::measure::{Depth, Distance, Flow, Pressure, RainRate, Speed, Temp, Volume};
use crate::ports::weather_source::WeatherField;

/// Normalize a unit label: drop the degree glyph, trim, lowercase.
/// `"°C"` -> `"c"`, `"km/h"` -> `"km/h"`, `""`/None -> None.
fn norm_unit(unit: Option<&str>) -> Option<String> {
    let u = unit?.replace('\u{00b0}', "");
    let u = u.trim().to_ascii_lowercase();
    if u.is_empty() {
        None
    } else {
        Some(u)
    }
}

/// Convert `value` (in the source's `unit`) to LocalSky's canonical imperial
/// unit for `field`. Absent/unknown/already-imperial units pass through.
pub fn to_canonical(field: WeatherField, value: f64, unit: Option<&str>) -> f64 {
    let Some(u) = norm_unit(unit) else {
        return value;
    };
    use WeatherField::*;
    match field {
        AirTempF | DewPointF => match u.as_str() {
            "c" | "celsius" => Temp::celsius(value).as_f(),
            "k" | "kelvin" => Temp::kelvin(value).as_f(),
            _ => value, // f / fahrenheit / unknown
        },
        WindMph | WindGustMph | WindLullMph | RapidWindMph => match u.as_str() {
            "km/h" | "kph" | "kmh" | "kmph" => Speed::kph(value).as_mph(),
            "m/s" | "mps" | "ms" => Speed::meters_per_second(value).as_mph(),
            "kn" | "kt" | "kts" | "knot" | "knots" => Speed::knots(value).as_mph(),
            "ft/s" | "fps" => Speed::feet_per_second(value).as_mph(),
            _ => value, // mph / unknown
        },
        PressureInHg => match u.as_str() {
            "hpa" | "mbar" | "mb" => Pressure::hpa(value).as_inhg(),
            "kpa" | "cbar" => Pressure::kpa(value).as_inhg(),
            "pa" => Pressure::pa(value).as_inhg(),
            "bar" => Pressure::bar(value).as_inhg(),
            "mmhg" => Pressure::mmhg(value).as_inhg(),
            "psi" => Pressure::psi(value).as_inhg(),
            _ => value, // inhg / unknown
        },
        RainIntensityInHr => match u.as_str() {
            "mm" | "mm/h" | "mm/hr" | "millimeter" | "millimeters" => {
                RainRate::mm_per_hour(value).as_inches_per_hour()
            }
            "cm" => Depth::cm(value).as_inches(),
            _ => value, // in/h / unknown
        },
        RainTodayIn | RainLastMinIn => match u.as_str() {
            "mm" | "mm/h" | "mm/hr" | "millimeter" | "millimeters" => Depth::mm(value).as_inches(),
            "cm" => Depth::cm(value).as_inches(),
            _ => value, // in / unknown
        },
        LightningDistanceMi => match u.as_str() {
            "km" => Distance::km(value).as_miles(),
            "m" => Distance::meters(value).as_miles(),
            _ => value, // mi / unknown
        },
        FlowGpm => match u.as_str() {
            "l/min" | "lpm" | "l/m" => Flow::liters_per_minute(value).as_gallons_per_minute(),
            _ => value, // gpm / unknown
        },
        FlowTotalGalToday => match u.as_str() {
            "l" | "liter" | "liters" | "litre" | "litres" => Volume::liters(value).as_gallons(),
            _ => value, // gal / unknown
        },
        // Et0Today's canonical bus unit is MILLIMETERS (the one metric field:
        // the engine's ET math is mm-native). A station-class producer that
        // reports daily ET in inches (Davis WeatherLink's "ET (day)" on a
        // US-units HA install, mapped via `et0today`) must convert here, or
        // the mm bus reads 25.4x low (issue #4's missed-conversion half).
        Et0Today => match u.as_str() {
            "in" | "inch" | "inches" => Depth::inches(value).as_mm(),
            _ => value, // mm / unknown = already-canonical mm
        },
        VisibilityMi => match u.as_str() {
            "km" => Distance::km(value).as_miles(),
            "m" => Distance::meters(value).as_miles(),
            "ft" | "feet" => Distance::feet(value).as_miles(),
            _ => value, // mi / unknown
        },
        // A sky sensor may report a fraction or oktas instead of percent.
        CloudCoverPct => match u.as_str() {
            "fraction" | "ratio" => value * 100.0,
            "okta" | "oktas" => value / 8.0 * 100.0,
            _ => value, // % / unknown
        },
        // Unitless, already-canonical, or non-scalar fields: pass through.
        RhPct | SolarWm2 | UvIndex | Illuminance | WindBearingDeg | LightningCount | Pop
        | LeafWetness | RainTypeStr | ForecastDaily | ForecastHourly | RapidWindBearingDeg
        | BatteryV | PrecipType => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::weather_source::WeatherField::*;

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 0.01, "{a} != {b}");
    }

    #[test]
    fn et0_inches_convert_to_canonical_mm() {
        // Davis-style "ET (day)" in inches on a US-units install -> mm bus.
        approx(to_canonical(Et0Today, 0.18, Some("in")), 4.572);
        approx(to_canonical(Et0Today, 0.18, Some("inches")), 4.572);
        // Metric or unlabeled values are already canonical mm.
        approx(to_canonical(Et0Today, 4.6, Some("mm")), 4.6);
        approx(to_canonical(Et0Today, 4.6, None), 4.6);
    }

    #[test]
    fn temperature_celsius_and_glyph_variants() {
        approx(to_canonical(AirTempF, 22.0, Some("°C")), 71.6);
        approx(to_canonical(AirTempF, 22.0, Some("C")), 71.6);
        approx(to_canonical(AirTempF, 22.0, Some("celsius")), 71.6);
        approx(to_canonical(DewPointF, 0.0, Some("°C")), 32.0);
        approx(to_canonical(AirTempF, 295.15, Some("K")), 71.6);
    }

    #[test]
    fn fahrenheit_and_unknown_pass_through() {
        approx(to_canonical(AirTempF, 71.6, Some("°F")), 71.6);
        approx(to_canonical(AirTempF, 71.6, None), 71.6);
        approx(to_canonical(AirTempF, 71.6, Some("")), 71.6);
        approx(to_canonical(AirTempF, 71.6, Some("weird")), 71.6);
    }

    #[test]
    fn wind_pressure_rain_distance() {
        approx(to_canonical(WindMph, 10.0, Some("km/h")), 6.21);
        approx(to_canonical(WindGustMph, 5.0, Some("m/s")), 11.18);
        approx(to_canonical(WindMph, 10.0, Some("kn")), 11.51);
        approx(to_canonical(PressureInHg, 1013.0, Some("hPa")), 29.91);
        approx(to_canonical(PressureInHg, 101.3, Some("kPa")), 29.91);
        approx(to_canonical(PressureInHg, 101_300.0, Some("Pa")), 29.91);
        approx(to_canonical(PressureInHg, 1.013, Some("bar")), 29.91);
        approx(to_canonical(PressureInHg, 760.0, Some("mmHg")), 29.92);
        approx(to_canonical(PressureInHg, 14.7, Some("psi")), 29.93);
        approx(to_canonical(WindMph, 10.0, Some("ft/s")), 6.82);
        approx(to_canonical(RainTodayIn, 2.54, Some("cm")), 1.0);
        approx(to_canonical(FlowGpm, 37.85, Some("L/min")), 10.0);
        approx(to_canonical(FlowTotalGalToday, 37.85, Some("L")), 10.0);
        approx(to_canonical(VisibilityMi, 1609.344, Some("m")), 1.0);
        approx(to_canonical(VisibilityMi, 2640.0, Some("ft")), 0.5);
        approx(to_canonical(RainTodayIn, 25.4, Some("mm")), 1.0);
        approx(to_canonical(RainIntensityInHr, 25.4, Some("mm/h")), 1.0);
        approx(to_canonical(LightningDistanceMi, 10.0, Some("km")), 6.21);
    }

    #[test]
    fn unitless_passes_through() {
        approx(to_canonical(RhPct, 55.0, Some("%")), 55.0);
        approx(to_canonical(UvIndex, 7.0, Some("")), 7.0);
        approx(to_canonical(SolarWm2, 800.0, Some("W/m²")), 800.0);
    }
}
