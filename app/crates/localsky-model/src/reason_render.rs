//! The engine's sentences as a page shows them, in the reader's units.
//!
//! The engine writes each sentence once, with its values in it (a [`Text`]).
//! `engine_*` below is that sentence in the reader's units, in the engine's own
//! words; for an imperial reader it is the engine's plain string to the letter
//! (`imperial_identity` holds it). `render_*` and [`plain_watering_reason`] say
//! the same in a page's words. No wording and no unit is written here a second
//! time: a sentence from before the values traveled is read back by
//! [`Text::from_record`].
//!
//! Pure data over the shared serde types, so it compiles for the browser too.

use crate::measure::Text;
use crate::model::{DayVerdict, DecisionTrace, RuleEval, SkipCheck, ZoneVerdict};
use crate::plan_words::plan_words;
use crate::units::UnitPrefs;

/// A stored or streamed reason as a page shows it, in the viewer's units.
pub fn plain_watering_reason(reason: &str, p: UnitPrefs) -> String {
    render_reason(reason, &Text::default(), p)
}

/// The same for a reason that travels with its `Text`.
pub fn render_reason(plain: &str, beside: &Text, p: UnitPrefs) -> String {
    in_words(&engine_words(plain, beside, p))
}

/// The reason beside a day of the week ahead. The engine judges each day as if
/// it were that morning, so it says "now", "today" and "tomorrow"; beside a
/// later day those words would name the wrong one.
pub fn render_day_reason(day: &DayVerdict, p: UnitPrefs) -> String {
    let said = render_reason(&day.reason, &day.reason_text, p);
    if day.day_offset == 0 {
        return said;
    }
    [
        ("Rain expected today", "Rain expected"),
        ("Rain tomorrow", "Rain the day after"),
        (
            "Heavy rain in the next 3 days",
            "Heavy rain in the 3 days from then",
        ),
        ("Too windy today", "Too windy"),
        ("Freeze in the next 24 hours", "Freeze that day"),
        ("Freeze risk now", "Freeze risk that morning"),
    ]
    .into_iter()
    .find_map(|(that_morning, from_here)| {
        said.strip_prefix(that_morning)
            .map(|rest| format!("{from_here}{rest}"))
    })
    .unwrap_or(said)
}

/// The same after "Not watering today: ", where it stands in the middle of a
/// sentence.
pub fn render_hold(plain: &str, beside: &Text, p: UnitPrefs) -> String {
    let said = render_reason(plain, beside, p);
    let mut letters = said.chars();
    let said = match letters.next() {
        Some(first) => first.to_lowercase().chain(letters).collect(),
        None => said,
    };
    said.strip_prefix(crate::voice::REASON_WAITS_FOR_TOMORROW)
        .unwrap_or(&said)
        .trim_end_matches('.')
        .to_string()
}

/// `SkipCheck.reason` as a page shows it, in the viewer's units.
pub fn render_skip_reason(s: &SkipCheck, p: UnitPrefs) -> String {
    in_words(&engine_skip_reason(s, p))
}

/// A decision's reason as a page shows it, in the viewer's units.
pub fn render_trace_reason(trace: &DecisionTrace, p: UnitPrefs) -> String {
    in_words(&engine_trace_reason(trace, p))
}

/// What one check compared, as a page shows it: "30°F, limit 36°F".
pub fn render_rule_detail(r: &RuleEval, p: UnitPrefs) -> String {
    let text = engine_rule_detail(r, p);
    let Some((reading, limit)) = text.split_once(" vs ") else {
        return text;
    };
    let reading = reading
        .replace(" weighted", "")
        .replace(" next 4h", " in the next 4 hours")
        .replace(" measured today", " today")
        .replace(" at full weight (no probability reported)", "")
        .replace("24h low ", "low of ")
        .replace("tightest ", "")
        .replace(" \u{d7} ", " at ")
        .replace("% = ", "% counts as ");
    let limit = [" threshold", " min", " max", " floor", " skip"]
        .iter()
        .find_map(|word| limit.strip_suffix(word))
        .unwrap_or(limit);
    format!("{reading}, limit {limit}")
}

/// How far a check is from its limit, as a page shows it.
pub fn render_rule_margin(r: &RuleEval, p: UnitPrefs) -> Option<String> {
    engine_rule_margin(r, p).map(|text| {
        text.replace("skipped, ", "")
            .replace(
                " past the line, but overridden",
                " past the limit, but set aside",
            )
            .replace(" past the line", " past the limit")
            .replace(" of headroom before this skips", " left before it skips")
    })
}

/// The engine keeps one fixed wording for its records, the API and Home
/// Assistant, with the readings in brackets: "Wind too high now (20.0 mph >
/// 10 mph)". A page says the same in words: "Too windy now: 20.0 mph, limit
/// 10 mph". Anything else passes through as it is.
fn in_words(text: &str) -> String {
    if let Some(said) = plan_words(text) {
        return said;
    }
    // A zone's line in the plan: what it does, and why.
    if let Some((minutes, need)) = text.split_once(" min planned: ") {
        return format!("{minutes} min planned. {}", in_words(need));
    }
    for (at, _) in text.match_indices("; ") {
        if let Some(need) = plan_words(&text[at + 2..]) {
            return format!("{}. {need}", in_words(&text[..at]));
        }
    }
    if let Some((soil, _)) = text
        .strip_suffix(" overridden")
        .and_then(|t| t.split_once(" minimum; "))
    {
        if let Some((now, least)) = soil.strip_prefix("Soil ").and_then(|s| s.split_once(" < ")) {
            return format!(
                "The soil is at {now}, below its {least} minimum, so this zone waters anyway"
            );
        }
    }
    let (lead, reading, rest) = match text.split_once(" (") {
        Some((lead, more)) => match more.split_once(')') {
            Some((reading, rest)) => (lead, reading, rest),
            None => return text.to_string(),
        },
        None => (text, "", ""),
    };
    let with = |lead: &str, reading: &str| {
        if reading.is_empty() {
            lead.to_string()
        } else {
            format!("{lead}: {reading}")
        }
    };
    let limit = |reading: &str| {
        reading
            .replacen(" < ", ", limit ", 1)
            .replacen(" > ", ", limit ", 1)
            .replacen(" \u{2265} ", ", limit ", 1)
    };
    let said = match lead {
        "Currently raining" => with("Raining now", reading),
        "Freeze risk now" | "Freeze risk during the run" => with(lead, &limit(reading)),
        "Overnight freeze" => with(
            "Freeze in the next 24 hours",
            &limit(&reading.replace(" low next 24h", "")),
        ),
        "Soil frost" => with(lead, &limit(reading.trim_end_matches(" threshold"))),
        "Wind too high now" => with("Too windy now", &limit(reading)),
        "Windy day forecast" => {
            let peak = reading.trim_start_matches("peak ");
            with(
                "Too windy today",
                &peak
                    .split_once(" > ")
                    .map_or_else(|| peak.to_string(), |(peak, _)| format!("up to {peak}")),
            )
        }
        "Already wet" => with(lead, &reading.replace(" measured today", " today")),
        "Rain forecast today" => with(
            "Rain expected today",
            reading.trim_end_matches(" expected, not measured"),
        ),
        "Rain expected within 4h" => with(
            "Rain in the next 4 hours",
            reading.trim_end_matches(" forecast"),
        ),
        "Tomorrow rain" => with(
            "Rain tomorrow",
            &reading
                .trim_end_matches(" forecast")
                .replace(" \u{d7} ", ", ")
                .replace("% confidence", "% likely"),
        ),
        "Heavy rain in next 3 days" => with(
            "Heavy rain in the next 3 days",
            reading.trim_end_matches(" weighted"),
        ),
        "All zones soil-saturated" => with(
            "The soil is wet enough in every zone",
            &limit(
                reading
                    .trim_start_matches("tightest: ")
                    .trim_end_matches(" threshold"),
            ),
        ),
        _ => match lead.strip_prefix("Heat advisory: running planned + ") {
            Some(more) if !reading.is_empty() => format!(
                "Very hot, up to {}: watering {more} longer",
                reading.trim_start_matches("peak ")
            ),
            _ => return text.to_string(),
        },
    };
    format!("{said}{rest}")
}

/// Older persisted decisions retain their original evidence. Translate only
/// known watering phrases at display time; never rewrite stored rows or codes.
fn current_wording(reason: &str) -> String {
    reason
        .replace("New watering held until", "Watering cannot start until")
        .replace("Watering stays held", "Watering cannot start")
        .replace(
            "Watering held after restart:",
            "Watering cannot start after restart:",
        )
        .replace("Watering held:", "Watering cannot start:")
        .replace("watering held", "watering skipped")
        .replace("Watering is held by", "Watering is paused by")
        .replace("All watering is on hold", "Skip all watering is enabled")
        .replace("remain on hold", "will be skipped")
        .replace("remains on hold", "will be skipped")
        .replace("watering is held", "watering is skipped")
        .replace("Held: ", "Watering cannot start: ")
        .replace("Held by the ", "Watering skipped by the ")
        .replace("held to the weekly ceiling", "limited by the weekly target")
        .replace("soil bucket holds:", "No watering needed:")
        .replace(
            "Additional script hold; an earlier gate already holds watering.",
            "Additional reason to skip; an earlier rule already prevents watering.",
        )
        .replace(" 1 day(s)", " 1 day")
        .replace("day(s)", "days")
}

/// A sentence of the engine in the viewer's units, in the engine's words.
fn engine_words(plain: &str, beside: &Text, p: UnitPrefs) -> String {
    current_wording(&Text::of(plain, beside).show(p))
}

fn engine_skip_reason(s: &SkipCheck, p: UnitPrefs) -> String {
    engine_words(&s.reason, &s.reason_text, p)
}

fn engine_trace_reason(trace: &DecisionTrace, p: UnitPrefs) -> String {
    engine_words(&trace.reason, &trace.reason_text, p)
}

fn engine_rule_detail(r: &RuleEval, p: UnitPrefs) -> String {
    engine_words(&r.detail, &r.detail_text, p)
}

/// The label was written when the rule fired. A rule that was set aside
/// afterwards did not skip anything, so it never claims that it did.
fn engine_rule_margin(r: &RuleEval, p: UnitPrefs) -> Option<String> {
    let label = Text::of(r.margin_label.as_deref()?, &r.margin_text).show(p);
    Some(match label.strip_prefix("skipped, ") {
        Some(past) if !r.decided() => format!("{past}, but overridden"),
        _ => label,
    })
}

/// `ZoneVerdict.reason` as a page shows it, in the viewer's units.
pub fn render_zone_reason(z: &ZoneVerdict, p: UnitPrefs) -> String {
    render_reason(&z.reason, &z.reason_text, p)
}

#[cfg(all(test, feature = "ssr"))]
mod tests {

    /// Beside a later day no reason says "now", "today" or "tomorrow"; beside
    /// today it keeps them.
    #[test]
    fn a_coming_days_reason_names_no_other_day() {
        for (engine, today, later) in [
            (
                "Rain forecast today (0.40\" expected, not measured)",
                "Rain expected today: 0.40\"",
                "Rain expected: 0.40\"",
            ),
            (
                "Tomorrow rain (0.40\" \u{d7} 85% confidence)",
                "Rain tomorrow: 0.40\", 85% likely",
                "Rain the day after: 0.40\", 85% likely",
            ),
            (
                "Heavy rain in next 3 days (1.20\" weighted)",
                "Heavy rain in the next 3 days: 1.20\"",
                "Heavy rain in the 3 days from then: 1.20\"",
            ),
            (
                "Windy day forecast (peak 30 mph > 10 + 5)",
                "Too windy today: up to 30 mph",
                "Too windy: up to 30 mph",
            ),
            (
                "Overnight freeze (30\u{b0}F low next 24h < 36\u{b0}F)",
                "Freeze in the next 24 hours: 30\u{b0}F, limit 36\u{b0}F",
                "Freeze that day: 30\u{b0}F, limit 36\u{b0}F",
            ),
            (
                "Freeze risk now (30\u{b0}F < 36\u{b0}F)",
                "Freeze risk now: 30\u{b0}F, limit 36\u{b0}F",
                "Freeze risk that morning: 30\u{b0}F, limit 36\u{b0}F",
            ),
        ] {
            for (day_offset, said) in [(0, today), (1, later), (4, later)] {
                let day = DayVerdict {
                    day_offset,
                    reason: engine.into(),
                    ..Default::default()
                };
                assert_eq!(render_day_reason(&day, UnitPrefs::default()), said);
            }
        }
    }

    /// The plan's sentence alone, behind the minutes, behind the reason a zone
    /// is held, and in the middle of a sentence.
    #[test]
    fn a_page_says_the_plan_in_words() {
        let p = UnitPrefs::default();
        let spaced = "spaced 1 day after the last session; sessions run 3 days apart at 2 per week";
        let words = "Last watered 1 day ago; sessions are 3 days apart";
        assert_eq!(plain_watering_reason(spaced, p), words);
        assert_eq!(
            plain_watering_reason(&format!("20 min planned: {spaced}"), p),
            format!("20 min planned. {words}")
        );
        assert_eq!(
            plain_watering_reason(&format!("Currently raining; {spaced}"), p),
            format!("Raining now. {words}")
        );
        let window = "waits for tomorrow: the morning window fits 1 of 3 zones that need water, \
                      most depleted first";
        assert_eq!(
            render_hold(window, &Text::default(), p),
            "the morning has time for 1 of the 3 zones that need water, driest first"
        );
        assert_eq!(render_hold("", &Text::default(), p), "");
    }

    /// No page shows the engine's brackets, comparison signs or model words.
    #[test]
    fn a_page_says_the_reason_in_words() {
        for (engine, page) in [
            (
                "Tomorrow rain (0.40\" \u{d7} 85% confidence)",
                "Rain tomorrow: 0.40\", 85% likely",
            ),
            ("Tomorrow rain (0.40\" forecast)", "Rain tomorrow: 0.40\""),
            (
                "Rain expected within 4h (0.18\" forecast)",
                "Rain in the next 4 hours: 0.18\"",
            ),
            ("Rain expected within 4h", "Rain in the next 4 hours"),
            (
                "Rain forecast today (0.30\" expected, not measured)",
                "Rain expected today: 0.30\"",
            ),
            (
                "Heavy rain in next 3 days (1.20\" weighted)",
                "Heavy rain in the next 3 days: 1.20\"",
            ),
            (
                "Already wet (0.20\" measured today)",
                "Already wet: 0.20\" today",
            ),
            (
                "Already wet (0.50\" rain in the last 2 days)",
                "Already wet: 0.50\" rain in the last 2 days",
            ),
            ("Currently raining (0.05 in/hr)", "Raining now: 0.05 in/hr"),
            (
                "Freeze risk now (30\u{b0}F < 36\u{b0}F)",
                "Freeze risk now: 30\u{b0}F, limit 36\u{b0}F",
            ),
            (
                "Overnight freeze (30\u{b0}F low next 24h < 36\u{b0}F)",
                "Freeze in the next 24 hours: 30\u{b0}F, limit 36\u{b0}F",
            ),
            (
                "Soil frost (33.0\u{b0}F < 35\u{b0}F threshold)",
                "Soil frost: 33.0\u{b0}F, limit 35\u{b0}F",
            ),
            (
                "Wind too high now (20.0 mph > 10 mph)",
                "Too windy now: 20.0 mph, limit 10 mph",
            ),
            (
                "Windy day forecast (peak 30 mph > 10 + 5)",
                "Too windy today: up to 30 mph",
            ),
            (
                "Heat advisory: running planned + 15% (peak 97\u{b0}F)",
                "Very hot, up to 97\u{b0}F: watering 15% longer",
            ),
            (
                "All zones soil-saturated (tightest: back yard 90% \u{2265} 85% threshold)",
                "The soil is wet enough in every zone: back yard 90%, limit 85%",
            ),
            (
                "Soil 20% < 35% minimum; 4h forecast rain skip overridden",
                "The soil is at 20%, below its 35% minimum, so this zone waters anyway",
            ),
            (
                "Watering is paused until you resume it",
                "Watering is paused until you resume it",
            ),
        ] {
            assert_eq!(plain_watering_reason(engine, IMPERIAL), page);
            assert_eq!(
                plain_watering_reason(page, IMPERIAL),
                page,
                "said once, it stays"
            );
        }
    }

    /// Each check of a real decision, as a page lists it.
    #[test]
    fn a_page_lists_a_check_with_its_limit() {
        for (code, i) in battery() {
            let trace = decide_traced(&i, &SkipRuleParams::default());
            for r in &trace.rules {
                let detail = render_rule_detail(r, IMPERIAL);
                assert!(!detail.contains(" vs "), "{code} {}: {detail}", r.id);
                if let Some(margin) = render_rule_margin(r, IMPERIAL) {
                    assert!(
                        !margin.contains("headroom") && !margin.contains("the line"),
                        "{code} {}: {margin}",
                        r.id
                    );
                }
            }
        }
    }

    #[test]
    fn legacy_history_explains_skips_without_changing_recorded_evidence() {
        let trace = DecisionTrace {
            verdict: "skip".into(),
            reason: "Rain forecast unavailable; watering held".into(),
            reason_code: "planning_forecast".into(),
            ..Default::default()
        };
        for prefs in [IMPERIAL, METRIC] {
            assert_eq!(
                engine_trace_reason(&trace, prefs),
                "Rain forecast unavailable; watering skipped"
            );
        }
        assert_eq!(trace.reason, "Rain forecast unavailable; watering held");
        assert_eq!(trace.reason_code, "planning_forecast");
        assert_eq!(
            plain_watering_reason("held to the weekly ceiling: 0.80 in delivered", IMPERIAL),
            "limited by the weekly target: 0.80 in delivered"
        );
        assert_eq!(
            plain_watering_reason("held to the weekly ceiling: 0.80 in delivered", METRIC),
            "limited by the weekly target: 20.3 mm delivered"
        );
        assert_eq!(
            plain_watering_reason(
                "Additional script hold; an earlier gate already holds watering.",
                IMPERIAL
            ),
            "Additional reason to skip; an earlier rule already prevents watering."
        );
        assert_eq!(
            plain_watering_reason("Soil holds enough water", IMPERIAL),
            "Soil holds enough water"
        );
    }

    /// 2026-09-20: `rain_3day` fired at 0.38727" against its 0.375" line and
    /// the soil model set it aside. The page told the operator the gate had
    /// HEADROOM while it sat past its line, and the persisted `margin_label`
    /// said "past the line" at the same time: the database and the UI stated
    /// opposites.
    #[test]
    fn an_overridden_gate_never_renders_as_headroom() {
        let overridden = RuleEval {
            id: "rain_3day".into(),
            label: "Rain in the next 3 days".into(),
            category: "weather".into(),
            detail: "0.39\" weighted vs 0.38\"".into(),
            outcome: "fired".into(),
            over_line: false,
            verdict: Some("skip".into()),
            margin_label: Some("skipped, 0.01\" past the line".into()),
            value: Some(0.38726666666666665),
            threshold: Some(0.375),
            unit_kind: Some("rain_in".into()),
            overridden_by: Some("soil_model".into()),
            overridden_detail: Some("soil zones count this rain themselves".into()),
            ..Default::default()
        };
        assert!(overridden.overridden(), "fired + overridden_by = set aside");
        assert!(!overridden.decided(), "a set-aside row did not decide");

        let out = engine_rule_margin(&overridden, UnitPrefs::default()).unwrap();
        assert!(
            !out.contains("headroom"),
            "a gate past its line must never claim headroom: {out}"
        );
        assert!(out.contains("past the line"), "{out}");
        assert!(out.contains("overridden"), "{out}");
    }

    /// The same row without the override IS the decision, and reads as the
    /// skip it caused.
    #[test]
    fn a_deciding_gate_reads_as_skipped_past_the_line() {
        let decided = RuleEval {
            id: "rain_3day".into(),
            label: "Rain in the next 3 days".into(),
            category: "weather".into(),
            detail: "0.39\" weighted vs 0.38\"".into(),
            outcome: "fired".into(),
            over_line: false,
            verdict: Some("skip".into()),
            margin_label: Some("skipped, 0.01\" past the line".into()),
            value: Some(0.38726666666666665),
            threshold: Some(0.375),
            unit_kind: Some("rain_in".into()),
            ..Default::default()
        };
        assert!(decided.decided());
        let out = engine_rule_margin(&decided, UnitPrefs::default()).unwrap();
        assert!(out.contains("skipped"), "{out}");
        assert!(out.contains("past the line"), "{out}");
        assert!(!out.contains("headroom"), "{out}");
    }

    /// A trace whose only fired row was set aside has no winner among the
    /// rules, so the reason is the trace's own sentence and not the one of
    /// the gate that lost.
    #[test]
    fn render_trace_reason_ignores_a_set_aside_gate() {
        let trace = DecisionTrace {
            verdict: "run".into(),
            reason: "All zones can water after their own safety checks.".into(),
            reason_code: "run".into(),
            rules: vec![RuleEval {
                id: "rain_3day".into(),
                label: "Rain in the next 3 days".into(),
                category: "weather".into(),
                detail: "0.39\" weighted vs 0.38\"".into(),
                outcome: "fired".into(),
                over_line: false,
                verdict: Some("skip".into()),
                margin_label: None,
                value: Some(0.387),
                threshold: Some(0.375),
                unit_kind: Some("rain_in".into()),
                overridden_by: Some("soil_model".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            engine_trace_reason(&trace, UnitPrefs::default()),
            "All zones can water after their own safety checks."
        );
    }

    /// Traces persisted before `overridden_by` existed must still load.
    #[test]
    fn a_pre_override_trace_row_deserializes() {
        let old = r#"{"id":"rain_3day","label":"Rain","category":"weather",
            "detail":"0.39 vs 0.38","outcome":"passed","over_line":false,
            "verdict":null,"margin_label":null,"value":0.387,"threshold":0.375,
            "unit_kind":"rain_in"}"#;
        let r: RuleEval = serde_json::from_str(old).unwrap();
        assert_eq!(r.overridden_by, None);
        assert_eq!(r.overridden_detail, None);
        assert!(!r.overridden());
        assert!(!r.decided());
    }

    /// Every sentence of the battery, shown to either reader, has no unit of
    /// the other system in it, on a page and in the engine's own words. The
    /// plain words are the record's, whatever the reader chose.
    #[test]
    fn every_sentence_reads_in_the_readers_units() {
        let (mut with_values, mut apart) = (0, Vec::new());
        for (code, i) in battery() {
            let params = SkipRuleParams::default();
            let skip = evaluate_with(&i, &params);
            let mut trace = decide_traced(&i, &params);
            let zones = crate::engine::skip_rules::decide_per_zone(&i, &params, &[]);
            for (units, p) in [(Units::Imperial, IMPERIAL), (Units::Metric, METRIC)] {
                let mut shown = vec![
                    engine_skip_reason(&skip, p),
                    render_skip_reason(&skip, p),
                    render_trace_reason(&trace, p),
                ];
                for r in &trace.rules {
                    shown.extend([engine_rule_detail(r, p), render_rule_detail(r, p)]);
                    shown.extend(engine_rule_margin(r, p));
                    shown.extend(render_rule_margin(r, p));
                }
                shown.extend(zones.iter().map(|z| render_zone_reason(z, p)));
                for sentence in shown {
                    assert_eq!(foreign_unit(&sentence, units), None, "{code}: {sentence}");
                }
            }
            trace.each_sentence(&mut |plain, beside| {
                if !beside.is_empty() {
                    with_values += 1;
                    assert_eq!(&beside.canonical(), plain, "{code}");
                }
                assert_eq!(&Text::from_record(plain).canonical(), plain, "{code}");
                let before = Text::from_record(plain).show(METRIC);
                let now = Text::of(plain, beside).show(METRIC);
                if !same_but_for_rounding(&before, &now) {
                    apart.push(format!("{code}: {before} | {now}"));
                }
            });
        }
        assert!(with_values > 100, "{with_values}");
        assert!(
            apart.is_empty(),
            "a record from before reads otherwise:\n{}",
            apart.join("\n")
        );
    }

    /// The same words, with numbers no further apart than the record's own
    /// rounding: 0.375 in is kept as 0.38 in, which is 9.7 mm and not 9.5.
    fn same_but_for_rounding(before: &str, now: &str) -> bool {
        let numbers = |s: &str| -> Vec<(f64, i32)> {
            s.split(|c: char| !c.is_ascii_digit() && c != '.')
                .filter_map(|n| {
                    let digits = n.split_once('.').map_or(0, |(_, d)| d.len());
                    Some((n.parse().ok()?, i32::try_from(digits).ok()?))
                })
                .collect()
        };
        let words = |s: &str| s.replace(|c: char| c.is_ascii_digit(), "");
        let (a, b) = (numbers(before), numbers(now));
        words(before) == words(now)
            && a.len() == b.len()
            && a.iter().zip(&b).all(|((a, digits), (b, same))| {
                digits == same && (a - b).abs() < 2.5 * 10f64.powi(-digits)
            })
    }

    #[test]
    fn rounding_apart_is_not_another_sentence() {
        for (before, now, same) in [
            ("0.0 mm vs 9.7 mm", "0.0 mm vs 9.5 mm", true),
            ("0.0 mm vs 9.7 mm", "0.0 mm vs 9.4 mm", false),
            ("0.0 mm vs 9.7 mm", "0.0 mm vs 9.7", false),
            ("gusts 16 km/h", "gusts 16.1 km/h", false),
            ("low -1°C", "low 1°C", false),
        ] {
            assert_eq!(same_but_for_rounding(before, now), same, "{before} | {now}");
        }
    }
    use super::*;
    use crate::config::schema::{AddressParity, SkipRuleParams};
    use crate::engine::skip_rules::{decide_traced, evaluate_with, Inputs, LiveReadings, ZoneSoil};
    use crate::measure::{foreign_unit, Sentences};
    use crate::model::Units;
    use crate::units::{IMPERIAL, METRIC};

    // Mirror skip_rules::tests::base() so the renderer test fires the real engine
    // over the full reason battery without reaching into that crate-private fn.
    fn base() -> Inputs {
        Inputs {
            rain_today_forecast_in: Some(0.0),
            calendar: crate::engine::calendar::Calendar::utc(),
            temp_now_f: 70.0,
            wind_now_mph: 3.0,
            rain_today_in: 0.0,
            rain_intensity_now_in_hr: Some(0.0),
            // No live rain in the fixture (rate 0), so the rain_now gate never
            // fires; the nature is the honest Model default.
            rain_nature: crate::model::RainNature::default(),
            humidity_now_pct: 55.0,
            forecast_in: Some(0.0),
            rain_tomorrow_prob_pct: None,
            rain_3day_weighted_in: Some(0.0),
            rain_7day_weighted_in: Some(0.0),
            rain_next_4h_in: Some(0.0),
            rain_observed_recent_in: 0.0,
            wind_max_today_mph: 6.0,
            wind_window_max_mph: None,
            watered_days: Vec::new(),
            run_window: Default::default(),
            window_min_temp_f: None,
            temp_min_24h_f: Some(60.0),
            temp_max_3day_f: 80.0,
            heat_index_max_3day_f: 0.0,
            days_since_significant_rain: 1,
            max_wind_mph: 10.0,
            min_temp_f: 38.0,
            rain_skip_in: 0.25,
            soil_zones: Vec::new(),
            soil_temp_yard_min_f: None,
            soil_temp_yard_max_f: None,
            frost_skip_soil_f: 35.0,
            live_readings: LiveReadings::Station,
            forecast_stale: false,
            restart_required: false,
            is_paused: false,
            is_dry_run: false,
            pause_until_epoch: 0,
            when: crate::engine::clock::DecisionTime::at(
                crate::engine::calendar::Calendar::utc(),
                1_700_000_000,
            ),
            override_tomorrow: String::new(),
            is_tomorrow: false,
            global_override: "auto".to_string(),
            zone_overrides: std::collections::HashMap::new(),
            watering_restrictions: Vec::new(),
            address_parity: AddressParity::NotApplicable,
        }
    }

    fn soil4(b: Option<f64>, f: Option<f64>, s: Option<f64>, sh: Option<f64>) -> Vec<ZoneSoil> {
        vec![
            ZoneSoil {
                slug: "back_yard".into(),
                name: "back yard".into(),
                pct: b,
                saturation_pct: 70.0,
                target_min_pct: 30.0,
                probe_configured: false,
                governed_by_soil_model: false,
                planning_forecast_unavailable: false,
                sprinkler_type: Default::default(),
            },
            ZoneSoil {
                slug: "front_yard".into(),
                name: "front yard".into(),
                pct: f,
                saturation_pct: 70.0,
                target_min_pct: 30.0,
                probe_configured: false,
                governed_by_soil_model: false,
                planning_forecast_unavailable: false,
                sprinkler_type: Default::default(),
            },
            ZoneSoil {
                slug: "side_yard".into(),
                name: "side yard".into(),
                pct: s,
                saturation_pct: 70.0,
                target_min_pct: 30.0,
                probe_configured: false,
                governed_by_soil_model: false,
                planning_forecast_unavailable: false,
                sprinkler_type: Default::default(),
            },
            ZoneSoil {
                slug: "back_yard_shrubs".into(),
                name: "back yard shrubs".into(),
                pct: sh,
                saturation_pct: 85.0,
                target_min_pct: 25.0,
                probe_configured: false,
                governed_by_soil_model: false,
                planning_forecast_unavailable: false,
                sprinkler_type: Default::default(),
            },
        ]
    }

    fn missing_rain_inputs() -> Vec<(&'static str, Inputs)> {
        let cases: [(&str, fn(&mut Inputs)); 6] = [
            ("rain_now", |i| i.rain_intensity_now_in_hr = None),
            ("rain_today_forecast", |i| i.rain_today_forecast_in = None),
            ("rain_next_4h", |i| i.rain_next_4h_in = None),
            ("tomorrow_rain", |i| i.forecast_in = None),
            ("rain_3day", |i| i.rain_3day_weighted_in = None),
            ("planning_forecast", |i| {
                i.soil_zones = vec![ZoneSoil {
                    slug: "fixture_zone".into(),
                    planning_forecast_unavailable: true,
                    ..Default::default()
                }]
            }),
        ];
        cases
            .into_iter()
            .map(|(code, clear)| {
                let mut input = base();
                clear(&mut input);
                (code, input)
            })
            .collect()
    }

    /// The full reason battery (mirrors skip_rules::tests::parity_scenarios),
    /// labeled with the reason_code each entry is built to fire so a failure names
    /// the offending code.
    fn battery() -> Vec<(&'static str, Inputs)> {
        let mut out: Vec<(&'static str, Inputs)> = vec![("run", base())];
        let mut push = |code: &'static str, f: fn(&mut Inputs)| {
            let mut i = base();
            f(&mut i);
            out.push((code, i));
        };
        push("rain_now", |i| i.rain_intensity_now_in_hr = Some(0.05));
        push("freeze_now", |i| i.temp_now_f = 30.0);
        push("overnight_freeze", |i| {
            i.temp_now_f = 50.0;
            i.temp_min_24h_f = Some(32.0);
        });
        push("run", |i| i.temp_min_24h_f = None);
        push("run", |i| i.live_readings = LiveReadings::ForecastFallback);
        push("live_data", |i| i.live_readings = LiveReadings::Unavailable);
        push("soil_frost", |i| i.soil_temp_yard_min_f = Some(33.0));
        push("wind_now", |i| i.wind_now_mph = 20.0);
        push("wind_forecast", |i| i.wind_max_today_mph = 30.0);
        push("already_wet", |i| i.rain_today_in = 0.10);
        push("rain_today_forecast", |i| {
            i.rain_today_forecast_in = Some(0.40)
        });
        push("observed_rain", |i| i.rain_observed_recent_in = 1.5);
        push("soil_saturation", |i| {
            i.soil_zones = soil4(Some(80.0), Some(80.0), Some(80.0), Some(90.0));
        });
        push("rain_next_4h", |i| i.rain_next_4h_in = Some(0.20));
        push("tomorrow_rain", |i| {
            i.forecast_in = Some(0.40);
            i.rain_tomorrow_prob_pct = Some(90);
        });
        push("rain_3day", |i| i.rain_3day_weighted_in = Some(1.0));
        push("heat_advisory", |i| {
            i.temp_max_3day_f = 98.0;
            i.humidity_now_pct = 70.0;
            i.days_since_significant_rain = 3;
            i.rain_3day_weighted_in = Some(0.0);
        });
        push("dry_run", |i| i.is_dry_run = true);
        push("paused", |i| i.is_paused = true);
        push("override", |i| {
            i.is_tomorrow = true;
            i.override_tomorrow = "skip".to_string();
        });
        push("override", |i| {
            i.is_tomorrow = true;
            i.override_tomorrow = "run".to_string();
            i.rain_today_in = 0.5;
        });
        push("soil_floor", |i| {
            i.rain_next_4h_in = Some(0.50);
            i.soil_zones = soil4(Some(20.0), Some(45.0), Some(45.0), Some(45.0));
        });
        // pause_until (timed): not in parity_scenarios; its reason has a date.
        push("pause_until", |i| {
            i.when = crate::engine::clock::DecisionTime::at(
                crate::engine::calendar::Calendar::utc(),
                1_700_000_000,
            );
            i.pause_until_epoch = i.now_epoch() + 3600;
        });
        out.extend(missing_rain_inputs());
        out
    }

    /// For every reason code an imperial reader gets the engine's plain
    /// `SkipCheck.reason` to the letter, and every rule's detail and margin
    /// likewise.
    #[test]
    fn imperial_identity() {
        let p = SkipRuleParams::default();
        let mut covered: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for (expected_code, i) in battery() {
            let s = evaluate_with(&i, &p);
            covered.insert(s.reason_code.clone());
            assert_eq!(
                s.reason_code, expected_code,
                "battery entry built for {expected_code:?} fired {:?}",
                s.reason_code
            );
            // SkipCheck.reason byte-identity.
            assert_eq!(
                engine_skip_reason(&s, IMPERIAL),
                s.reason,
                "render_skip_reason drifted from baked reason for code {:?}",
                s.reason_code
            );

            // The trace's own reason (Rule Lab and Simulator).
            let trace = decide_traced(&i, &p);
            assert_eq!(
                engine_trace_reason(&trace, IMPERIAL),
                trace.reason,
                "render_trace_reason drifted from baked trace reason for code {:?}",
                s.reason_code
            );

            // Every RuleEval's detail + margin_label byte-identity.
            for r in &trace.rules {
                assert_eq!(
                    engine_rule_detail(r, IMPERIAL),
                    r.detail,
                    "render_rule_detail drifted for rule {:?} (code {:?})",
                    r.id,
                    s.reason_code
                );
                assert_eq!(
                    engine_rule_margin(r, IMPERIAL),
                    r.margin_label,
                    "render_rule_margin drifted for rule {:?} (code {:?})",
                    r.id,
                    s.reason_code
                );
            }
        }
        // Every code must have appeared, or the loop above proves nothing.
        for must in [
            "run",
            "rain_now",
            "freeze_now",
            "overnight_freeze",
            "soil_frost",
            "wind_now",
            "wind_forecast",
            "already_wet",
            "rain_today_forecast",
            "planning_forecast",
            "observed_rain",
            "soil_saturation",
            "rain_next_4h",
            "tomorrow_rain",
            "rain_3day",
            "heat_advisory",
            "dry_run",
            "paused",
            "override",
            "soil_floor",
            "pause_until",
            "live_data",
        ] {
            assert!(covered.contains(must), "battery never fired code {must:?}");
        }
    }

    #[test]
    fn missing_rain_keeps_actual_engine_hold_explanations_in_both_units() {
        let params = SkipRuleParams::default();
        for (code, input) in missing_rain_inputs() {
            let skip = evaluate_with(&input, &params);
            let trace = decide_traced(&input, &params);
            assert_eq!(skip.reason_code, code);
            assert_eq!(trace.reason_code, code);
            assert!(skip.reason.contains("unavailable"), "{}", skip.reason);
            for prefs in [IMPERIAL, METRIC] {
                assert_eq!(engine_skip_reason(&skip, prefs), skip.reason);
                assert_eq!(engine_trace_reason(&trace, prefs), trace.reason);
            }
            let rule = trace.rules.iter().find(|r| r.id == code).unwrap();
            assert_eq!(rule.value, None);
            // The unit follows the reader where the value is missing, too:
            // "unknown in/hr vs 0.01 threshold".
            assert_eq!(engine_rule_detail(rule, IMPERIAL), rule.detail);
            assert_eq!(engine_rule_margin(rule, IMPERIAL), rule.margin_label);
            let mut metric = engine_rule_detail(rule, METRIC);
            metric.push_str(&engine_rule_margin(rule, METRIC).unwrap_or_default());
            assert_eq!(foreign_unit(&metric, Units::Metric), None, "{metric}");
        }
    }

    #[test]
    fn zero_rain_is_a_value_and_a_missing_one_keeps_its_words() {
        let mut skip = SkipCheck {
            reason_code: "rain_today_forecast".into(),
            reason: "Rain forecast today (0.00\" expected, not measured)".into(),
            ..Default::default()
        };
        assert_eq!(
            engine_skip_reason(&skip, IMPERIAL),
            "Rain forecast today (0.00\" expected, not measured)"
        );
        assert_eq!(
            engine_skip_reason(&skip, METRIC),
            "Rain forecast today (0.0 mm expected, not measured)"
        );
        for missing in [
            "Today's rain forecast unavailable; watering skipped",
            "Soil temperature unavailable",
        ] {
            skip.reason = missing.into();
            assert_eq!(engine_skip_reason(&skip, METRIC), missing);
        }
    }

    /// Per-zone soil reasons (percent) are byte-identical in both unit systems
    /// (percent is unit-invariant); the renderer reproduces them verbatim.
    #[test]
    fn imperial_identity_zone_reasons() {
        let p = SkipRuleParams::default();
        // A saturation skip zone + a soil-floor demotion zone.
        let mut i = base();
        i.soil_zones = soil4(Some(80.0), Some(80.0), Some(80.0), Some(90.0));
        for z in crate::engine::skip_rules::decide_per_zone(&i, &p, &[]) {
            assert_eq!(current_wording(&z.reason), z.reason);
            assert_eq!(
                render_zone_reason(&z, METRIC),
                render_zone_reason(&z, IMPERIAL)
            );
        }
        let mut j = base();
        j.rain_next_4h_in = Some(0.50);
        j.soil_zones = soil4(Some(20.0), Some(45.0), Some(45.0), Some(45.0));
        for z in crate::engine::skip_rules::decide_per_zone(&j, &p, &[]) {
            assert_eq!(current_wording(&z.reason), z.reason);
        }
    }

    // ── metric assertions: at least one per convertible unit kind ─────────────

    #[test]
    fn metric_temp_freeze() {
        // freeze_now: 30°F now < 38°F min -> -1°C < 3°C.
        let p = SkipRuleParams::default();
        let mut i = base();
        i.temp_now_f = 30.0;
        let s = evaluate_with(&i, &p);
        let out = engine_skip_reason(&s, METRIC);
        assert!(out.contains("\u{b0}C"), "metric temp missing °C: {out}");
        assert!(out.contains("-1\u{b0}C"), "30°F should read -1°C: {out}");
        assert!(out.contains("3\u{b0}C"), "38°F should read 3°C: {out}");
        assert!(!out.contains("\u{b0}F"), "metric must not show °F: {out}");
    }

    #[test]
    fn metric_soil_temp_frost() {
        // soil_frost: 33.0°F soil < 35°F -> 0.6°C soil < 2°C.
        let p = SkipRuleParams::default();
        let mut i = base();
        i.soil_temp_yard_min_f = Some(33.0);
        let s = evaluate_with(&i, &p);
        let out = engine_skip_reason(&s, METRIC);
        assert!(
            out.contains("0.6\u{b0}C"),
            "33.0°F soil should read 0.6°C: {out}"
        );
    }

    #[test]
    fn metric_wind_now() {
        // wind_now: 20.0 mph > 10 mph -> 32.2 km/h > 16 km/h.
        let p = SkipRuleParams::default();
        let mut i = base();
        i.wind_now_mph = 20.0;
        let s = evaluate_with(&i, &p);
        let out = engine_skip_reason(&s, METRIC);
        assert!(out.contains("km/h"), "metric wind missing km/h: {out}");
        assert!(
            out.contains("32.2 km/h"),
            "20 mph should read 32.2 km/h: {out}"
        );
        assert!(out.contains("16 km/h"), "10 mph should read 16 km/h: {out}");
        assert!(!out.contains("mph"), "metric must not show mph: {out}");
    }

    #[test]
    fn metric_rain_depth_already_wet() {
        // already_wet: 0.10" today -> 2.5 mm today.
        let p = SkipRuleParams::default();
        let mut i = base();
        i.rain_today_in = 0.10;
        let s = evaluate_with(&i, &p);
        let out = engine_skip_reason(&s, METRIC);
        assert!(out.contains("mm"), "metric depth missing mm: {out}");
        assert!(out.contains("2.5 mm"), "0.10\" should read 2.5 mm: {out}");
        assert!(!out.contains('"'), "metric must not show inch glyph: {out}");
    }

    #[test]
    fn metric_rain_rate_now() {
        // rain_now: 0.05 in/hr -> 1.3 mm/hr.
        let p = SkipRuleParams::default();
        let mut i = base();
        i.rain_intensity_now_in_hr = Some(0.05);
        let s = evaluate_with(&i, &p);
        let out = engine_skip_reason(&s, METRIC);
        assert!(out.contains("mm/hr"), "metric rate missing mm/hr: {out}");
        assert!(
            out.contains("1.3 mm/hr"),
            "0.05 in/hr should read 1.3 mm/hr: {out}"
        );
    }

    #[test]
    fn metric_rule_detail_and_margin() {
        // wind_now detail + margin convert to km/h under metric.
        let p = SkipRuleParams::default();
        let mut i = base();
        i.wind_now_mph = 20.0;
        let trace = decide_traced(&i, &p);
        let wind = trace.rules.iter().find(|r| r.id == "wind_now").unwrap();
        let detail = engine_rule_detail(wind, METRIC);
        assert!(
            detail.contains("km/h"),
            "metric detail missing km/h: {detail}"
        );
        let margin = engine_rule_margin(wind, METRIC).unwrap();
        assert!(
            margin.contains("km/h"),
            "metric margin missing km/h: {margin}"
        );
        assert!(
            margin.contains("past the line"),
            "fired wind margin: {margin}"
        );
    }
}
