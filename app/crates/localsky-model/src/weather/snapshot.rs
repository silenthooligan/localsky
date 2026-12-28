// The current conditions as every client gets them, and one reading with where
// it comes from. The store that keeps them up to date is the server's.

use crate::tempest::packets::StrikeEvent;
use serde::{Deserialize, Serialize};

/// One immutable snapshot of every value the dashboard renders. Rebuilt on
/// each Tempest packet and atomically swapped into the store. Cheap to
/// clone (it's `Arc`-wrapped before any client touches it).
///
/// Inside the store a reading nobody has reported is 0. As served it is
/// unknown: NaN here, `null` on the wire (`mask_unreported`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "test-support", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "test-support", schemars(rename = "WeatherSnapshot"))]
pub struct Snapshot {
    pub last_packet_epoch: i64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub air_temp_f: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub feels_like_f: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub dew_point_f: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub wet_bulb_f: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub rh_pct: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub pressure_inhg: f64,
    pub pressure_trend_inhg: Vec<(i64, f64)>,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub wind_lull_mph: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub wind_avg_mph: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub wind_gust_mph: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub wind_dir_deg: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub rapid_wind_mph: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub rapid_wind_dir: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub illuminance_lx: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub uv_index: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub solar_w_m2: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub rain_in_last_min: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub rain_in_today: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub rain_intensity_in_hr: f64,
    /// Reference evapotranspiration today (mm). From a source that reports ET0
    /// directly (HA-passthrough `et0today` / MQTT `et0_today` / Open-Meteo) or
    /// the native ET0 engine. 0.0 = unknown (engine falls back).
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub et0_today: f64,
    /// Instantaneous flow (US gpm) from a flow meter on a controller or a
    /// standalone pulse meter, plus cumulative flow today (US gal).
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub flow_gpm: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub flow_total_gal_today: f64,
    /// Probability of precipitation (%) from a forecast source's current step.
    /// `None` until a configured source actually provides Pop: a bare 0 here
    /// read as "certainly no rain" on installs whose sources never report it
    /// (the lightning_avg_dist_mi shape). Serialized null so HA shows unknown.
    #[serde(default)]
    pub pop_pct: Option<f64>,
    /// Leaf wetness (%) from a leaf-wetness sensor (Davis WLL soil/leaf,
    /// Ecowitt WH35). Display + history only. `None` = unknown / not reported:
    /// a bare 0.0 published as a confident bone-dry canopy reading between
    /// integration setup and the sensor's first report (same defect shape as
    /// `lightning_avg_dist_mi` above, same resolution).
    #[serde(default)]
    pub leaf_wetness_pct: Option<f64>,
    pub precip_type: u8, // 0=none 1=rain 2=hail
    pub lightning_count_last_min: u32,
    /// Strikes in the rolling one-hour buffer. DERIVED from that buffer on
    /// every write path (see apply_obs / apply_strikes), never carried
    /// forward: a carried value froze the counter at its last storm total
    /// once strikes stopped, which left a `numeric_state above: 0` alert
    /// permanently armed and silent.
    pub lightning_strikes_last_hour: u32,
    pub lightning_recent: Vec<StrikeEvent>,
    /// Average distance of the strikes detected in the reporting interval,
    /// miles. `None` when the interval had no strikes: the stations report a
    /// bare 0 there, and publishing that on a distance channel reads as a
    /// strike directly overhead (the most alarming value possible) instead of
    /// "no reading". For a distance that persists between strikes, use
    /// `last_strike_distance_mi`.
    #[serde(default)]
    pub lightning_avg_dist_mi: Option<f64>,
    /// Distance to the most recent strike still inside the one-hour buffer,
    /// miles. Sticky across quiet intervals and decays to `None` when the
    /// last strike ages out.
    pub last_strike_distance_mi: Option<f64>,
    pub last_strike_epoch: Option<i64>,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub battery_v: f64,
    #[serde(deserialize_with = "crate::weather::derived::deserialize_optional_reading")]
    pub battery_pct: f64,
    pub station_serial: String,
    pub hub_serial: String,
    /// Display name of the source currently driving these current-conditions
    /// (the source's config id, or "Demo" in the demo feeder). Empty
    /// only before the first reading. Lets the UI show real provenance instead
    /// of assuming Tempest.
    pub source_label: String,
    /// Priority of the live source that currently OWNS these current
    /// conditions. The arbiter lets a strictly-higher-priority live source take
    /// over, and a same-or-lower one only when the owner goes stale. 0 until a
    /// live source claims it. (A3 multi-source current-conditions arbitration.)
    #[serde(default)]
    pub owner_priority: i32,
    /// Epoch of the last LIVE write of each engine-critical field (0 = never).
    /// Legacy LAN-only freshness metadata; selected current fields also carry PER
    /// FIELD instead of the whole-snapshot last_packet_epoch, so a field that is
    /// only forecast-filled (or never provided by a live source while a partial
    /// live source keeps the snapshot "fresh") is NOT treated as a live station
    /// reading in a run/skip decision.
    #[serde(default)]
    pub air_temp_live_epoch: i64,
    #[serde(default)]
    pub wind_live_epoch: i64,
    #[serde(default)]
    pub rh_live_epoch: i64,
    /// Epoch of the last LIVE write of the current-rain fields (rain intensity /
    /// rain type), set ONLY by live writers (live_current=true). The engine's
    /// "currently raining" path consults this PER FIELD instead of the whole-
    /// snapshot last_packet_epoch, so a stale Open-Meteo current-precip value
    /// (a forecast fill, live_current=false) can never read as live station
    /// rain and hard-skip a dry day, even while a partial barometer-only live
    /// source keeps last_packet_epoch fresh. A regression guard.
    #[serde(default)]
    pub rain_live_epoch: i64,
    /// TRUE when a real LIVE local weather station is currently present and
    /// producing: at least one current-conditions field is owned by a
    /// `live_current=true` source (Tempest UDP, Ecowitt, Davis, Netatmo, YoLink,
    /// an MQTT station, demo, ...). FALSE for a cloud-only install where only a
    /// forecast source (Open-Meteo current, `live_current=false`) fills the
    /// current conditions.
    ///
    /// This is the canonical "is there a station?" signal. The DISPLAY layer
    /// reads `!has_live_station` as the cloud-only test, REPLACING the old
    /// Tempest-only `station_serial.is_empty() && battery_v <= 0.0` heuristic,
    /// which misclassified an Ecowitt/Davis/MQTT live station (no Tempest serial,
    /// no battery voltage) as cloud-only. Set by any LIVE writer: `apply_obs`
    /// always, and `apply_source_fields` whenever a `live_current=true` source
    /// actually claims a field. A forecast-only fill never sets it, so an
    /// Open-Meteo-only deployment keeps it `false`. Once any live source has
    /// claimed a field it stays `true` (carried forward via `..prev`), so a
    /// momentary gap between station packets does not flap it back to cloud-only.
    #[serde(default)]
    pub has_live_station: bool,
    /// Whether a station is set up, reporting or not. Filled when the snapshot
    /// is served; absent while there is no configuration to read it from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station_configured: Option<bool>,
    /// LOCAL calendar-day ordinal (num_days_from_ce) of the day
    /// `rain_in_today` currently accumulates for, stamped by every
    /// writer of that field (UDP day bucket, bus fill's own valid
    /// epoch). 0 = no writer yet. Server-internal bookkeeping: the
    /// observations-ledger writer gates its day-max upsert on this
    /// matching the row's date, so the first ticks after local midnight
    /// (before the accumulator resets) can never pin yesterday's total
    /// onto the new day's row. Never serialized.
    #[serde(skip)]
    pub rain_today_day_ordinal: i32,
    /// The source whose rain-today reading looks like per-minute rain
    /// rather than a since-midnight accumulation.
    ///
    /// Set when a live source reports a total that FELL inside the same
    /// local day. A real accumulator cannot do that; a per-minute entity
    /// mapped to a daily field does it constantly. Carried on the
    /// snapshot so the UI can name the specific source, instead of
    /// leaving the operator to find a warning in a log, which is exactly
    /// how this class of misconfiguration survives for months.
    #[serde(default)]
    pub rain_today_suspect_source: Option<String>,
    /// When that source's total first fell today (UNIX epoch). A gauge that
    /// resets at a set time falls at that time, so this is the time to
    /// propose for the source's `resets_at`.
    #[serde(default)]
    pub rain_today_suspect_epoch: Option<i64>,
    /// Current sky cover, percent, from whichever source owns it: a sky
    /// sensor, a nearby station's cloud report, or a model's current
    /// analysis. `None` when no source reports it; never read as clear.
    #[serde(default)]
    pub cloud_cover_pct: Option<f64>,
    /// Current horizontal visibility, miles. `None` when not reported.
    #[serde(default)]
    pub visibility_mi: Option<f64>,
    /// The sky right now, judged from every fresh reading, the sun at the
    /// site and the forecast hour (`engine::sky`). Computed when the
    /// snapshot is served, so it is `None` inside the store.
    #[serde(default)]
    pub sky: Option<crate::engine::sky::SkyNow>,
}

/// Whether a live LOCAL weather station is actually PRESENT for this deployment,
/// the single predicate the station-stale surfaces share so they cannot diverge.
///
/// A station counts as present once it has reported at least one packet
/// (`last_packet_epoch > 0`) OR has identified itself with a serial (non-empty
/// `station_serial`, covering a station that publishes a serial before its first
/// full observation). A cloud-only install (no station ever; only Open-Meteo
/// current) is NOT present.
///
/// Used by BOTH the in-page verdict-strip freshness pill and the /api/health
/// degradation check: a TempestUdp (or any live-station) source that has never
/// produced a packet on a no-station deployment is NOT "offline/degrading" and
/// must not raise a phantom "tempest_lan offline / degraded" banner. Only a
/// station that WAS present and then went quiet is stale. Available in both
/// features (the pill runs on the hydrate side) so the two surfaces share one
/// definition.
pub fn station_present(last_packet_epoch: i64, station_serial: &str) -> bool {
    last_packet_epoch > 0 || !station_serial.is_empty()
}

impl Snapshot {
    /// True once ANY source has produced a current-conditions reading: a
    /// live station packet (`last_packet_epoch`) or a cloud/forecast fill
    /// that claimed the headline (`source_label`). FALSE only in the
    /// boot/empty window, where every numeric field still holds
    /// `Snapshot::default()` zeros; the dashboard renders its warming-up
    /// skeleton there instead of presenting those zeros as readings.
    /// Mirrors `station_present`'s shape; available to both features (the
    /// hydrate-side hero consults it).
    pub fn has_any_reading(&self) -> bool {
        self.last_packet_epoch > 0 || !self.source_label.is_empty()
    }

    /// Whether to show what only a station measures. False when this home is
    /// known to have none; a station that has not reported yet counts.
    pub fn has_station(&self) -> bool {
        self.has_live_station || self.station_configured != Some(false)
    }

    /// Every plain numeric reading, with the name the store records its
    /// owner under. One missing from this list would be served as 0 when
    /// nobody reports it; `no_reading_is_served_as_zero_by_default` checks.
    pub fn readings_mut(&mut self) -> [(&'static str, &mut f64); 20] {
        [
            ("air_temp_f", &mut self.air_temp_f),
            ("rh_pct", &mut self.rh_pct),
            ("pressure_inhg", &mut self.pressure_inhg),
            ("wind_lull_mph", &mut self.wind_lull_mph),
            ("wind_avg_mph", &mut self.wind_avg_mph),
            ("wind_gust_mph", &mut self.wind_gust_mph),
            ("wind_dir_deg", &mut self.wind_dir_deg),
            ("rapid_wind_mph", &mut self.rapid_wind_mph),
            ("rapid_wind_dir", &mut self.rapid_wind_dir),
            ("illuminance_lx", &mut self.illuminance_lx),
            ("uv_index", &mut self.uv_index),
            ("solar_w_m2", &mut self.solar_w_m2),
            ("rain_in_last_min", &mut self.rain_in_last_min),
            ("rain_in_today", &mut self.rain_in_today),
            ("rain_intensity_in_hr", &mut self.rain_intensity_in_hr),
            ("et0_today", &mut self.et0_today),
            ("flow_gpm", &mut self.flow_gpm),
            ("flow_total_gal_today", &mut self.flow_total_gal_today),
            ("battery_v", &mut self.battery_v),
            // Computed from the voltage, so it is known when that is.
            ("battery_v", &mut self.battery_pct),
        ]
    }

    /// Every unknown reading as the 0 it was before API 2.8.0, for the pages
    /// that were opened before it.
    pub fn zero_unknowns(&mut self) {
        for (_, value) in self.readings_mut() {
            if value.is_nan() {
                *value = 0.0;
            }
        }
    }

    /// A snapshot in which nobody has reported anything: every reading is
    /// unknown. The page draws this until the first live update arrives, on
    /// the server and in the browser alike.
    pub fn unreported() -> Self {
        let mut snap = Self {
            feels_like_f: f64::NAN,
            dew_point_f: f64::NAN,
            wet_bulb_f: f64::NAN,
            ..Self::default()
        };
        for (_, value) in snap.readings_mut() {
            *value = f64::NAN;
        }
        snap
    }

    /// State-of-charge curve for the Tempest's lithium-titanate (LTO)
    /// battery. Piecewise-linear table copied verbatim from
    /// pyweatherflowudp's calc.py so this app's percentage matches what
    /// HA's WeatherFlow integration shows (and the WeatherFlow help docs
    /// at help.tempest.earth/.../Solar-Power-Rechargeable-Battery).
    /// Charges to 2.80 V; 2.70 is treated as 100% so a slightly degraded
    /// pack still reads "full".
    pub fn battery_pct_from_v(v: f64) -> f64 {
        const CURVE: &[(f64, f64)] = &[
            (2.00, 0.0),
            (2.10, 5.0),
            (2.15, 10.0),
            (2.16, 20.0),
            (2.19, 30.0),
            (2.20, 40.0),
            (2.23, 50.0),
            (2.28, 60.0),
            (2.32, 70.0),
            (2.40, 80.0),
            (2.50, 90.0),
            (2.52, 95.0),
            (2.70, 100.0),
        ];
        if v <= CURVE[0].0 {
            return CURVE[0].1;
        }
        if v >= CURVE[CURVE.len() - 1].0 {
            return CURVE[CURVE.len() - 1].1;
        }
        for w in CURVE.windows(2) {
            let (l, r) = (w[0], w[1]);
            if v >= l.0 && v <= r.0 {
                let slope = (r.1 - l.1) / (r.0 - l.0);
                return l.1 + slope * (v - l.0);
            }
        }
        0.0
    }
}

/// An accepted current value travels with its own evidence. Transport locality
/// and measurement nature are independent: an NWS observation is measured,
/// while a model's current interval remains an estimate.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "test-support", derive(schemars::JsonSchema))]
pub struct CurrentWeatherSample {
    pub value: f64,
    pub source_id: String,
    pub observed_epoch: i64,
    pub max_age_s: i64,
    pub measured: bool,
    #[serde(default)]
    pub selection_reason: String,
}

impl CurrentWeatherSample {
    pub fn summary_at(&self, now: i64) -> String {
        let age = now.saturating_sub(self.observed_epoch);
        let time = if self.observed_epoch <= 0 || self.observed_epoch > now {
            "report time unknown".into()
        } else if age > self.max_age_s {
            format!("stale · {}m old", age / 60)
        } else if age < 60 {
            "just reported".into()
        } else {
            format!("{}m old", age / 60)
        };
        format!(
            "{} · {} · {time}",
            crate::config::kind_labels::friendly_source_name(&self.source_id),
            if self.measured {
                "measured"
            } else {
                "estimated"
            }
        )
    }
}
