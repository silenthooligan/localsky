//! The watering plan's sentences as a page says them.
//!
//! The engine keeps its own wording for records, the API and Home Assistant.
//! The readings stand in it already in the reader's units, so they are carried
//! over as they are.

/// The engine's sentence, and the page's. `{0}` is what stands in the first
/// `{}`, and so on.
const SENTENCES: &[(&str, &str)] = &[
    (
        "covered by rain and prior watering ({} fell, {} counted: the root zone holds about {} a day, \
         the rest drains past the roots + {} applied against the {} weekly target)",
        "Rain and watering cover this week's {4}: {1} from rain and {3} from watering. {0} fell, \
         but the soil holds only about {2} a day",
    ),
    (
        "covered by rain and prior watering ({} rain + {} applied against the {} weekly target)",
        "Rain and watering cover this week's {2}: {0} from rain and {1} from watering",
    ),
    (
        "deferred for forecast rain ({} expected in the next 24h weighted by probability, threshold {})",
        "Rain is expected in the next 24 hours: {0}, limit {1}",
    ),
    (
        "spaced {} after the last session; sessions run {} apart at {} per week",
        "Last watered {0} ago; sessions are {1} apart",
    ),
    (
        "remaining weekly target: {} over {} min after {}",
        "The rest of this week's water: {0} in {1} min",
    ),
    (
        "session {} of {} this week: {} over {} min",
        "Session {0} of {1} this week: {2} in {3} min",
    ),
    (
        "No watering needed: root-zone depletion is {}; projected demand and rain keep it below the \
         {} trigger until the next legal morning",
        "Not needed yet: the soil is {0} short, and it waters at {1}",
    ),
    (
        "No watering needed: {} of {} depleted; waters when depletion crosses {}",
        "Not needed yet: {0} of {1} is used up, and it waters at {2}",
    ),
    (
        "Rain is forecast, but waiting without water would cross the {} stress trigger; {} net \
         bridges the gap while leaving storage for rain",
        "Rain is coming, but the soil would be too dry before it: {1} now leaves room for the rain",
    ),
    (
        "Projected demand would cross the {} trigger before the next legal morning; refill {} of \
         root-zone depletion",
        "The soil would be too dry before the next allowed morning: {1} fills it up",
    ),
    (
        "deferred: forecast rain refills the deficit ({} of {} expected)",
        "Waiting for rain: {0} of the missing {1} is expected",
    ),
    (
        "limited by the weekly target: {} of the {} target delivered in the last 7 days, {} of \
         headroom left",
        "Limited by the weekly target: {0} of {1} in the last 7 days, {2} left",
    ),
    (
        "soil refill: {} deficit over {} min (bucket {}% depleted)",
        "Fills the missing {0} in {1} min",
    ),
    (
        "Dormant: soil at {} is below the {} growth threshold for {}; holding the bucket",
        "The soil is at {0}, and what grows here waits for {1}",
    ),
    (
        "waits for tomorrow: the morning window fits {} of {} zones that need water, most depleted \
         first",
        "Waits for tomorrow: the morning has time for {0} of the {1} zones that need water, driest \
         first",
    ),
    (
        "Water need estimated from the root-zone balance. Estimated depletion is {} to {}; the \
         starting soil state is not yet fully resolved.",
        "The soil is about {0} to {1} short. LocalSky is still learning how wet it was at the start.",
    ),
    (
        "The soil estimate crosses the watering threshold. Automatic watering needs more evidence \
         from rain, watering history or a calibrated reading. Estimated depletion is {} to {}; the \
         starting soil state is not yet fully resolved.",
        "The soil is probably dry, {0} to {1} short. Rain, watering or a calibrated probe has to \
         confirm it before LocalSky waters by itself.",
    ),
    (
        "Rain coverage is incomplete before the next permitted watering morning; automatic watering \
         cannot start",
        "The rain forecast has a gap before the next allowed morning, so watering cannot start by \
         itself",
    ),
];

/// What the engine adds behind a sentence, and what the page adds.
const ADDED: &[(&str, &str)] = &[
    (
        "; soil estimate not established, using the weekly target",
        ". LocalSky is still learning the soil, so the weekly target decides",
    ),
    (
        " Even a full refill leaves projected depletion at {} before the next legal morning, above \
         the {} trigger. Available root-zone storage and permitted watering frequency cannot cover \
         the demand; more water now would drain below the roots.",
        ". It does not last until then, but more would drain below the roots.",
    ),
    (
        "; rain deferral limit reached after {} mornings",
        ", after {0} mornings of waiting for rain",
    ),
    (
        "; shorted by the {}-min cap, the rest carries to tomorrow",
        ", stopped at {0} min; the rest follows tomorrow",
    ),
    ("; limited by the {}-minute cap", ", limited to {0} min"),
    (
        "; limited by the weekly target: {} of the {} target delivered in the last 7 days, {} of \
         headroom left",
        ", limited by the weekly target: {0} of {1} in the last 7 days",
    ),
];

/// The page's sentence, or `None` for one that is not the plan's.
pub(crate) fn plan_words(text: &str) -> Option<String> {
    // The part behind goes first, or a sentence that ends in a value would take
    // it for that value. What is left may have another one.
    let with_more = ADDED.iter().find_map(|(engine, page)| {
        let start = engine.split("{}").next()?;
        let at = text.rfind(start).filter(|at| *at > 0)?;
        let values = read(engine, &text[at..])?;
        let lead = plan_words(&text[..at])?;
        Some(lead.trim_end_matches('.').to_string() + &filled(page, &values))
    });
    with_more.or_else(|| {
        SENTENCES
            .iter()
            .find_map(|(engine, page)| Some(filled(page, &read(engine, text)?)))
    })
}

/// The values that stand in the pattern's `{}`, when the text is that sentence.
fn read<'a>(pattern: &str, text: &'a str) -> Option<Vec<&'a str>> {
    let mut parts = pattern.split("{}");
    let mut rest = text.strip_prefix(parts.next()?)?;
    let mut values = Vec::new();
    let mut parts = parts.peekable();
    while let Some(part) = parts.next() {
        // The last part ends the sentence, so it is looked for from the end.
        let at = match parts.peek() {
            Some(_) => rest.find(part)?,
            None => rest.strip_suffix(part)?.len(),
        };
        values.push(&rest[..at]);
        rest = &rest[at + part.len()..];
    }
    let a_value = |v: &&str| !v.is_empty() && !v.contains("; ");
    (rest.is_empty() && values.iter().all(a_value)).then_some(values)
}

fn filled(page: &str, values: &[&str]) -> String {
    values
        .iter()
        .enumerate()
        .fold(page.to_string(), |said, (i, v)| {
            said.replace(&format!("{{{i}}}"), v)
        })
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[test]
    fn a_page_says_the_plan_in_plain_words() {
        for (engine, page) in [
            (
                "covered by rain and prior watering (0.80\" fell, 0.50\" counted: the root zone holds \
                 about 0.50\" a day, the rest drains past the roots + 0.60\" applied against the 1.00\" \
                 weekly target)",
                "Rain and watering cover this week's 1.00\": 0.50\" from rain and 0.60\" from \
                 watering. 0.80\" fell, but the soil holds only about 0.50\" a day",
            ),
            (
                "covered by rain and prior watering (12.7 mm rain + 15.2 mm applied against the 25.4 mm \
                 weekly target)",
                "Rain and watering cover this week's 25.4 mm: 12.7 mm from rain and 15.2 mm from \
                 watering",
            ),
            (
                "spaced 1 day after the last session; sessions run 3 days apart at 2 per week",
                "Last watered 1 day ago; sessions are 3 days apart",
            ),
            (
                "session 1 of 2 this week: 0.5\" over 60 min",
                "Session 1 of 2 this week: 0.5\" in 60 min",
            ),
            (
                "session 2 of 2 this week: 0.5\" over 60 min; limited by the 60-minute cap",
                "Session 2 of 2 this week: 0.5\" in 60 min, limited to 60 min",
            ),
            (
                "soil refill: 0.8\" deficit over 45 min (bucket 52% depleted); rain deferral limit \
                 reached after 3 mornings; shorted by the 45-min cap, the rest carries to tomorrow",
                "Fills the missing 0.8\" in 45 min, after 3 mornings of waiting for rain, stopped at \
                 45 min; the rest follows tomorrow",
            ),
        ] {
            assert_eq!(plan_words(engine).as_deref(), Some(page));
        }
        // A zone whose soil is not known yet waters by the week, and every one
        // of the week's sentences then has a part behind it.
        for weekly in [
            "covered by rain and prior watering (0.50\" rain + 0.60\" applied against the 1.00\" \
             weekly target)",
            "deferred for forecast rain (0.40\" expected in the next 24h weighted by probability, \
             threshold 0.25\")",
            "spaced 1 day after the last session; sessions run 3 days apart at 2 per week",
            "remaining weekly target: 0.5\" over 30 min after 1 session",
            "session 1 of 2 this week: 0.5\" over 60 min",
        ] {
            let alone = plan_words(weekly).unwrap();
            let engine =
                format!("{weekly}; soil estimate not established, using the weekly target");
            assert_eq!(
                plan_words(&engine),
                Some(format!(
                    "{alone}. LocalSky is still learning the soil, so the weekly target decides"
                ))
            );
        }
        for other in [
            "",
            "Watering is paused until you resume it",
            "session of the week",
        ] {
            assert_eq!(plan_words(other), None, "{other}");
        }
    }

    /// Every value a page asks for is one the engine's sentence has.
    #[test]
    fn a_page_asks_for_no_value_the_engine_does_not_give() {
        for (engine, page) in SENTENCES.iter().chain(ADDED) {
            let given = engine.matches("{}").count();
            for i in given..10 {
                assert!(!page.contains(&format!("{{{i}}}")), "{page}");
            }
            for word in [
                "depletion",
                "deficit",
                "bucket",
                "trigger",
                "root zone",
                "legal",
                "threshold",
            ] {
                assert!(!page.contains(word), "{page} says {word}");
            }
        }
    }
}
