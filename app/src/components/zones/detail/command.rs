// Run and Stop for one zone: the request, what the page shows until the
// controller confirms it, and what it says when that does not come.

use std::collections::BTreeMap;
use std::sync::Arc;

use leptos::ev::MouseEvent;
use leptos::prelude::*;
use serde_json::json;

use super::{zone_in, ZoneSource};
use crate::components::irrigation::controls::post_action_body_then;
use crate::components::request_error::RequestError;
use crate::components::ui::{use_toast, Button, Stepper, ToastHub};
use crate::model::{IrrigationSnapshot, ZoneState};

/// How long the optimistic pending flag waits for the streamed snapshot to
/// confirm a dispatched change before it clears and says something. Two
/// snapshot ticks. Deliberately NOT stretched to cover a cloud controller's
/// poll throttle: a longer spinner is not more truthful than saying the
/// controller accepted the change and is not reporting yet.
// Read only from the hydrate-only deadline timer and the unit tests.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
const CONFIRM_DEADLINE_S: u32 = 25;

/// A controller's status-readback interval in plain words, for the message
/// shown when a change was accepted but the controller has not reported it
/// inside the confirm window. Under two minutes stays in seconds, so a 60s
/// poll floor reads as "60 seconds" rather than being rounded into a
/// minute count that overstates the wait; from two minutes up it is
/// rounded minutes, which is always plural.
// Called only from the hydrate-only deadline timer and the unit tests.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn poll_interval_phrase(seconds: u32) -> String {
    if seconds < 120 {
        return format!("{seconds} seconds");
    }
    format!("{} minutes", (seconds + 30) / 60)
}

/// A start (`run`) or a stop somebody asked for on this page.
#[derive(Debug, Clone, PartialEq)]
struct Asked {
    run: bool,
    /// Which request of this page it is. A late answer or deadline of an
    /// earlier one leaves a newer one for the same zone alone.
    nth: u64,
    /// The dispatching controller's status-readback interval, from the action
    /// response (null when it reads state on demand). A cloud controller polls
    /// on a throttle longer than the confirm window, so a run can be accepted
    /// and still not read back as running inside it. Knowing the number is what
    /// lets the deadline message say that plainly instead of implying the
    /// controller never answered.
    confirm_within_s: Option<u32>,
    /// Whether a CONTROLLER took this command. The registry path stamps
    /// `dispatched: "controller:<id>"` on its response; the legacy Home
    /// Assistant service-call path never does. An HA-source deploy with no
    /// controllers configured must not be sent to a controller page it has
    /// nothing on, which is what a single unconditional message did.
    via_controller: bool,
}

impl Asked {
    /// Whether the zone is now as asked. A controller with no readback never
    /// confirms; the ledger (LocalSky's own record of the command) stands in
    /// for it.
    // Called only from the hydrate-only reconcile effect and the unit tests.
    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    fn confirmed_by(&self, snap: &IrrigationSnapshot, zone: &str) -> bool {
        zone_in(snap, zone).is_some_and(|z| {
            let running = if z.running_known {
                z.running
            } else {
                z.ledger_running
            };
            running == self.run
        })
    }
}

/// What each zone was asked for and does not show yet. A zone has its own
/// entry: the reader may go on to another zone, and give that one a command
/// too, before the first is confirmed.
type Waiting = BTreeMap<Arc<str>, Asked>;

/// Takes this request out, unless the zone waits for a newer one or for none.
fn take(waiting: &mut Waiting, zone: &str, nth: u64) -> Option<Asked> {
    waiting.get(zone).filter(|asked| asked.nth == nth)?;
    waiting.remove(zone)
}

/// The minutes a zone's stepper starts from: ten, or the zone's longest run
/// where that is shorter.
fn usual_minutes(zone: &ZoneState) -> f64 {
    match zone
        .math
        .as_ref()
        .map(|math| math.max_duration_seconds / 60)
    {
        None | Some(0) => 10.0,
        Some(longest) => f64::from(longest.min(10)),
    }
}

/// The commands under way. Made once per page: everything here outlives the
/// zone it was given for, and its answer.
#[derive(Clone, Copy)]
pub(super) struct Commands {
    snap: ReadSignal<IrrigationSnapshot>,
    /// Optimistic control state. An entry goes once the streamed snapshot
    /// confirms the new running state, or with a toast if the controller never
    /// confirms within the deadline.
    waiting: RwSignal<Waiting>,
    /// How many requests this page has sent.
    sent: StoredValue<u64>,
    /// The minutes in each zone's stepper, for as long as the page is open.
    minutes: StoredValue<BTreeMap<Arc<str>, ArcRwSignal<f64>>>,
    done: Callback<(Arc<str>, u64, Answer)>,
    // Read only from the hydrate-only deadline timer.
    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    toast: ToastHub,
}

type Answer = Result<Option<serde_json::Value>, RequestError>;

impl Commands {
    pub(super) fn new(snap: ReadSignal<IrrigationSnapshot>) -> Self {
        let waiting: RwSignal<Waiting> = RwSignal::new(Waiting::new());
        // The toast hub, resolved ONCE at component scope. Resolving it inside
        // a detached continuation is a context lookup with no owner to read
        // from; the hub itself is shell-owned and outlives every view here.
        let toast = use_toast();

        // Action results land here. Created at COMPONENT scope on purpose:
        // built where the zone is drawn, it would be disposed with that zone
        // before a slow response arrived, and a failed dispatch would deliver
        // its error to a dead callback. Every signal touch uses try_* because
        // this runs from a detached continuation and wasm-release is
        // panic=abort.
        let done = Callback::new(move |(zone, nth, answer): (Arc<str>, u64, Answer)| {
            match answer {
                Ok(body) => {
                    let v = body.unwrap_or(serde_json::Value::Null);
                    let _ = waiting.try_update(|waiting| {
                        let Some(asked) = waiting.get_mut(&zone).filter(|asked| asked.nth == nth)
                        else {
                            return;
                        };
                        asked.confirm_within_s = v
                            .get("confirm_within_s")
                            .and_then(|n| n.as_u64())
                            .map(|n| n as u32);
                        asked.via_controller = v.get("dispatched").is_some();
                    });
                    // A controller with no per-zone stop reports the real scope
                    // (the whole device stopped); relay it verbatim.
                    if let Some(note) = v.get("note").and_then(|n| n.as_str()) {
                        toast.info(note.to_string());
                    }
                }
                Err(e) => {
                    let _ = waiting.try_update(|waiting| take(waiting, &zone, nth));
                    e.show(toast, "Zone command failed");
                }
            }
        });

        #[cfg(feature = "hydrate")]
        Effect::new(move |_| {
            let confirmed = snap.with(|s| {
                waiting.with(|waiting| {
                    waiting
                        .iter()
                        .any(|(zone, asked)| asked.confirmed_by(s, zone))
                })
            });
            if confirmed {
                snap.with_untracked(|s| {
                    waiting.update(|waiting| {
                        waiting.retain(|zone, asked| !asked.confirmed_by(s, zone));
                    });
                });
            }
        });

        Self {
            snap,
            waiting,
            sent: StoredValue::new(0),
            minutes: StoredValue::new(BTreeMap::new()),
            done,
            toast,
        }
    }

    /// What was asked of this zone and is not confirmed yet: a start
    /// (`Some(true)`) or a stop.
    pub(super) fn waiting(self, zone: &ZoneSource) -> Memo<Option<bool>> {
        let slug = zone.slug.clone();
        Memo::new(move |_| {
            self.waiting
                .with(|waiting| waiting.get(&slug).map(|asked| asked.run))
        })
    }

    /// The minutes in this zone's stepper: as the reader left them, or as many
    /// as the zone starts from.
    pub(super) fn minutes(self, zone: &ZoneSource) -> RwSignal<f64> {
        let usual = || {
            ArcRwSignal::new(
                self.snap
                    .with_untracked(|s| zone_in(s, &zone.slug).map_or(10.0, usual_minutes)),
            )
        };
        self.minutes
            .try_update_value(|all| all.entry(zone.slug.clone()).or_insert_with(usual).clone())
            .unwrap_or_else(usual)
            .into()
    }

    fn send(self, zone: Arc<str>, run: bool, body: serde_json::Value) {
        self.sent.update_value(|n| *n += 1);
        let nth = self.sent.get_value();
        self.waiting.update(|waiting| {
            waiting.insert(
                zone.clone(),
                Asked {
                    run,
                    nth,
                    confirm_within_s: None,
                    via_controller: false,
                },
            );
        });
        #[cfg(feature = "hydrate")]
        self.give_up_later(zone.clone(), nth);
        post_action_body_then(body, move |answer| {
            let _ = self.done.try_run((zone, nth, answer));
        });
    }

    /// The deadline of one request: it takes back a pending state the snapshot
    /// never confirmed and says what is actually known.
    #[cfg(feature = "hydrate")]
    fn give_up_later(self, zone: Arc<str>, nth: u64) {
        let Self {
            snap,
            waiting,
            toast,
            ..
        } = self;
        leptos::task::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(CONFIRM_DEADLINE_S * 1_000).await;
            // This continuation is detached, so it can outlive the
            // route-scoped view: navigating away disposes `waiting` while the
            // timer is still pending. It is read with the non-panicking try_*
            // accessors (a plain update aborts on a disposed signal, and
            // wasm-release is panic=abort, which would poison the whole app).
            // If the view is gone, or the zone was confirmed or asked again,
            // there is nothing to time out; just exit.
            let Some(asked) = waiting
                .try_update(|waiting| take(waiting, &zone, nth))
                .flatten()
            else {
                return;
            };
            // Whether the zone's controller reports state at all. The "has not
            // reported the change" warning is for a controller that CAN report
            // and did not; one that cannot is not late, it is silent by
            // design: the command went out, and LocalSky's own record already
            // shows it.
            let reports = snap
                .try_with_untracked(|s| zone_in(s, &zone).is_none_or(|z| z.running_known))
                .unwrap_or(true);
            if !reports {
                return;
            }
            match asked.confirm_within_s {
                // The controller took the change; its own status poll is simply
                // slower than this window. Saying it failed would be wrong, so
                // say what happened.
                Some(s) if s > CONFIRM_DEADLINE_S => toast.info(format!(
                    "The controller accepted the change. It reports its state about \
                     every {}, so this zone can keep showing the old state for up \
                     to that long.",
                    poll_interval_phrase(s)
                )),
                // No readback lag to blame and a CONTROLLER took the command:
                // it genuinely has not reported the change. Point at the page
                // that lists controllers and at Scan zones, which is the live
                // probe that page actually has. The Sensors hub cannot help:
                // its inventory is sources and flow-capable controllers, and a
                // Rachio honestly reports no flow meter, so it structurally
                // never appears there.
                _ if asked.via_controller => toast.warn(
                    "The controller has not reported the change. Open Settings, then \
                     Devices, open the controller with Edit, and use Scan zones to \
                     check it answers.",
                ),
                // No controller took it: this is the legacy Home Assistant
                // service-call path, where the entity is the thing that did
                // not change.
                _ => toast.warn(
                    "Home Assistant accepted the command, but the zone's entity has \
                     not changed. Check the sprinkler entities in Home Assistant.",
                ),
            }
        });
    }
}

/// Stop while the zone runs, else Run now with its minutes.
#[component]
pub(super) fn ZoneActions(
    zone: ZoneSource,
    commands: Commands,
    waiting: Memo<Option<bool>>,
    run_min: RwSignal<f64>,
    alone: bool,
) -> impl IntoView {
    let running = zone.memo(|_, z| z.is_running_or_unconfirmed());
    let loading = Signal::derive(move || waiting.get().is_some());
    let stop_zone = zone.slug.clone();
    let on_stop = Callback::new(move |_: MouseEvent| {
        let zone = stop_zone.clone();
        let body = json!({ "kind": "stop", "zone": &*zone });
        commands.send(zone, false, body);
    });
    let run_zone = zone.slug;
    let on_run = Callback::new(move |_: MouseEvent| {
        let zone = run_zone.clone();
        let seconds = (run_min.get_untracked() * 60.0).round().max(1.0) as u32;
        let body = json!({ "kind": "run", "zone": &*zone, "seconds": seconds });
        commands.send(zone, true, body);
    });
    view! {
        <section class="zone-detail__panel zone-detail__actions">
            {move || if running.get() {
                view! {
                    <Button variant="danger" icon="stop" loading on_click=on_stop>"Stop zone"</Button>
                }.into_any()
            } else {
                view! {
                    <div class="zone-detail__run">
                        <Stepper value=run_min min=1.0 max=120.0 step=1.0 suffix=" min"/>
                        <Button
                            variant={if alone { "primary" } else { "secondary" }}
                            icon="play"
                            loading
                            on_click=on_run
                        >"Run now"</Button>
                    </div>
                }.into_any()
            }}
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::super::yard;
    use super::*;
    use crate::model::{ZoneMath, ZoneState};

    /// The confirm window is SHORTER than a cloud controller's poll floor,
    /// which is why the deadline message has to be able to say "accepted,
    /// not reported yet" instead of implying a failure: stretching the
    /// timer past the floor would only hide the wait behind a longer
    /// spinner. Both Rachio poll values must land on that branch.
    #[test]
    fn a_throttled_cloud_poll_outruns_the_confirm_window() {
        for interval in [60u32, 120] {
            assert!(
                interval > CONFIRM_DEADLINE_S,
                "a {interval}s status poll must take the accepted-but-not-reported branch"
            );
        }
    }

    #[test]
    fn poll_interval_phrase_reads_plainly() {
        // The Rachio floor. Rounding this into minutes would say "1 minute"
        // or "2 minutes" for a 60s wait, both worse than the real number.
        assert_eq!(poll_interval_phrase(60), "60 seconds");
        assert_eq!(poll_interval_phrase(90), "90 seconds");
        assert_eq!(poll_interval_phrase(119), "119 seconds");
        // The Rachio default, and the configurable band above it.
        assert_eq!(poll_interval_phrase(120), "2 minutes");
        assert_eq!(poll_interval_phrase(300), "5 minutes");
        assert_eq!(poll_interval_phrase(3600), "60 minutes");
        // Rounds to the nearest minute rather than truncating.
        assert_eq!(poll_interval_phrase(150), "3 minutes");
        // The minutes branch starts at 2, so it is never "1 minutes".
        assert!(!poll_interval_phrase(120).starts_with("1 "));
    }

    fn asked(run: bool, nth: u64) -> Asked {
        Asked {
            run,
            nth,
            confirm_within_s: None,
            via_controller: false,
        }
    }

    /// The zone a command was given for confirms it, whichever zone the page
    /// has gone on to, and a silent controller's ledger speaks for it.
    #[test]
    fn a_command_is_confirmed_by_its_own_zone() {
        let start = asked(true, 1);
        let mut snap = yard(
            ZoneState {
                slug: "front".into(),
                running: true,
                running_known: true,
                ..Default::default()
            },
            None,
        );
        assert!(!start.confirmed_by(&snap, "back"));
        snap.zones.push(ZoneState {
            slug: "back".into(),
            running_known: true,
            ..Default::default()
        });
        assert!(!start.confirmed_by(&snap, "back"));
        snap.zones[1].running = true;
        assert!(start.confirmed_by(&snap, "back"));
        snap.zones[1].running = false;
        snap.zones[1].running_known = false;
        snap.zones[1].ledger_running = true;
        assert!(start.confirmed_by(&snap, "back"));
    }

    /// An answer or a deadline takes back its own request and nothing else.
    #[test]
    fn a_request_is_taken_back_by_its_own_number() {
        let mut waiting = Waiting::from([("back".into(), asked(true, 1))]);
        waiting.insert("front".into(), asked(true, 2));
        assert_eq!(take(&mut waiting, "front", 2), Some(asked(true, 2)));
        assert_eq!(waiting.get("back"), Some(&asked(true, 1)));
        // The same zone again, before the first request ended.
        waiting.insert("back".into(), asked(false, 3));
        assert_eq!(take(&mut waiting, "back", 1), None);
        assert_eq!(waiting.get("back"), Some(&asked(false, 3)));
        assert_eq!(take(&mut waiting, "side", 3), None);
    }

    #[test]
    fn a_zone_starts_from_ten_minutes_or_from_its_longest_run() {
        let zone = |max_duration_seconds| ZoneState {
            math: Some(ZoneMath {
                max_duration_seconds,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(usual_minutes(&ZoneState::default()), 10.0);
        assert_eq!(usual_minutes(&zone(3600)), 10.0);
        assert_eq!(usual_minutes(&zone(240)), 4.0);
    }
}
