//! Says that a sprinkler controller does not answer: since when, what that
//! means for watering and what to check. It reads the irrigation snapshot and
//! nothing else, so the server and the browser draw the same first frame.

use leptos::prelude::*;

use crate::components::connection::since_text;
use crate::components::ui::Icon;
use crate::config::kind_labels::friendly_source_name;
use crate::model::IrrigationSnapshot;

/// The two sentences of the banner, or None while every controller answers.
fn silence(snap: &IrrigationSnapshot) -> Option<(String, &'static str)> {
    let silent = snap.unanswering_controllers();
    let since = silent.iter().map(|c| c.since_epoch).min()?;
    let since = since_text(since, &snap.timezone);
    // Named only when the home has more than one.
    let another = snap
        .zones
        .iter()
        .filter_map(|z| z.controller_id.as_deref())
        .any(|id| silent.iter().all(|c| c.id != id));
    Some(if silent.len() > 1 {
        let names: Vec<_> = silent.iter().map(|c| friendly_source_name(&c.id)).collect();
        (
            format!(
                "Sprinkler controllers {} have not answered since {since}.",
                names.join(", ")
            ),
            " Their zones cannot be watered until they answer. Check that they have power and a \
             network connection.",
        )
    } else {
        let name = if another {
            format!(
                "Sprinkler controller {}",
                friendly_source_name(&silent[0].id)
            )
        } else {
            "The sprinkler controller".to_string()
        };
        (
            format!("{name} has not answered since {since}."),
            " Its zones cannot be watered until it answers. Check that it has power and a \
             network connection.",
        )
    })
}

#[component]
pub fn ControllerBanner(snap: ReadSignal<IrrigationSnapshot>) -> impl IntoView {
    let silence = Memo::new(move |_| snap.with(silence));
    move || {
        silence.get().map(|(what, then)| {
            view! {
                <div class="health-banner" role="status">
                    <span class="health-banner__icon" aria-hidden="true">
                        <Icon name="alert-triangle" size=16/>
                    </span>
                    <span class="health-banner__text">
                        <strong>{what}</strong>
                        {then}
                    </span>
                    <a class="health-banner__link" href="/settings?section=devices">"Your devices"</a>
                </div>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{SilentController, ZoneState};

    const NOW: i64 = 1_789_286_400; // 08:00 UTC

    fn home(silent: &[(&str, i64)], reporting: &[&str]) -> IrrigationSnapshot {
        IrrigationSnapshot {
            last_refresh_epoch: NOW,
            timezone: "UTC".into(),
            silent_controllers: silent
                .iter()
                .map(|(id, for_s)| SilentController {
                    id: (*id).into(),
                    since_epoch: NOW - for_s,
                })
                .collect(),
            zones: reporting
                .iter()
                .map(|id| ZoneState {
                    controller_id: Some((*id).into()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_silent_controller_is_said_after_a_minute_and_named_beside_another() {
        assert_eq!(silence(&home(&[], &["yard"])), None);
        assert_eq!(
            silence(&home(&[("yard", 20)], &[])),
            None,
            "one missed answer means nothing"
        );
        let (what, _) = silence(&home(&[("yard", 60)], &[])).unwrap();
        assert!(
            what.starts_with("The sprinkler controller has not answered since "),
            "{what}"
        );
        let (what, _) = silence(&home(&[("back_yard", 60)], &["front"])).unwrap();
        assert!(
            what.starts_with("Sprinkler controller Back Yard has "),
            "{what}"
        );
        let (what, _) = silence(&home(&[("back_yard", 60), ("rainbird", 90)], &[])).unwrap();
        assert!(
            what.starts_with("Sprinkler controllers Back Yard, Rain Bird have "),
            "{what}"
        );
    }

    #[test]
    fn the_time_a_controller_fell_silent_is_kept_from_refresh_to_refresh() {
        let mut later = home(&[("yard", 0), ("drip", 0)], &[]);
        later.keep_silence_since(&home(&[("yard", 7_200)], &[]));
        assert_eq!(later.silent_controllers[0].since_epoch, NOW - 7_200);
        assert_eq!(later.silent_controllers[1].since_epoch, NOW);
        assert_eq!(later.unanswering_controllers().len(), 1);
    }

    /// A missed answer changes nothing yet, a minute of them does, and what
    /// nobody asked or could ask is unknown.
    #[test]
    fn whether_a_controller_answers_is_said_only_when_it_is_known() {
        let answers = |mut now: IrrigationSnapshot, before: &IrrigationSnapshot| {
            now.keep_silence_since(before);
            now.controller_answers("yard")
        };
        let well = IrrigationSnapshot {
            answering_controllers: vec!["yard".into()],
            ..home(&[], &[])
        };
        assert_eq!(well.controller_answers("yard"), Some(true));
        assert_eq!(well.controller_answers("drip"), None);
        let started = home(&[], &[]);
        assert_eq!(answers(home(&[("yard", 0)], &[]), &well), Some(true));
        assert_eq!(answers(home(&[("yard", 0)], &[]), &started), None);
        assert_eq!(answers(home(&[("yard", 60)], &[]), &well), Some(false));
        assert_eq!(answers(home(&[("yard", 60)], &[]), &started), Some(false));
        // A refresh that failed says nothing about anybody.
        let failed = IrrigationSnapshot {
            refresh_failed: true,
            ..well
        };
        assert_eq!(failed.controller_answers("yard"), None);
    }
}
