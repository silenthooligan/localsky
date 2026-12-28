// Who owns a reading: the key a field's owner is kept under, and when an owner
// has been silent for too long. The rules that choose an owner need the store.

/// How long a live station's last reading is considered "fresh" when a source
/// has no configured `max_age_s`. While a source has stamped a field within this
/// window, a same-or-lower contender (and a forecast fill) won't overwrite it
/// (see apply_source_fields). Tempest packets land ~every minute, so 10 minutes
/// tolerates a few missed packets without letting another source take over.
///
/// This is the FALLBACK only: every freshness check now consults the writing
/// source's PER-SOURCE `max_age` (see `LiveWeatherStore::max_age_for`) so a slow
/// cloud source (Open-Meteo / NWS / Met.no refresh every ~30 min) is not judged
/// stale at 10 min and demoted out from under a user pin (the owner's wind bug:
/// a 1800s-cadence pinned cloud lost wind to a 60s Tempest at the 600s mark).
#[cfg(feature = "ssr")]
pub const LIVE_FRESHNESS_SECS: i64 = 600;

/// Per-field current-conditions ownership: maps a `WeatherField` to the stable
/// snapshot-field key the arbiter tracks ownership under. `None` for fields that
/// don't ride this scalar snapshot (string/forecast variants). The keys are the
/// snapshot struct field names so a reader can correlate.
#[cfg(feature = "ssr")]
pub fn field_owner_key(f: crate::weather::field::WeatherField) -> Option<&'static str> {
    use crate::weather::field::WeatherField::*;
    Some(match f {
        AirTempF => "air_temp_f",
        DewPointF => "dew_point_f",
        RhPct => "rh_pct",
        WindMph => "wind_avg_mph",
        WindGustMph => "wind_gust_mph",
        WindBearingDeg => "wind_dir_deg",
        PressureInHg => "pressure_inhg",
        SolarWm2 => "solar_w_m2",
        UvIndex => "uv_index",
        Illuminance => "illuminance_lx",
        RainTodayIn => "rain_in_today",
        RainIntensityInHr => "rain_intensity_in_hr",
        LightningCount => "lightning_count_last_min",
        LightningDistanceMi => "lightning_avg_dist_mi",
        Et0Today => "et0_today",
        FlowGpm => "flow_gpm",
        FlowTotalGalToday => "flow_total_gal_today",
        Pop => "pop_pct",
        LeafWetness => "leaf_wetness_pct",
        // The integrated total is what competes: a station reporting
        // minutes and one reporting a since-midnight figure are two
        // claims on the same reading.
        RainLastMinIn => "rain_in_today",
        WindLullMph => "wind_lull_mph",
        RapidWindMph => "rapid_wind_mph",
        RapidWindBearingDeg => "rapid_wind_dir",
        BatteryV => "battery_v",
        PrecipType => "precip_type",
        CloudCoverPct => "cloud_cover_pct",
        VisibilityMi => "visibility_mi",
        RainTypeStr | ForecastDaily | ForecastHourly => return None,
    })
}

/// Public accessor for `field_owner_key`: the stable snapshot-field key the
/// per-field arbiter (and the user override map) tracks ownership under, for a
/// `WeatherField`. `None` for fields that don't ride the scalar snapshot
/// (string / structured-forecast variants). The override-install path in
/// `runtime` uses this to key `set_field_overrides` the same way the arbiter does.
#[cfg(feature = "ssr")]
pub fn override_owner_key(f: crate::weather::field::WeatherField) -> Option<&'static str> {
    field_owner_key(f)
}

/// Whether the owner recorded at `(owner_epoch, owner_label)` is STALE as of
/// `at`, measured against the OWNER's configured `max_age` (per-source, falling
/// back to `LIVE_FRESHNESS_SECS`). Centralizes the freshness comparison so every
/// arbitration path (live claim, forecast fill, cloud fill, override decision)
/// judges a source by ITS OWN cadence instead of the one hardcoded 600s window.
#[cfg(feature = "ssr")]
pub fn owner_is_stale(max_age: i64, owner_epoch: i64, at: i64) -> bool {
    owner_epoch <= 0 || owner_epoch > at || at.saturating_sub(owner_epoch) > max_age
}

/// Who currently owns the CURRENT-RAIN field (`rain_intensity_in_hr`) in the
/// merge, surfaced for the refresher's 3-tier honest rain gate. `is_live` is
/// true when a LIVE local station owns the rate freshly (a real gauge: always
/// observation-grade `Measured` rain); false when only the cloud-fill tier owns
/// it. `label` is the owning source's config id (or `TEMPEST_LABEL`) so the
/// refresher can map a cloud owner to its honest rain nature (NWS observation,
/// NOAA MRMS radar QPE, every model provider forecast). `None` from
/// `rain_owner` means no source has written the rain field yet (the gate falls
/// back to the model forecast, nature Model).
#[cfg(feature = "ssr")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RainOwner {
    /// Nature from the booted source kind, never inferred from its configurable id.
    pub nature: crate::model::RainNature,
    /// The owning source's label (config id, or `TEMPEST_LABEL` for the UDP path).
    pub label: String,
    /// True when a LIVE local station owns the rain rate freshly (observation-
    /// grade `Measured`); false when the cloud-fill tier owns it.
    pub is_live: bool,
    /// Whether that owner is still FRESH as of the query instant, judged by the
    /// owner's own `max_age`. A stale cloud owner still names the last cloud that
    /// filled rain; the refresher only surfaces an observation/radar rate while
    /// it is fresh.
    pub is_fresh: bool,
}
