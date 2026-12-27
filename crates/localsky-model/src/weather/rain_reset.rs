// Rain from a gauge whose daily total resets at a set time of day.
//
// LocalSky's day is the calendar day. A gauge that resets its total at
// 09:00 (the convention of the Australian Bureau of Meteorology) reports
// something else: rain since 09:00. This module turns consecutive readings
// of such a gauge into the rain that fell between them, and the store adds
// those amounts to its own calendar-day total, the way it adds the minutes
// of a station that reports minutes.
//
// Pure: no clock is read here. Every instant arrives with a reading, and
// local time comes from the deployment's `Calendar`.

use crate::engine::calendar::Calendar;
use crate::engine::clock::CivilDay;

/// How late the gauge may reset after the time it was given.
///
/// A reset this long before the time is recognized too when the total falls
/// from more than zero. After a dry day there is no fall to see, and the rain
/// between the gauge's reset and the given time can count twice: the same
/// readings from a gauge that is on time are two amounts of rain. The time
/// LocalSky proposes is therefore the quarter hour at or before the fall it
/// saw, and the guide asks the user to set the exact minute.
pub const CLOCK_TOLERANCE_S: i64 = 10 * 60;

/// Slack before a fall in a rain total counts as a fall.
///
/// A gauge that reports hundredths can jitter in the last place on a unit
/// conversion round trip. Real per-minute rain mapped to a daily field
/// drops by far more than this the moment the minute is dry.
pub const FALL_EPSILON_IN: f64 = 0.005;

/// A change smaller than this is the same reading.
const HELD_IN: f64 = 0.001;

/// More rain than this per second did not fall: 0.2 in (5 mm) a minute,
/// which is 12 in an hour. It separates a total that restarted under heavy
/// rain from an old total that has not restarted yet.
const PLAUSIBLE_IN_PER_S: f64 = 0.2 / 60.0;

/// The last reading taken from a gauge, and what is settled about its reset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GaugeMark {
    /// The gauge's total: the highest it has reported since its last reset.
    pub value_in: f64,
    /// When that reading was taken.
    pub at: i64,
    /// The latest scheduled reset that is accounted for.
    reset_done: i64,
    /// Set once rain was seen just after a reset that the total itself did
    /// not show: the part of the total that is not counted yet. It is added
    /// once the time for a late reset has passed without a fall. Zero is a
    /// reset seen with nothing left to add.
    owed_in: Option<f64>,
}

/// What one reading adds to the day.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GaugeStep {
    /// Rain since the previous reading. Never negative.
    pub added_in: f64,
    /// The total fell away from the reset time, so the mapping is in doubt.
    pub fell: bool,
    /// Carry this to the next reading.
    pub mark: GaugeMark,
}

/// When the gauge resets on `day`: `minute` after midnight, wall-clock time.
///
/// Through the offset in force at that time, so 09:00 is 09:00 on the day
/// the clocks change too. A time the clocks skip lands an hour later.
fn reset_on(cal: Calendar, day: CivilDay, minute: u32) -> Option<i64> {
    let wall = day
        .naive()
        .and_hms_opt(minute / 60, minute % 60, 0)?
        .and_utc()
        .timestamp();
    let before = i64::from(cal.offset_at(wall - 86_400)?);
    let near = i64::from(cal.offset_at(wall - before)?);
    let at = wall - near;
    if i64::from(cal.offset_at(at)?) == near {
        Some(at)
    } else {
        Some(wall - before)
    }
}

/// The last two scheduled resets at or before `until`, older first.
fn last_two_resets(cal: Calendar, minute: u32, until: i64) -> Option<(i64, i64)> {
    let day = cal.date_of(until)?;
    let before = day.pred()?;
    let latest = reset_on(cal, day, minute)?;
    if latest <= until {
        return Some((reset_on(cal, before, minute)?, latest));
    }
    Some((
        reset_on(cal, before.pred()?, minute)?,
        reset_on(cal, before, minute)?,
    ))
}

/// The rain a new reading `(value_in, at)` adds, given the previous one.
///
/// `reset_minute` is the gauge's reset time in minutes after local midnight.
///
/// * A scheduled reset lies between the two readings: the new value is rain
///   since the reset, and all of it is added, also when the value rose
///   because heavy rain followed the reset.
/// * No reset between them, and the value rose: the difference is added.
/// * No reset between them, and the value fell: nothing is added, and the
///   higher value stays the baseline, so a value that goes up and down all
///   day cannot run the total up.
/// * No previous reading: the value is today's rain if the gauge has reset
///   today, and otherwise only a baseline, because nobody knows how much of
///   it fell before midnight. A reading from before yesterday counts as none:
///   the replay after a restart starts one day earlier than that, so that
///   yesterday's first reading is judged by the one before it, as it was in
///   the running app. Both must give the same day.
///
/// A total that is exactly the same after the reset time is not added: rain
/// that lands on the same figure is rare, and a gauge that resets at another
/// time than the one it was given shows this every day.
///
/// Within `CLOCK_TOLERANCE_S` of the reset time the gauge's own clock
/// decides: a fall there is the reset, and until one is seen an unchanged
/// total is still the old one. Adding it again at 09:00 sharp would count a
/// day's rain twice whenever the gauge runs a minute late.
pub fn rain_since(
    prev: Option<GaugeMark>,
    value_in: f64,
    at: i64,
    reset_minute: u32,
    cal: Calendar,
) -> GaugeStep {
    let step =
        |added_in: f64, fell: bool, value_in: f64, reset_done: i64, owed: Option<f64>| GaugeStep {
            added_in,
            fell,
            mark: GaugeMark {
                value_in,
                at,
                reset_done,
                owed_in: owed,
            },
        };
    let Some((earlier, latest)) = last_two_resets(cal, reset_minute, at + CLOCK_TOLERANCE_S) else {
        return step(0.0, false, value_in, i64::MIN, None);
    };
    // Past the tolerance, the gauge has reset, whatever its clock says.
    let over = at > latest + CLOCK_TOLERANCE_S;
    let accounted = if over { latest } else { earlier };
    // Just after the reset, and little enough to have fallen since.
    let since_reset = !over
        && at >= latest
        && value_in > HELD_IN
        && value_in <= (at - latest) as f64 * PLAUSIBLE_IN_PER_S;

    let yesterday = cal.date_of(at).and_then(CivilDay::pred);
    let Some(prev) = prev.filter(|p| cal.date_of(p.at) >= yesterday) else {
        let today = over && cal.date_of(latest) == cal.date_of(at);
        return step(
            if today { value_in } else { 0.0 },
            false,
            value_in,
            accounted,
            since_reset.then_some(value_in),
        );
    };
    let fell =
        value_in + FALL_EPSILON_IN < prev.value_in || (value_in <= 0.0 && value_in < prev.value_in);
    let rise = (value_in - prev.value_in).max(0.0);
    let highest = value_in.max(prev.value_in);
    // Once the time for a late reset has passed: what this reading adds, the
    // gauge's total, and the part of that total counted before this reading.
    let settle = || {
        if fell {
            return (value_in, value_in, 0.0);
        }
        // A total that has not risen since the first reading is not new rain.
        if let Some(owed_in) = prev.owed_in.filter(|owed| highest - owed > HELD_IN) {
            return (rise + owed_in, highest, prev.value_in);
        }
        if at - prev.at > CLOCK_TOLERANCE_S && rise > HELD_IN {
            return (value_in, value_in, 0.0);
        }
        (rise, highest, prev.value_in)
    };
    if prev.reset_done < earlier {
        if over || prev.at < earlier {
            // A whole reset lies between the two readings: `earlier`, or
            // `latest` when its tolerance has passed too.
            let owed_in = since_reset.then_some(0.0);
            return step(value_in, false, value_in, accounted, owed_in);
        }
        // The previous reading came just after `earlier`, before that reset
        // was settled, and `latest` is only now due. Settle `earlier` first,
        // as a reading before the tolerance of `latest` does.
        let (added_in, total_in, before_in) = settle();
        let owed_in = (since_reset && value_in - before_in > HELD_IN).then_some(before_in);
        return step(added_in, false, total_in, earlier, owed_in);
    }
    if prev.reset_done >= latest {
        return if fell {
            step(0.0, true, prev.value_in, latest, None)
        } else {
            step(rise, false, highest, latest, None)
        };
    }
    // The latest reset is due and has not been seen yet.
    if fell {
        return step(value_in, false, value_in, latest, None);
    }
    if !over {
        // From an old total of zero, a first rise after the reset says as
        // much as one across it.
        let crossed = prev.at < latest || prev.value_in <= HELD_IN;
        let owed_in = if since_reset && crossed && rise > HELD_IN {
            Some(prev.value_in)
        } else {
            prev.owed_in
        };
        return step(rise, false, highest, earlier, owed_in);
    }
    let (added_in, total_in, _) = settle();
    step(added_in, false, total_in, latest, None)
}

impl GaugeMark {
    /// The same reading under a changed reset time: the gauge's total is
    /// already counted, so no reset before this reading is still due.
    pub fn retimed(self, reset_minute: u32, cal: Calendar) -> Self {
        let first = rain_since(None, self.value_in, self.at, reset_minute, cal);
        Self {
            reset_done: first.mark.reset_done,
            owed_in: None,
            ..self
        }
    }
}

/// Whether a mapping's `field` names the daily rain total, in any of the
/// spellings a stored config may carry.
pub fn is_rain_today(field: &str) -> bool {
    matches!(
        field.trim().replace('_', "").to_ascii_lowercase().as_str(),
        "raintodayin" | "dailyrainin"
    )
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use crate::engine::calendar::ZoneOps;
    use crate::engine::clock::LocalStart;
    use chrono::{Offset, TimeZone};

    const NINE: u32 = 9 * 60;

    /// Sydney, named, so the clock change is real and the answer does not
    /// depend on the host's time zone.
    static SYDNEY: ZoneOps = ZoneOps {
        offset_at: |epoch| {
            chrono_tz::Australia::Sydney
                .timestamp_opt(epoch, 0)
                .single()
                .map(|t| t.offset().fix().local_minus_utc())
        },
        day_start: |day| match day.and_hms_opt(0, 0, 0).and_then(|t| {
            chrono_tz::Australia::Sydney
                .from_local_datetime(&t)
                .single()
        }) {
            Some(t) => LocalStart::At(t.timestamp()),
            None => LocalStart::Unrepresentable,
        },
    };

    fn sydney() -> Calendar {
        Calendar::zone(&SYDNEY)
    }

    /// A Sydney wall-clock time as an epoch.
    fn at(mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        chrono_tz::Australia::Sydney
            .with_ymd_and_hms(2026, mo, d, h, mi, 0)
            .single()
            .unwrap()
            .timestamp()
    }

    /// Feed readings through the rule. Returns (rain added, falls).
    fn run(readings: &[(i64, f64)]) -> (f64, usize) {
        let mut mark = None;
        let (mut total, mut falls) = (0.0, 0);
        for &(when, value) in readings {
            let s = rain_since(mark, value, when, NINE, sydney());
            total += s.added_in;
            falls += usize::from(s.fell);
            mark = Some(s.mark);
        }
        (total, falls)
    }

    #[test]
    fn the_cases_of_the_rule() {
        // (what, readings, rain after the baseline, falls)
        type Case = (&'static str, Vec<(i64, f64)>, f64, usize);
        let cases: Vec<Case> = vec![
            (
                "a rise is the difference",
                vec![(at(6, 10, 14, 0), 0.0), (at(6, 10, 14, 5), 0.2)],
                0.2,
                0,
            ),
            (
                "a held total adds nothing",
                vec![
                    (at(6, 10, 7, 0), 0.4),
                    (at(6, 10, 7, 5), 0.4),
                    (at(6, 10, 7, 10), 0.4),
                ],
                0.0,
                0,
            ),
            (
                "the reset itself adds nothing on a dry morning",
                vec![(at(6, 10, 8, 59), 0.4), (at(6, 10, 9, 1), 0.0)],
                0.0,
                0,
            ),
            (
                "a fall at the reset adds all of the new value",
                vec![(at(6, 10, 8, 59), 0.4), (at(6, 10, 9, 5), 0.1)],
                0.1,
                0,
            ),
            (
                "readings an hour apart, less rain after the reset",
                vec![(at(6, 10, 8, 30), 0.4), (at(6, 10, 9, 30), 0.1)],
                0.1,
                0,
            ),
            (
                "readings an hour apart, more rain after the reset",
                vec![(at(6, 10, 8, 30), 0.1), (at(6, 10, 9, 30), 0.6)],
                0.6,
                0,
            ),
            (
                "hourly on the hour: the 09:00 report is still the old total",
                vec![
                    (at(6, 10, 8, 0), 0.2),
                    (at(6, 10, 9, 0), 0.3),
                    (at(6, 10, 10, 0), 0.5),
                ],
                0.1 + 0.5,
                0,
            ),
            (
                "readings ten minutes apart, heavy rain hides the reset",
                vec![
                    (at(6, 10, 8, 55), 0.1),
                    (at(6, 10, 9, 5), 0.3),
                    (at(6, 10, 9, 15), 0.4),
                ],
                0.3 + 0.1,
                0,
            ),
            (
                "the gauge's clock is four minutes late",
                vec![
                    (at(6, 10, 8, 59), 2.0),
                    (at(6, 10, 9, 0), 2.0),
                    (at(6, 10, 9, 2), 2.01),
                    (at(6, 10, 9, 5), 0.0),
                    (at(6, 10, 9, 20), 0.02),
                ],
                0.01 + 0.02,
                0,
            ),
            (
                "the gauge's clock is four minutes early",
                vec![
                    (at(6, 10, 8, 55), 2.0),
                    (at(6, 10, 8, 57), 0.0),
                    (at(6, 10, 8, 59), 0.05),
                    (at(6, 10, 9, 1), 0.06),
                    (at(6, 10, 9, 30), 0.07),
                ],
                0.07,
                0,
            ),
            (
                "a total that never restarts is not counted again",
                vec![
                    (at(6, 10, 8, 55), 1.0),
                    (at(6, 10, 9, 0), 1.0),
                    (at(6, 10, 9, 5), 1.0),
                    (at(6, 10, 9, 10), 1.0),
                    (at(6, 10, 9, 15), 1.0),
                    (at(6, 10, 9, 20), 1.0),
                ],
                0.0,
                0,
            ),
            (
                "a fall away from the reset is held, and rain counts above it",
                vec![
                    (at(6, 10, 14, 0), 0.5),
                    (at(6, 10, 14, 5), 0.1),
                    (at(6, 10, 14, 10), 0.4),
                    (at(6, 10, 14, 15), 0.6),
                ],
                0.5 + 0.1,
                2,
            ),
            (
                "jitter in the last place does not add up",
                vec![
                    (at(6, 10, 7, 0), 0.500),
                    (at(6, 10, 7, 1), 0.497),
                    (at(6, 10, 7, 2), 0.500),
                    (at(6, 10, 7, 3), 0.497),
                    (at(6, 10, 7, 4), 0.500),
                ],
                0.0,
                0,
            ),
            (
                "two days without a reading",
                vec![(at(6, 10, 14, 0), 0.0), (at(6, 12, 14, 0), 0.3)],
                0.3,
                0,
            ),
            (
                "rain from the reset on, after a dry day",
                vec![
                    (at(6, 10, 8, 33), 0.0),
                    (at(6, 10, 9, 3), 0.05),
                    (at(6, 10, 9, 33), 0.30),
                ],
                0.30,
                0,
            ),
            (
                "the first reading after a silent day comes just after the reset",
                vec![
                    (at(6, 9, 9, 1), 0.0),
                    (at(6, 10, 9, 4), 0.01),
                    (at(6, 10, 9, 20), 0.02),
                    (at(6, 10, 9, 41), 0.03),
                ],
                0.03,
                0,
            ),
            (
                "rain starts between two readings just after the reset",
                vec![
                    (at(6, 10, 8, 59), 0.0),
                    (at(6, 10, 9, 2), 0.0),
                    (at(6, 10, 9, 5), 0.05),
                    (at(6, 10, 9, 33), 0.30),
                ],
                0.30,
                0,
            ),
            (
                "two readings just after the reset, after days of silence",
                vec![
                    (at(6, 7, 14, 0), 0.0),
                    (at(6, 10, 9, 4), 0.01),
                    (at(6, 10, 9, 8), 0.02),
                    (at(6, 10, 9, 20), 0.03),
                ],
                0.03,
                0,
            ),
            (
                "a shower just after a reset, then a tip just before the next one",
                vec![
                    (at(6, 9, 8, 59), 0.0),
                    (at(6, 9, 9, 2), 0.05),
                    (at(6, 9, 9, 6), 0.10),
                    (at(6, 10, 8, 55), 0.12),
                ],
                0.12,
                0,
            ),
            (
                "the same, with the tip more than ten minutes before the reset",
                vec![
                    (at(6, 9, 8, 59), 0.0),
                    (at(6, 9, 9, 2), 0.05),
                    (at(6, 9, 9, 6), 0.10),
                    (at(6, 10, 8, 40), 0.12),
                ],
                0.12,
                0,
            ),
            (
                "the same, with the tip just before a reset that comes late",
                vec![
                    (at(6, 9, 8, 59), 0.0),
                    (at(6, 9, 9, 2), 0.05),
                    (at(6, 9, 9, 6), 0.10),
                    (at(6, 10, 9, 3), 0.12),
                    (at(6, 10, 9, 5), 0.0),
                ],
                0.12,
                0,
            ),
            (
                "a shower just after each of two resets, and no fall is seen",
                vec![
                    (at(6, 9, 8, 59), 0.0),
                    (at(6, 9, 9, 2), 0.05),
                    (at(6, 9, 9, 6), 0.10),
                    (at(6, 10, 9, 4), 0.12),
                    (at(6, 10, 9, 20), 0.13),
                ],
                0.10 + 0.13,
                0,
            ),
            (
                "a shower just after a reset, then silence until past the next one",
                vec![
                    (at(6, 9, 8, 59), 0.30),
                    (at(6, 9, 9, 2), 0.35),
                    (at(6, 10, 9, 20), 0.36),
                ],
                0.05 + 0.36,
                0,
            ),
            // Declared limits, not goals. These gauges reset before the time they
            // were given, after a dry day, so no fall shows it. A gauge that is
            // on time can send the same readings, and for it the totals are right.
            (
                "limit: resets at 08:55, read hourly, 0.08 of 0.90 counts twice",
                vec![
                    (at(6, 10, 8, 0), 0.0),
                    (at(6, 10, 9, 0), 0.08),
                    (at(6, 10, 10, 0), 0.90),
                ],
                0.98,
                0,
            ),
            (
                "limit: resets at 08:56, read often, 0.05 of 0.07 counts twice",
                vec![
                    (at(6, 10, 8, 55), 0.0),
                    (at(6, 10, 8, 57), 0.0),
                    (at(6, 10, 8, 59), 0.05),
                    (at(6, 10, 9, 1), 0.06),
                    (at(6, 10, 9, 30), 0.07),
                ],
                0.12,
                0,
            ),
        ];
        let mut wrong = Vec::new();
        for (what, readings, rain, falls) in cases {
            let (total, fell) = run(&readings);
            if (total - rain).abs() > 1e-9 || fell != falls {
                wrong.push(format!(
                    "{what}: {total:.3} and {fell} falls, not {rain:.3} and {falls}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_first_reading_is_todays_rain_only_after_todays_reset() {
        let first = |when| rain_since(None, 0.4, when, NINE, sydney());
        assert_eq!(first(at(6, 10, 9, 30)).added_in, 0.4, "reset today");
        assert_eq!(first(at(6, 10, 7, 0)).added_in, 0.0, "reset yesterday");
        // Near the reset time nobody can tell the old total from the new.
        assert_eq!(first(at(6, 10, 9, 2)).added_in, 0.0);
    }

    /// Sydney's clocks went forward on 4 October 2026 and back on 5 April.
    /// The gauge resets at 09:00 on its wall clock on both days, and the 23
    /// and 25 hour days hold exactly one reset each.
    #[test]
    fn a_clock_change_on_the_reset_day_moves_nothing() {
        for (mo, d) in [(10, 4), (4, 5)] {
            let nine = at(mo, d, 9, 0);
            assert_eq!(
                last_two_resets(sydney(), NINE, nine),
                Some((at(mo, d - 1, 9, 0), nine))
            );
            assert_eq!(
                last_two_resets(sydney(), NINE, nine - 1).map(|r| r.1),
                Some(at(mo, d - 1, 9, 0))
            );
            let (total, falls) = run(&[
                (at(mo, d - 1, 23, 30), 0.0),
                (at(mo, d, 1, 30), 0.1),
                (at(mo, d, 3, 30), 0.2),
                (at(mo, d, 8, 30), 0.3),
                (at(mo, d, 9, 30), 0.4),
                (at(mo, d, 10, 30), 0.5),
            ]);
            assert!((total - 0.8).abs() < 1e-9, "{mo}/{d}: {total}");
            assert_eq!(falls, 0);
        }
    }

    /// 02:30 does not exist on 4 October 2026 in Sydney. The day still has
    /// one reset, an hour later on the wall clock.
    #[test]
    fn a_reset_time_the_clocks_skip_still_happens_once() {
        let half_past_two = 2 * 60 + 30;
        assert_eq!(
            last_two_resets(sydney(), half_past_two, at(10, 4, 12, 0)),
            Some((at(10, 3, 2, 30), at(10, 4, 3, 30)))
        );
    }

    #[test]
    fn a_changed_reset_time_leaves_nothing_due() {
        let first = rain_since(None, 0.4, at(6, 10, 12, 0), NINE, sydney());
        let moved = first.mark.retimed(11 * 60, sydney());
        let next = rain_since(Some(moved), 0.45, at(6, 10, 12, 5), 11 * 60, sydney());
        assert!((next.added_in - 0.05).abs() < 1e-9);
    }

    #[test]
    fn the_spellings_of_rain_today() {
        for yes in [
            "rain_today_in",
            "RainTodayIn",
            "dailyrainin",
            " rain_today_in ",
        ] {
            assert!(is_rain_today(yes), "{yes}");
        }
        for no in ["rain_intensity_in_hr", "RainLastMinIn", "", "air_temp_f"] {
            assert!(!is_rain_today(no), "{no}");
        }
    }
}
