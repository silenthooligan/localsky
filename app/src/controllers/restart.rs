//! What keeps watering shut while saved settings are not in use yet, and what
//! else waits for a restart. The registry, the path that applies a save and the
//! dispatcher share one hold.
//!
//! Its reasons are of three kinds. What is latched stays until this process
//! ends: a restore, a shutdown. What is waiting is the answer of the last save,
//! which compared the stored settings with the ones that run, so it is over when
//! the two agree again. The controllers have an answer of their own, because
//! they change over after the save, once nothing waters.

use std::sync::{Arc, Mutex, MutexGuard};

pub use crate::gates_catalog::RESTART_REQUIRED_REASON as WATERING_HOLD_REASON;
use crate::model::IrrigationSnapshot;

/// A saved change that does not run yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// What a person reads.
    pub text: String,
    /// It decides which valve opens, or when. Nothing opens until it runs.
    pub holds_watering: bool,
    /// Only a restart ends the wait for sure. Without it LocalSky goes on by
    /// itself, and nobody is asked for anything.
    pub needs_restart: bool,
}

#[derive(Default)]
struct Held {
    latched: Vec<String>,
    waiting: Vec<Waiting>,
    controllers: Option<Waiting>,
    /// When other controllers or zones were last put to use.
    wired_epoch: Option<i64>,
}

/// Why watering is held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Why {
    /// The words of the notice, one sentence or more.
    pub text: String,
    /// It ends for sure only with a restart.
    pub needs_restart: bool,
}

#[derive(Clone, Default)]
pub struct RestartHold {
    held: Arc<Mutex<Held>>,
}

impl RestartHold {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hold watering for as long as this process runs.
    pub fn latch(&self, reasons: impl IntoIterator<Item = String>) {
        let mut held = self.held();
        for reason in reasons {
            if !reason.is_empty() && !held.latched.contains(&reason) {
                held.latched.push(reason);
            }
        }
    }

    /// What the stored settings wait for, in place of what they waited for
    /// before. The caller holds the command barrier alone, so a run sees the
    /// settings and the hold that belongs to them.
    pub fn set_waiting(&self, waiting: Vec<Waiting>) {
        self.held().waiting = waiting;
    }

    /// What changed controllers or zones wait for. The caller holds the command
    /// barrier alone, for the same reason.
    pub fn set_controllers(&self, waiting: Option<Waiting>, now_epoch: i64) {
        let mut held = self.held();
        if held.controllers.is_some() && waiting.is_none() {
            held.wired_epoch = Some(now_epoch);
        }
        held.controllers = waiting;
    }

    /// Whether changed controllers or zones are not in use yet.
    pub fn controllers_wait(&self) -> bool {
        self.held().controllers.is_some()
    }

    /// Whether a valve may open by what this snapshot says: nothing is held
    /// now, nothing was when it was made, and it knows the zones and
    /// controllers that are in use. While something is held its verdict names
    /// the hold and no weather, so it says nothing about rain, wind or frost.
    pub fn lets_water(&self, snap: &IrrigationSnapshot, now_epoch: i64) -> bool {
        !snap.restart_required && self.is_over_for(snap.last_refresh_epoch, now_epoch)
    }

    /// Whether nothing is held, and a snapshot taken then knows the zones and
    /// controllers that are in use.
    fn is_over_for(&self, snapshot_epoch: i64, now_epoch: i64) -> bool {
        let mut held = self.held();
        // The clock was ahead then and has been set right since: the next
        // snapshot will do.
        held.wired_epoch = held.wired_epoch.map(|wired| wired.min(now_epoch));
        !held.watering() && held.wired_epoch.is_none_or(|wired| snapshot_epoch > wired)
    }

    /// Why watering is held. `None` when it is not.
    pub fn why(&self) -> Option<Why> {
        let held = self.held();
        let waiting = || held.all().filter(|w| w.holds_watering);
        let latched = held.latched.iter().map(String::as_str);
        let texts: Vec<&str> = latched.chain(waiting().map(|w| w.text.as_str())).collect();
        (!texts.is_empty()).then(|| Why {
            text: texts.join(" "),
            needs_restart: !held.latched.is_empty() || waiting().any(|w| w.needs_restart),
        })
    }

    /// The saved changes that LocalSky puts to use by itself.
    pub fn by_itself(&self) -> Vec<String> {
        let held = self.held();
        let waiting = held.all().filter(|w| !w.needs_restart);
        waiting.map(|w| w.text.clone()).collect()
    }

    /// Whether watering is held, and everything that waits for a restart,
    /// whether watering waits with it or not.
    pub fn state(&self) -> (bool, Vec<String>) {
        let held = self.held();
        (held.watering(), held.reasons())
    }

    pub fn reasons(&self) -> Vec<String> {
        self.held().reasons()
    }

    /// Whether watering is held. A stop always goes through.
    pub fn is_pending(&self) -> bool {
        self.held().watering()
    }
}

impl Held {
    fn all(&self) -> impl Iterator<Item = &Waiting> {
        self.waiting.iter().chain(&self.controllers)
    }

    fn watering(&self) -> bool {
        !self.latched.is_empty() || self.all().any(|w| w.holds_watering)
    }

    fn reasons(&self) -> Vec<String> {
        let mut out = self.latched.clone();
        for waiting in self.all().filter(|w| w.needs_restart) {
            if !out.contains(&waiting.text) {
                out.push(waiting.text.clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A snapshot counts when it was taken after the change. A clock that was
    /// ahead at the change and has been set right does not hold for longer.
    #[test]
    fn a_change_is_over_with_the_first_snapshot_after_it() {
        let hold = RestartHold::default();
        let change = Waiting {
            text: "A sprinkler controller was changed.".into(),
            holds_watering: true,
            needs_restart: false,
        };
        for wired in [1_000, 9_000] {
            hold.set_controllers(Some(change.clone()), 900);
            assert!(!hold.is_over_for(1_005, 1_005));
            hold.set_controllers(None, wired);
            assert!(!hold.is_over_for(1_000, 1_010));
            assert!(hold.is_over_for(1_020, 1_030));
        }
    }
}
