// What holds for the engine whatever the weather and the yard: the water budget
// and the rules that let a zone start, tried on random input.
//
// Every run draws the same cases, so a failure is a change in the code and not
// luck. To look further than the gate does:
//   PROPTEST_CASES=100000 PROPTEST_RNG_SEED=7 cargo test -p localsky-model --test engine_rules
// A failure prints the shortest input that still fails.

use chrono::{Days, NaiveDate};
use proptest::prelude::*;
use proptest::sample::{select, subsequence};
use proptest::test_runner::RngSeed;

use localsky_model::config::schema::{
    GrassSpecies, SkipRuleParams, SoilTexture, SprinklerType, WateringRestriction,
};
use localsky_model::engine::budget::{compute_zone, BalanceGlobals, ZoneBalanceInputs};
use localsky_model::engine::calendar::Calendar;
use localsky_model::engine::clock::{DayMarker, DecisionTime};
use localsky_model::engine::cycle_soak::split;
use localsky_model::engine::dispatch_window::WindowKind;
use localsky_model::engine::forecast_bias::BiasModel;
use localsky_model::engine::skip_rules::{
    decide_traced, evaluate_decisions, evaluate_with, Inputs, LiveReadings, ZoneSoil,
};
use localsky_model::engine::soil_schedule::{
    plan_zone_with_coverage, ZoneDayEvidence, ZoneSoilParams,
};
use localsky_model::engine::water_balance::{resolve_capture_efficiency, step, ZoneWaterState};
use localsky_model::forecast::snapshot::{DailyEntry, ForecastSnapshot, HourlyEntry};
use localsky_model::gates_catalog::builtin_rule_catalog;
use localsky_model::model::RainNature;
use localsky_model::units::in_to_mm;

/// Rounding in sums of a few hundred millimeters.
const ROUNDING_MM: f64 = 1e-9;

fn config() -> ProptestConfig {
    let asked = ProptestConfig::default();
    ProptestConfig {
        rng_seed: match asked.rng_seed {
            RngSeed::Random => RngSeed::Fixed(306),
            named => named,
        },
        // An input that fails belongs in a test of its own, not in a file here.
        failure_persistence: None,
        ..asked
    }
}

/// Nothing, or a depth up to `most`: most days are dry.
fn depth(most: f64) -> impl Strategy<Value = f64> {
    prop_oneof![Just(0.0), 0.0..most]
}

fn texture() -> impl Strategy<Value = SoilTexture> {
    use SoilTexture::*;
    select(vec![
        Sand, LoamySand, SandyLoam, Loam, SiltLoam, ClayLoam, Clay,
    ])
}

fn species() -> impl Strategy<Value = GrassSpecies> {
    use GrassSpecies::*;
    select(vec![
        StAugustine,
        Bermuda,
        Zoysia,
        Bahia,
        Centipede,
        KentuckyBluegrass,
        TallFescue,
        PerennialRyegrass,
        Kikuyu,
        OrnamentalShrubs,
        VegetableGarden,
        DripXeriscape,
        Other,
    ])
}

// ---- The water budget ----

/// What a day does to the soil, in millimeters: taken by the plants, fallen as
/// rain, arrived from irrigation.
fn soil_days() -> impl Strategy<Value = Vec<(f64, f64, f64)>> {
    prop::collection::vec((0.0..15.0f64, depth(120.0), depth(40.0)), 0..40)
}

proptest! {
    #![proptest_config(config())]

    /// The soil never holds less than nothing or more than it can.
    #[test]
    fn the_soil_stays_between_empty_and_full(
        capacity in 1.0..400.0f64,
        start in 0.0..=1.0f64,
        efficiency in 0.0..=1.0f64,
        days in soil_days(),
    ) {
        let mut soil = ZoneWaterState { depletion_mm: start * capacity };
        for (taken, rain, irrigation) in days {
            let missing = step(&mut soil, taken, rain, irrigation, efficiency, capacity);
            prop_assert!((0.0..=capacity).contains(&missing), "{missing} of {capacity} mm");
            prop_assert_eq!(missing, soil.depletion_mm);
        }
    }

    /// Water in is water out plus the change in the soil. The two differ only by
    /// what runs off full soil and by what the plants go without in empty soil.
    #[test]
    fn no_water_appears_or_goes_missing(
        capacity in 1.0..400.0f64,
        start in 0.0..=1.0f64,
        efficiency in 0.0..=1.0f64,
        days in soil_days(),
    ) {
        let mut soil = ZoneWaterState { depletion_mm: start * capacity };
        for (taken, rain, irrigation) in days {
            let before = soil.depletion_mm;
            let after = step(&mut soil, taken, rain, irrigation, efficiency, capacity);
            let arrived = rain * resolve_capture_efficiency(efficiency) + irrigation;
            let left_over = arrived - taken - (before - after);
            if left_over > ROUNDING_MM {
                prop_assert_eq!(after, 0.0, "{} mm ran off soil that was not full", left_over);
            } else if left_over < -ROUNDING_MM {
                prop_assert_eq!(after, capacity, "{} mm short in soil that was not empty", -left_over);
            }
        }
    }
}

const NOW: i64 = 1_790_000_000;

/// A zone in the middle of its week, the rain behind it and the forecast ahead.
fn week() -> impl Strategy<Value = (ZoneBalanceInputs, BalanceGlobals, ForecastSnapshot)> {
    let zone = (
        0.0..4.0f64,
        0u32..10,
        depth(60.0),
        0u32..14_400,
        prop::option::of(0i64..20),
        prop::option::of(depth(60.0)),
        depth(120.0),
        0u32..10,
        depth(200.0),
    );
    let fallen = prop::collection::vec(depth(100.0), 0..8);
    let days_ahead = prop::collection::vec(
        (prop::option::of(depth(4.0)), prop::option::of(0u32..=100)),
        8,
    );
    let hourly_in = prop::option::of(depth(0.02));
    let refreshed_hours_ago = 0i64..9;
    (zone, fallen, days_ahead, hourly_in, refreshed_hours_ago).prop_map(
        |(zone, fallen, days_ahead, hourly_in, refreshed_hours_ago)| {
            let (target, sessions, throughput, cap, ran_days_ago, last, applied, done, rain_cap) =
                zone;
            let zone = ZoneBalanceInputs {
                slug: "front".into(),
                name: "Front".into(),
                weekly_budget_in: target,
                sessions_per_week: sessions,
                throughput_mm_hr: throughput,
                max_dur_s: cap,
                last_run_epoch: ran_days_ago.map_or(0, |days| NOW - days * 86_400),
                last_session_applied_mm: last,
                applied_trailing_mm: applied,
                sessions_done: done,
                target_inferred: false,
                rain_cap_mm: rain_cap,
                rain_cap_inferred: false,
            };
            let globals = BalanceGlobals {
                now_epoch: NOW,
                calendar: Calendar::fixed_offset(-4 * 3600).expect("an offset within a day"),
                session_rain_defer_in: 0.10,
                observed_rain_mm: fallen.iter().sum(),
                observed_rain_source: "gauge".into(),
                observed_rain_days_mm: fallen,
                bias: BiasModel::identity(),
            };
            let forecast = ForecastSnapshot {
                last_refresh_epoch: NOW - refreshed_hours_ago * 3600,
                source_reachable: true,
                daily: (0i64..)
                    .zip(days_ahead)
                    .map(|(day, (rain, chance))| DailyEntry {
                        day_marker: DayMarker::inside_local_day(NOW + day * 86_400),
                        precip_sum_in: rain,
                        precip_probability_max: chance,
                        ..Default::default()
                    })
                    .collect(),
                hourly: (0i64..48)
                    .map(|hour| HourlyEntry {
                        time_epoch: NOW - NOW % 3600 + hour * 3600,
                        precip_in: hourly_in,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            };
            (zone, globals, forecast)
        },
    )
}

proptest! {
    #![proptest_config(config())]

    /// What a week still needs is never below zero or above its target, and with
    /// what rain and watering already gave it is the target. No rain counts twice.
    #[test]
    fn the_week_adds_up_to_its_target((zone, globals, forecast) in week()) {
        let budget = compute_zone(&zone, &globals, &forecast);
        let target = in_to_mm(zone.weekly_budget_in);
        prop_assert!((0.0..=target).contains(&budget.needed_mm), "{} of {target} mm", budget.needed_mm);
        let counted = budget.observed_rain_credited_mm;
        prop_assert!((0.0..=globals.observed_rain_mm).contains(&counted), "{counted} mm of rain counted");
        let given = counted + zone.applied_trailing_mm + budget.forecast_credit_mm;
        if budget.needed_mm > 0.0 {
            prop_assert!((given + budget.needed_mm - target).abs() < ROUNDING_MM);
        } else {
            prop_assert!(given >= target - ROUNDING_MM);
            prop_assert_eq!(budget.today_seconds, 0, "a covered week waters nothing");
        }
    }

    /// A weekly run is never longer than the zone's cap.
    #[test]
    fn a_weekly_run_keeps_its_cap((zone, globals, forecast) in week()) {
        let budget = compute_zone(&zone, &globals, &forecast);
        prop_assert!(budget.today_seconds <= zone.max_dur_s, "{} s", budget.today_seconds);
    }
}

/// A zone on the soil model and what is known of its last days.
fn soil_zone() -> impl Strategy<Value = (ZoneSoilParams, Vec<ZoneDayEvidence>, Vec<NaiveDate>)> {
    let zone = (
        texture(),
        species(),
        prop::option::of(20.0..900.0f64),
        prop::option::of(0.0..=1.0f64),
        -60.0..60.0f64,
        depth(1.0),
        depth(60.0),
        0u32..14_400,
        prop::option::of(depth(150.0)),
        prop::option::of(depth(4.0)),
        prop::option::of(20.0..100.0f64),
    );
    let days = prop::collection::vec(
        (
            prop::option::of(0.0..12.0f64),
            depth(80.0),
            prop_oneof![Just(0i64), 0i64..7200],
            prop::bool::weighted(0.1),
        ),
        0..15,
    );
    (zone, days).prop_map(|(zone, days)| {
        let (texture, species, root, mad, latitude, capture, throughput, cap, rain_cap, week, soil) =
            zone;
        let zone = ZoneSoilParams {
            slug: "front".into(),
            species,
            texture,
            root_depth_mm: root,
            mad_pct: mad,
            latitude_deg: latitude,
            capture_efficiency: capture,
            sprinkler_type: SprinklerType::Spray,
            throughput_mm_hr: throughput,
            max_dur_s: cap,
            explicit_rain_cap_mm: rain_cap,
            explicit_weekly_budget_in: week,
            soil_temp_f: soil,
        };
        let first = NaiveDate::from_ymd_opt(2026, 6, 1).expect("a date");
        let mut evidence = Vec::new();
        let mut unknown_rain = Vec::new();
        for (n, (et0_mm, gross_rain_mm, applied_valve_s, rain_unknown)) in (0u64..).zip(days) {
            let date = first + Days::new(n);
            evidence.push(ZoneDayEvidence {
                date,
                et0_mm,
                gross_rain_mm,
                applied_valve_s,
            });
            if rain_unknown {
                unknown_rain.push(date);
            }
        }
        (zone, evidence, unknown_rain)
    })
}

proptest! {
    #![proptest_config(config())]

    /// A soil plan keeps the deficit within the root zone and the run within its
    /// cap, waters only a zone that is due, and gives no more than the owner's
    /// weekly target leaves.
    #[test]
    fn a_soil_run_keeps_its_cap_and_the_weekly_target(
        (zone, evidence, unknown_rain) in soil_zone(),
        rain_ahead in prop::option::of(depth(60.0)),
        delivered in depth(120.0),
    ) {
        let plan = plan_zone_with_coverage(&zone, &evidence, rain_ahead, delivered, None, &unknown_rain);
        let capacity = zone.taw_mm();
        prop_assert!((0.0..=capacity).contains(&plan.depletion_mm), "{} of {capacity} mm", plan.depletion_mm);
        prop_assert!((0.0..=capacity).contains(&plan.raw_mm));
        prop_assert!(plan.planned_seconds <= zone.max_dur_s, "{} s", plan.planned_seconds);
        if plan.planned_seconds > 0 {
            prop_assert!(plan.due && plan.deferred_reason.is_none());
        }
        if let Some(target) = zone.explicit_weekly_budget_in.filter(|target| *target > 0.0) {
            let given = f64::from(plan.planned_seconds) / 3600.0 * zone.throughput_mm_hr;
            let left = (in_to_mm(target) - delivered).max(0.0);
            let half_a_second = zone.throughput_mm_hr / 7200.0;
            prop_assert!(given <= left + half_a_second + ROUNDING_MM, "{given} mm where {left} were left");
        }
    }

    /// The cycles of a run add up to the run. On a controller that takes whole
    /// minutes they add up to the run in whole minutes, and none is empty.
    #[test]
    fn the_cycles_add_up_to_the_run(
        seconds in 1u32..14_400,
        rate in 0.02..80.0f64,
        soil in texture(),
        slope in 0.0..20.0f64,
        soak in 0u32..60,
    ) {
        let cycles = split(seconds, rate, soil, slope, soak, 1);
        prop_assert_eq!(cycles.iter().map(|c| c.run_seconds).sum::<u32>(), seconds);
        prop_assert_eq!(cycles.last().map(|c| c.soak_seconds), Some(0));
        let whole_minutes = split(seconds, rate, soil, slope, soak, 60);
        let told: u32 = whole_minutes.iter().map(|c| c.run_seconds).sum();
        prop_assert_eq!(told, seconds.div_ceil(60) * 60);
        prop_assert!(whole_minutes.iter().all(|c| c.run_seconds >= 60 && c.run_seconds % 60 == 0));
    }
}

// ---- What lets a zone start ----

const ZONES: [&str; 3] = ["front", "back", "beds"];

/// The weather of a morning: what is measured, and what is ahead.
fn weather() -> impl Strategy<Value = Inputs> {
    let measured = (
        -20.0..115.0f64,
        0.0..60.0f64,
        depth(3.0),
        prop::option::of(depth(2.0)),
        0.0..=100.0f64,
        depth(3.0),
        select(vec![
            RainNature::Measured,
            RainNature::RadarQpe,
            RainNature::Model,
        ]),
        select(vec![
            LiveReadings::Station,
            LiveReadings::Station,
            LiveReadings::ForecastFallback,
            LiveReadings::Unavailable,
        ]),
        prop::option::of(20.0..90.0f64),
        0u32..30,
    );
    let ahead = (
        prop::option::of(depth(3.0)),
        prop::option::of(0u32..=100),
        prop::option::of(depth(3.0)),
        prop::option::of(depth(3.0)),
        prop::option::of(depth(3.0)),
        0.0..60.0f64,
        prop::option::of(0.0..60.0f64),
        prop::option::of(-20.0..90.0f64),
        prop::option::of(-20.0..90.0f64),
        -10.0..115.0f64,
        select(vec![WindowKind::PreDawn, WindowKind::PostSunrise]),
        prop::bool::weighted(0.2),
    );
    (measured, ahead).prop_map(|(measured, ahead)| {
        let (temp, wind, rain, rate, humidity, recent, nature, live, soil_temp, dry_days) =
            measured;
        let (
            tomorrow,
            chance,
            three_days,
            four_hours,
            today,
            wind_max,
            wind_window,
            low,
            window_low,
            high,
            window,
            stale,
        ) = ahead;
        Inputs {
            temp_now_f: temp,
            wind_now_mph: wind,
            rain_today_in: rain,
            rain_intensity_now_in_hr: rate,
            rain_nature: nature,
            humidity_now_pct: humidity,
            forecast_in: tomorrow,
            rain_tomorrow_prob_pct: chance,
            rain_3day_weighted_in: three_days,
            rain_7day_weighted_in: three_days,
            rain_next_4h_in: four_hours,
            rain_observed_recent_in: rain + recent,
            wind_max_today_mph: wind_max,
            wind_window_max_mph: wind_window,
            run_window: window,
            window_min_temp_f: window_low,
            temp_min_24h_f: low,
            temp_max_3day_f: high,
            heat_index_max_3day_f: high,
            days_since_significant_rain: dry_days,
            max_wind_mph: 15.0,
            min_temp_f: 38.0,
            rain_skip_in: 0.25,
            soil_temp_yard_min_f: soil_temp,
            soil_temp_yard_max_f: soil_temp,
            frost_skip_soil_f: 35.0,
            live_readings: live,
            forecast_stale: stale,
            rain_today_forecast_in: today,
            ..Default::default()
        }
    })
}

/// What the owner says about a zone, or the yard, besides the weather.
fn wish() -> impl Strategy<Value = &'static str> {
    select(vec!["auto", "auto", "run", "skip"])
}

/// A moment and the yard's distance from UTC, in seconds.
fn moment() -> impl Strategy<Value = (i64, i64)> {
    // Offsets of a quarter of an hour exist, from 12 hours behind to 14 ahead.
    (
        1_760_000_000i64..1_900_000_000,
        (-48i64..=56).prop_map(|n| n * 900),
    )
}

/// A morning's question: the weather, the yard, the owner's holds and wishes,
/// and which of the rules the owner switched off. The wishes for single zones
/// come beside it, since the engine keeps them in a map without an order.
fn morning() -> impl Strategy<Value = (Inputs, Vec<(String, String)>, SkipRuleParams)> {
    let zone = (
        prop::option::of(0.0..=100.0f64),
        prop::bool::weighted(0.3),
        40.0..100.0f64,
        0.0..60.0f64,
        any::<bool>(),
        prop::bool::weighted(0.1),
        wish(),
    );
    let yard = (
        prop::bool::weighted(0.05),
        prop::bool::weighted(0.1),
        prop::bool::weighted(0.1),
        prop::option::weighted(0.2, -200_000i64..200_000),
        wish(),
        wish(),
        any::<bool>(),
    );
    let rules: Vec<&'static str> = builtin_rule_catalog().iter().map(|rule| rule.0).collect();
    let count = rules.len();
    (
        weather(),
        prop::collection::vec(zone, 1..=ZONES.len()),
        yard,
        subsequence(rules, 0..=count),
        any::<bool>(),
        moment(),
    )
        .prop_map(
            |(weather, zones, yard, off, quarantine, (epoch, offset_s))| {
                let (restart, paused, dry_run, pause_ends, global, tomorrow, is_tomorrow) = yard;
                let calendar =
                    Calendar::fixed_offset(offset_s as i32).expect("an offset within a day");
                let mut wishes = Vec::new();
                let mut soil_zones = Vec::new();
                for (slug, zone) in ZONES.iter().zip(zones) {
                    let (pct, probe, saturation, floor, on_soil_model, no_plan, wished) = zone;
                    wishes.push((slug.to_string(), wished.to_string()));
                    soil_zones.push(ZoneSoil {
                        slug: slug.to_string(),
                        name: slug.to_string(),
                        pct,
                        probe_configured: probe,
                        saturation_pct: saturation,
                        target_min_pct: floor,
                        governed_by_soil_model: on_soil_model,
                        planning_forecast_unavailable: no_plan,
                        sprinkler_type: SprinklerType::Spray,
                    });
                }
                let inputs = Inputs {
                    soil_zones,
                    restart_required: restart,
                    is_paused: paused,
                    is_dry_run: dry_run,
                    pause_until_epoch: pause_ends.map_or(0, |ends| epoch + ends),
                    calendar,
                    when: DecisionTime::at(calendar, epoch),
                    override_tomorrow: tomorrow.into(),
                    is_tomorrow,
                    global_override: global.into(),
                    ..weather
                };
                let params = SkipRuleParams {
                    disabled_rules: off.into_iter().map(String::from).collect(),
                    soil_quarantine_enabled: quarantine,
                    ..Default::default()
                };
                (inputs, wishes, params)
            },
        )
}

/// A watering rule: hours that are closed, days that are open, and the zones it
/// is for (all when none is named).
fn restriction() -> impl Strategy<Value = WateringRestriction> {
    (
        prop::option::of((0u8..24, 0u8..=24)),
        prop::collection::vec(0u8..7, 0..7),
        subsequence(ZONES.to_vec(), 0..=2),
        prop::bool::weighted(0.9),
    )
        .prop_map(|(closed, open_days, zones, enabled)| WateringRestriction {
            id: "district".into(),
            name: "District".into(),
            enabled,
            forbidden_hour_start: closed.map(|hours| hours.0),
            forbidden_hour_end: closed.map(|hours| hours.1),
            allowed_weekdays: open_days,
            zones: zones.into_iter().map(String::from).collect(),
            ..Default::default()
        })
}

/// Whether the rule closes this zone at this moment, worked out from the numbers
/// alone and without the engine's calendar.
fn closes(rule: &WateringRestriction, zone: &str, epoch: i64, offset_s: i64) -> bool {
    let local = epoch + offset_s;
    let hour = (local.rem_euclid(86_400) / 3600) as u8;
    // 1 January 1970 was a Thursday, and the days count from Sunday.
    let weekday = (local.div_euclid(86_400) + 4).rem_euclid(7) as u8;
    let closed_hour = match (rule.forbidden_hour_start, rule.forbidden_hour_end) {
        (Some(from), Some(to)) if from <= to => (from..to).contains(&hour),
        (Some(from), Some(to)) => hour >= from || hour < to,
        _ => false,
    };
    let closed_day = !rule.allowed_weekdays.is_empty() && !rule.allowed_weekdays.contains(&weekday);
    let for_zone = rule.zones.is_empty() || rule.zones.iter().any(|slug| slug == zone);
    rule.enabled && for_zone && (closed_hour || closed_day)
}

proptest! {
    #![proptest_config(config())]

    /// A zone inside a watering restriction never starts, whatever the owner
    /// forces or switches off, and a zone outside one is not held for it.
    #[test]
    fn a_zone_inside_a_restriction_never_starts(
        (inputs, wishes, params) in morning(),
        rules in prop::collection::vec(restriction(), 1..4),
        (epoch, offset_s) in moment(),
    ) {
        let calendar = Calendar::fixed_offset(offset_s as i32).expect("an offset within a day");
        let inputs = Inputs {
            calendar,
            when: DecisionTime::at(calendar, epoch),
            zone_overrides: wishes.into_iter().collect(),
            watering_restrictions: rules.clone(),
            ..inputs
        };
        for zone in evaluate_decisions(&inputs, &params, &[], &()).zones {
            if rules.iter().any(|rule| closes(rule, &zone.zone_slug, epoch, offset_s)) {
                prop_assert_eq!(&zone.verdict, "skip", "{:?}", zone);
            } else {
                prop_assert!(zone.verdict != "skip" || zone.reason_code != "restrictions", "{zone:?}");
            }
        }
    }

    /// The same inputs give the same decision, in whatever order the wishes for
    /// the zones were stored.
    #[test]
    fn the_same_morning_gets_the_same_answer((inputs, wishes, params) in morning()) {
        let first = Inputs {
            zone_overrides: wishes.iter().cloned().collect(),
            ..inputs.clone()
        };
        let second = Inputs {
            zone_overrides: wishes.into_iter().rev().collect(),
            ..inputs
        };
        let one = evaluate_decisions(&first, &params, &[], &());
        let two = evaluate_decisions(&second, &params, &[], &());
        prop_assert_eq!(one.skip_check, two.skip_check);
        prop_assert_eq!(one.trace, two.trace);
        prop_assert_eq!(one.zones, two.zones);
        prop_assert_eq!(one.force_overrode_guard, two.force_overrode_guard);
    }

    /// The account of a decision ends in the decision that was made, and names
    /// the same reason.
    #[test]
    fn the_account_matches_the_decision((inputs, _, params) in morning()) {
        let made = evaluate_with(&inputs, &params);
        let account = decide_traced(&inputs, &params);
        prop_assert_eq!(
            (made.verdict, made.reason, made.reason_code),
            (account.verdict, account.reason, account.reason_code)
        );
    }
}
