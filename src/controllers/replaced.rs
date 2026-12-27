//! The controllers a save has taken out of use.
//!
//! A morning or a Quick Run picks its controllers before the first valve opens
//! and keeps them. One that was replaced since has no connection any more, or
//! one to the wrong place, so no run may go to it. The registry fills this and
//! the dispatcher asks it.

use std::sync::{Arc, Mutex, MutexGuard, Weak};

use crate::ports::irrigation_controller::IrrigationController;

/// What a person reads whose run met the change.
pub const REPLACED_REASON: &str =
    "The settings of this controller have just changed, so nothing was opened. Start the run again.";

type Gone = Weak<dyn IrrigationController>;

#[derive(Clone, Default)]
pub struct Replaced(Arc<Mutex<Vec<Gone>>>);

impl Replaced {
    /// The ones somebody still holds.
    fn held(&self) -> MutexGuard<'_, Vec<Gone>> {
        let mut gone = self.0.lock().unwrap_or_else(|e| e.into_inner());
        gone.retain(|c| c.strong_count() > 0);
        gone
    }

    pub fn add(&self, old: &Arc<dyn IrrigationController>) {
        self.held().push(Arc::downgrade(old));
    }

    /// The very object, not its id: what took its place has the same one.
    pub fn contains(&self, controller: &Arc<dyn IrrigationController>) -> bool {
        let at = Arc::as_ptr(controller).cast::<()>();
        self.held().iter().any(|c| c.as_ptr().cast::<()>() == at)
    }
}
