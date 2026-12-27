//! The sprinkler controllers that run, and what a save changes about them.
//!
//! A controller is taken out of use only while nothing can be open on it: no
//! shutoff deadline is armed there, it owes no stop, no zone of it reads as
//! running, and it has confirmed one more stop of all its valves. From the save
//! until then no run starts anywhere, and a stop still reaches the controller
//! that is in use. The one that takes its place is closed first, like every
//! controller after a start. A controller nobody changed keeps its connection
//! and what it knows.
//!
//! A controller that does not answer anymore cannot confirm that stop, perhaps
//! because its address is what was corrected. Then a restart is offered: it
//! builds the controller from the saved settings, and the deadline that is
//! still in the books has the valves closed there.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use arc_swap::ArcSwap;
use tokio::sync::watch;
use tokio::time::timeout;

use super::build_controllers;
use super::wiring::{self, Fingerprint};
use crate::config::schema::Config;
use crate::controllers::dispatch::Dispatcher;
use crate::controllers::reaper::{next_owed_pause, SHUTOFF_TAKES_S};
use crate::controllers::registry::{ControllerRegistry, BOOT_STOP_BOUND};
use crate::controllers::restart::Waiting;
use crate::persistence::{ActiveRun, ActiveRunsStore, RunsStore};
use crate::ports::irrigation_controller::IrrigationController;
use crate::tasks::{Heartbeat, Tasks, ESPHOME_CONTROLLER, MQTT_CONTROLLER};
use crate::zones::ZoneIdent;

/// How long the answer to a save waits for the change. It goes on after that.
const SAVE_WAIT: Duration = Duration::from_secs(5);

/// How often the deadlines are read while a zone waters.
const LOOK_AGAIN_S: i64 = 10;

/// The zones the live view shows and the morning waters.
pub type LiveZones = Arc<ArcSwap<Vec<ZoneIdent>>>;

pub struct ControllerParts {
    pub tasks: Tasks,
    pub registry: ControllerRegistry,
    pub zones: LiveZones,
    pub runs: RunsStore,
    /// The store that knows the owed stops, not another one on its database.
    pub active_runs: ActiveRunsStore,
}

#[derive(Clone)]
pub struct ControllerRunner(Arc<Inner>);

struct Inner {
    parts: ControllerParts,
    state: Mutex<State>,
    /// Counts the saves.
    saves: watch::Sender<u64>,
    /// The last save that was looked at.
    answered: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    /// What the controllers in use were built from.
    wired: BTreeMap<String, Fingerprint>,
    /// The tasks that keep their connections.
    links: BTreeMap<String, Vec<String>>,
    /// The settings that were stored last.
    wanted: Option<Arc<Config>>,
    /// New controllers are in use, and their valves are being closed.
    closing: bool,
}

/// Why a change is not in use yet.
struct Wait {
    why: Waiting,
    again_s: i64,
}

/// LocalSky goes on by itself.
fn waits(text: String) -> Waiting {
    Waiting {
        text,
        holds_watering: true,
        needs_restart: false,
    }
}

fn changing_over() -> Waiting {
    waits(
        "LocalSky is changing over to the saved controllers and zones. Nothing starts to water until that is done."
            .into(),
    )
}

/// A controller that is gone for good never confirms a stop, so a restart is
/// the way out.
fn unconfirmed(id: &str) -> Waiting {
    Waiting {
        needs_restart: true,
        ..waits(format!(
            "The controller \"{id}\" has not confirmed that all its valves are closed, so its saved settings are not in use yet. LocalSky goes on asking."
        ))
    }
}

fn now_epoch() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The zones of `cfg`, as everything that waters or shows them reads them.
pub fn live_zones(cfg: &Config) -> Vec<ZoneIdent> {
    let zones = cfg.zones.iter();
    crate::zones::from_pairs(zones.map(|(slug, z)| (slug.as_str(), z.display_name.as_str())))
}

impl ControllerRunner {
    /// Put the controllers of `cfg` to use. The caller closes their valves
    /// before anything may run.
    pub fn start(parts: ControllerParts, cfg: &Config) -> Self {
        let inner = Inner {
            parts,
            state: Mutex::default(),
            saves: watch::Sender::new(0),
            answered: watch::Sender::new(0),
        };
        let wired = wiring::wired_controllers(cfg);
        let built = wired.keys().flat_map(|id| inner.build(cfg, id)).collect();
        inner.parts.registry.set(built);
        inner.parts.zones.store(Arc::new(live_zones(cfg)));
        inner.state().wired = wired;
        Self(Arc::new(inner))
    }

    /// Change over after each save, as soon as nothing waters.
    pub fn follow_saves(&self) {
        let tasks = &self.0.parts.tasks;
        tasks.supervise_events("controller_changes", self.clone(), |beat, own| async move {
            own.0.follow(beat).await;
        });
    }

    /// Take note of what was stored, and hold watering if it changes a
    /// controller. The caller holds the command barrier alone.
    pub(super) fn saved(&self, cfg: &Config) {
        let inner = &self.0;
        let waiting = {
            let mut state = inner.state();
            state.wanted = Some(Arc::new(cfg.clone()));
            let same = state.wired == wiring::wired_controllers(cfg);
            if same {
                // A new name, or a zone that no controller waters.
                inner.parts.zones.store(Arc::new(live_zones(cfg)));
            }
            (!same || state.closing).then(changing_over)
        };
        let hold = inner.parts.registry.restart_hold();
        hold.set_controllers(waiting, now_epoch());
        inner.saves.send_modify(|saves| *saves += 1);
    }

    /// Wait until the last save is in use or it is known what it waits for, and
    /// not longer than a person waits for a page.
    pub(super) async fn settled(&self) {
        let save = *self.0.saves.borrow();
        let mut answered = self.0.answered.subscribe();
        let _ = timeout(SAVE_WAIT, answered.wait_for(|last| *last >= save)).await;
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn follow(&self, beat: Heartbeat) {
        let mut saves = self.saves.subscribe();
        let mut pause_s = 0;
        loop {
            let save = *saves.borrow_and_update();
            let again_s = beat.while_waiting(self.round(pause_s)).await;
            self.answered.send_replace(save);
            let later = async {
                match again_s {
                    Some(s) => tokio::time::sleep(Duration::from_secs(s.max(1) as u64)).await,
                    None => std::future::pending().await,
                }
            };
            let next = async {
                tokio::select! {
                    _ = saves.changed() => 0,
                    () = later => again_s.unwrap_or(0),
                }
            };
            pause_s = beat.while_waiting(next).await;
        }
    }

    /// Bring what runs closer to what is stored. Returns when to look again.
    async fn round(&self, pause_s: i64) -> Option<i64> {
        let wanted = self.state().wanted.clone()?;
        let answer = self.change(&wanted, pause_s).await;

        let order = self.parts.registry.zone_locks().command_order();
        let _alone = order.write().await;
        let done = {
            let mut state = self.state();
            state.closing = false;
            let latest = state.wanted.as_deref().map(wiring::wired_controllers);
            latest.is_none_or(|latest| latest == state.wired)
        };
        let hold = self.parts.registry.restart_hold();
        if done {
            hold.set_controllers(None, now_epoch());
            return None;
        }
        let wait = answer.err().unwrap_or_else(|| Wait {
            why: changing_over(),
            again_s: LOOK_AGAIN_S,
        });
        hold.set_controllers(Some(wait.why), now_epoch());
        Some(wait.again_s)
    }

    async fn change(&self, cfg: &Arc<Config>, pause_s: i64) -> Result<(), Wait> {
        let new = wiring::wired_controllers(cfg);
        let old = self.state().wired.clone();
        let differ = |a: &BTreeMap<String, Fingerprint>, b: &BTreeMap<String, Fingerprint>| {
            let changed = a.iter().filter(|(id, of)| b.get(*id) != Some(*of));
            changed.map(|(id, _)| id.clone()).collect::<Vec<String>>()
        };
        let (gone, fresh) = (differ(&old, &new), differ(&new, &old));
        if gone.is_empty() && fresh.is_empty() {
            return Ok(());
        }
        for id in &gone {
            if !self.close(id, cfg, pause_s).await? {
                return Ok(());
            }
        }
        let Some(next) = self.swap(cfg, &gone, &fresh, new).await? else {
            return Ok(());
        };
        tracing::info!(out = ?gone, new = ?fresh, "saved controller settings are in use");
        // Each owes a stop since the swap. The reaper asks one that stays
        // silent, and so does the first run on it.
        let silent = next.reconcile_stop_all().await;
        for id in next.ids() {
            if silent.iter().all(|(silent, _)| *silent != id) {
                self.parts.active_runs.stop_confirmed(&id);
            }
        }
        Ok(())
    }

    /// Nothing LocalSky opened there may still be open.
    async fn idle(&self, id: &str) -> Result<(), Wait> {
        let ledger = &self.parts.active_runs;
        let wait = |why| Wait {
            why,
            again_s: LOOK_AGAIN_S,
        };
        let armed = ledger.armed().await.map_err(|error| {
            tracing::warn!(%error, "the shutoff deadlines could not be read; the controller stays in use");
            wait(unconfirmed(id))
        })?;
        let mut its = armed;
        its.retain(|run| run.controller_id == id);
        // Past its deadline a run is over, and the reaper closes the valve. That
        // takes a moment. When it has failed, or takes longer than it can, the
        // valve may stay open for as long as this controller is in use.
        let late = now_epoch() - SHUTOFF_TAKES_S;
        let not_closed = |run: &ActiveRun| ledger.has_failed(run) || run.off_deadline_epoch < late;
        if its.iter().any(not_closed) {
            return Err(wait(unconfirmed(id)));
        }
        if !its.is_empty() {
            let zones: Vec<String> = its.into_iter().map(|run| run.zone_slug).collect();
            return Err(wait(self.watering(id, &zones)));
        }
        if ledger.owed_stops().iter().any(|o| o.controller_id == id) {
            return Err(wait(unconfirmed(id)));
        }
        Ok(())
    }

    /// Whether these settings are still the last that were stored.
    fn is_wanted(&self, cfg: &Arc<Config>) -> bool {
        let wanted = self.state().wanted.clone();
        wanted.is_some_and(|wanted| Arc::ptr_eq(&wanted, cfg))
    }

    /// Have the controller confirm that every valve is closed. A zone that
    /// somebody started at the device itself is left to finish. `false`: the
    /// settings were saved again meanwhile, and it was not asked.
    async fn close(&self, id: &str, cfg: &Arc<Config>, pause_s: i64) -> Result<bool, Wait> {
        // One that could not be set up never opened anything.
        let Some(controller) = self.parts.registry.get(id) else {
            return Ok(true);
        };
        self.idle(id).await?;
        let wait = |why| Wait {
            why,
            again_s: next_owed_pause(pause_s, controller.status_poll_interval_s()),
        };
        match timeout(BOOT_STOP_BOUND, controller.status_fresh()).await {
            // A controller that cannot be reached may still give its last known
            // state. That is no answer about the valves now.
            Ok(Ok(status)) if status.reachable => {
                let open = status.zone_states.iter();
                let open = open.filter(|z| z.running_known && z.running);
                let open: Vec<String> = open.map(|z| z.slug.clone()).collect();
                if !open.is_empty() {
                    return Err(wait(self.watering(id, &open)));
                }
            }
            _ => {}
        }
        let locks = self.parts.registry.zone_locks();
        let order = locks.controller_order(id);
        let (runs, active_runs) = (&self.parts.runs, &self.parts.active_runs);
        let books = Dispatcher::new(locks, Some(runs), Some(active_runs));
        let stop = async {
            let _alone = order.write().await;
            // Saved again, or taken back, while it was asked: watering may go on
            // since, and this stop would end a run that nobody wants to end. As
            // long as these are the settings nothing starts, and a run that
            // starts from now on waits for this stop first.
            if !self.is_wanted(cfg) {
                return Ok(false);
            }
            let stopped = books.stop_controller_locked(id, &controller, now_epoch());
            stopped.await.map(|()| true)
        };
        match timeout(BOOT_STOP_BOUND, stop).await {
            Ok(Ok(asked)) => Ok(asked),
            _ => Err(wait(unconfirmed(id))),
        }
    }

    /// Put the new ones in the place of the old ones. `None`: the settings were
    /// saved again meanwhile, so these are not the ones to use.
    async fn swap(
        &self,
        cfg: &Arc<Config>,
        gone: &[String],
        fresh: &[String],
        wired: BTreeMap<String, Fingerprint>,
    ) -> Result<Option<ControllerRegistry>, Wait> {
        let parts = &self.parts;
        let locks = parts.registry.zone_locks();
        let order = locks.command_order();
        let _alone = order.write().await;
        if !self.is_wanted(cfg) {
            return Ok(None);
        }
        // No stop is under way to one that goes, and the reaper is not at it.
        let mut quiet = Vec::new();
        for id in gone {
            quiet.push(locks.controller_order(id).write_owned().await);
        }
        // The watering hold was on since the stop was confirmed, unless
        // settings were saved back and forth meanwhile.
        for id in gone {
            self.idle(id).await?;
        }
        // The old connection ends before the new one begins: a broker takes two
        // with one name for a single client and throws out one or the other.
        for id in gone {
            let links = self.state().links.remove(id).unwrap_or_default();
            for link in links {
                parts.tasks.stop(&link).await;
            }
        }
        let next = ControllerRegistry::new();
        next.set(fresh.iter().flat_map(|id| self.build(cfg, id)).collect());
        for id in next.ids() {
            parts.active_runs.owe_stop(&id, now_epoch());
        }
        let default = crate::controllers::default_entry(cfg).map(|e| e.id.as_str());
        parts.registry.replace(gone, next.all(), default);
        parts.zones.store(Arc::new(live_zones(cfg)));
        let mut state = self.state();
        state.wired = wired;
        state.closing = true;
        Ok(Some(next))
    }

    /// One controller, and the tasks its connection runs in.
    fn build(&self, cfg: &Config, id: &str) -> Vec<(Arc<dyn IrrigationController>, bool)> {
        let mut one = cfg.clone();
        one.controllers.retain(|entry| entry.id == id);
        let before = self.links();
        let built = build_controllers(&one, Some(self.parts.runs.clone()), &self.parts.tasks);
        let own = self.links().difference(&before).cloned().collect();
        self.state().links.insert(id.to_string(), own);
        built
    }

    fn links(&self) -> BTreeSet<String> {
        let names = self.parts.tasks.report().into_iter().map(|task| task.name);
        let of_controllers = |name: &String| {
            [MQTT_CONTROLLER, ESPHOME_CONTROLLER]
                .iter()
                .any(|kind| name.starts_with(kind))
        };
        names.filter(of_controllers).collect()
    }

    fn watering(&self, id: &str, slugs: &[String]) -> Waiting {
        let zones = self.parts.zones.load();
        let name = |slug: &String| {
            let zone = zones.iter().find(|z| z.slug == *slug);
            zone.map_or(slug.clone(), |z| z.display_name.clone())
        };
        let names: Vec<String> = slugs.iter().map(name).collect();
        waits(format!(
            "The saved settings for the controller \"{id}\" are used as soon as this watering is over: {}. Nothing else starts to water until then.",
            names.join(", ")
        ))
    }
}

#[cfg(test)]
#[path = "controller_runner_tests.rs"]
mod tests;
