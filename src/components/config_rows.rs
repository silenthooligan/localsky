//! Rows of a list that is kept in the configuration: watering rules,
//! restrictions, manual schedules. A deleted row goes at once and can come
//! back for as long as its notice is there, on whichever page the user is.

use crate::components::ui::{use_toast, with_move, Move, ToastHub};
use leptos::prelude::*;
use serde_json::Value;

/// Counts the rows that came back through the server. A list on screen loads
/// again then. The app shell provides it, like the notices.
#[derive(Clone, Copy)]
pub struct CameBack(RwSignal<u32>);

impl Default for CameBack {
    fn default() -> Self {
        Self::new()
    }
}

impl CameBack {
    pub fn new() -> Self {
        Self(RwSignal::new(0))
    }

    /// The count, read inside the effect that loads a list.
    pub fn count(self) -> u32 {
        self.0.get()
    }
}

pub fn use_came_back() -> CameBack {
    use_context::<CameBack>().expect("CameBack not provided at shell level")
}

/// A row that was taken out of its list, with the place it had.
#[derive(Clone, Debug, PartialEq)]
pub struct DeletedRow {
    /// JSON pointer to the list, such as `/engine/watering_restrictions`.
    list: &'static str,
    index: usize,
    row: Value,
}

impl DeletedRow {
    pub fn new(list: &'static str, index: usize, row: Value) -> Self {
        Self { list, index, row }
    }

    /// Take the row with this id out of its list.
    pub fn take(cfg: &mut Value, list: &'static str, id: &str) -> Option<Self> {
        let rows = cfg.pointer_mut(list)?.as_array_mut()?;
        let index = rows
            .iter()
            .position(|r| r.get("id").and_then(Value::as_str) == Some(id))?;
        Some(Self::new(list, index, rows.remove(index)))
    }

    /// Put it back into the configuration, making the list when it is not
    /// there any more.
    pub fn put_back(&self, cfg: &mut Value) {
        if let Some(rows) = rows_of(cfg, self.list) {
            self.insert_into(rows);
        }
    }

    /// Put it back where it was, or at the end when the list got shorter. A
    /// row that is already there again (restored from another device) stays
    /// one.
    pub fn insert_into(&self, rows: &mut Vec<Value>) {
        let same = |r: &Value| r.get("id").is_some() && r.get("id") == self.row.get("id");
        if !rows.iter().any(same) {
            rows.insert(self.index.min(rows.len()), self.row.clone());
        }
    }

    /// What its page calls the row: its name, else its id.
    pub fn name(&self) -> &str {
        row_name(&self.row)
    }

    /// Put it back through the server, on the configuration as it is now, and
    /// say so. No page has to be open for this; a list that is open loads
    /// again.
    #[cfg(feature = "hydrate")]
    pub async fn bring_back(self, toast: ToastHub, came_back: CameBack) {
        use crate::components::config_client::{get_config, put_config};
        let saved = async {
            let mut cfg = get_config().await?;
            self.put_back(&mut cfg);
            put_config(&cfg).await
        };
        match saved.await {
            Ok(outcome) => {
                came_back.0.update(|n| *n += 1);
                toast.success(outcome.confirmation(&format!("{} is back.", self.name())));
            }
            Err(e) => toast.error(e),
        }
    }
}

fn rows_of<'a>(cfg: &'a mut Value, list: &str) -> Option<&'a mut Vec<Value>> {
    let (parent, key) = list.rsplit_once('/')?;
    cfg.pointer_mut(parent)?
        .as_object_mut()?
        .entry(key)
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
}

/// What a page calls a row: its name, else its id.
pub fn row_name(row: &Value) -> &str {
    ["name", "id"]
        .iter()
        .filter_map(|key| row.get(*key).and_then(Value::as_str))
        .find(|s| !s.is_empty())
        .unwrap_or("Row")
}

/// Names written before the encoding was fixed carry long dashes, whole or
/// broken into Latin-1. Each becomes a plain hyphen. A clean name stays as it
/// is.
pub fn sanitize_name(raw: &str) -> String {
    raw.replace(['\u{2014}', '\u{2013}'], "-")
        .replace("\u{00e2}\u{0080}\u{0094}", "-")
        .replace("\u{00e2}\u{0080}\u{0093}", "-")
}

/// A settings list where every change is saved on its own. The page draws
/// from `config`; a form edits that copy and calls [`ConfigRows::save`].
#[derive(Clone, Copy)]
pub struct ConfigRows {
    pub config: RwSignal<Value>,
    pub result_msg: RwSignal<String>,
    pub result_ok: RwSignal<bool>,
    /// A request is out. The row buttons wait for its answer.
    pub busy: RwSignal<bool>,
    /// A change came while a request was out, so one more save follows it.
    again: RwSignal<bool>,
    /// What the page adds to the document on its way out.
    finish: Option<Callback<Value, Value>>,
    toast: ToastHub,
    came_back: CameBack,
}

// Everything past a wait can outlive the page: a read there is a `try_`, and
// a write to a signal that is gone does nothing.
impl ConfigRows {
    pub fn new(finish: Option<Callback<Value, Value>>) -> Self {
        Self {
            config: RwSignal::new(Value::Null),
            result_msg: RwSignal::new(String::new()),
            result_ok: RwSignal::new(false),
            busy: RwSignal::new(false),
            again: RwSignal::new(false),
            finish,
            toast: use_toast(),
            came_back: use_came_back(),
        }
    }

    /// Load the list now, and again when a row came back. `loaded` sees every
    /// configuration before the page draws it.
    pub fn load(self, loaded: impl Fn(&Value) + Copy + 'static) {
        #[cfg(feature = "hydrate")]
        Effect::new(move |before: Option<u32>| {
            let count = self.came_back.count();
            self.busy.set(true);
            leptos::task::spawn_local(async move {
                match crate::components::config_client::get_config().await {
                    Ok(_) if self.gone() => return,
                    Ok(cfg) => {
                        loaded(&cfg);
                        if before.is_some() {
                            self.show(cfg);
                        } else {
                            self.config.set(cfg);
                        }
                    }
                    Err(e) => self.refused(e),
                }
                self.finished();
            });
            count
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = loaded;
    }

    /// Save what the page holds now.
    pub fn save(self) {
        if self.busy.get_untracked() {
            self.again.set(true);
        } else if self.config.with_untracked(Value::is_null) {
            self.refused("The settings are not loaded. Reload the page.".into());
        } else {
            self.send(self.config.get_untracked(), None);
        }
    }

    /// Delete a row at once and offer to put it back. A refused save puts it
    /// back by itself.
    pub fn delete(self, list: &'static str, id: &str) {
        if self.busy.get_untracked() {
            return;
        }
        let mut cfg = self.config.get_untracked();
        if let Some(row) = DeletedRow::take(&mut cfg, list, id) {
            self.show(cfg.clone());
            self.send(cfg, Some(row));
        }
    }

    fn show(self, cfg: Value) {
        with_move(Move::Rows, move || self.config.set(cfg));
    }

    fn send(self, cfg: Value, deleted: Option<DeletedRow>) {
        let cfg = match self.finish {
            Some(finish) => finish.run(cfg),
            None => cfg,
        };
        self.result_msg.set(String::new());
        #[cfg(feature = "hydrate")]
        {
            self.busy.set(true);
            leptos::task::spawn_local(async move {
                match crate::components::config_client::put_config(&cfg).await {
                    Ok(outcome) => match deleted {
                        Some(row) => {
                            let said = format!("{} deleted.", row.name());
                            self.toast
                                .undo(outcome.confirmation(&said), move || self.undo(row.clone()));
                        }
                        None => self.toast.success(crate::voice::SAVED_LIVE),
                    },
                    Err(e) => {
                        if let Some((row, mut cfg)) = deleted.zip(self.config.try_get_untracked()) {
                            row.put_back(&mut cfg);
                            self.show(cfg);
                        }
                        self.refused(e);
                    }
                }
                self.finished();
            });
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = (cfg, deleted, self.toast, self.came_back);
    }

    fn refused(self, why: String) {
        self.result_ok.set(false);
        self.result_msg.set(why);
    }
}

#[cfg(feature = "hydrate")]
impl ConfigRows {
    fn gone(self) -> bool {
        self.busy.try_get_untracked().is_none()
    }

    fn undo(self, row: DeletedRow) {
        self.busy.set(true);
        leptos::task::spawn_local(async move {
            row.bring_back(self.toast, self.came_back).await;
            self.finished();
        });
    }

    fn finished(self) {
        self.busy.set(false);
        if self.again.try_get_untracked() == Some(true) {
            self.again.set(false);
            self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LIST: &str = "/engine/watering_restrictions";

    fn config() -> Value {
        json!({
            "engine": { "watering_restrictions": [
                { "id": "a", "name": "First" }, { "id": "b" }, { "id": "c", "name": "" }
            ] },
            "manual_schedules": [{ "id": "b", "zone_slug": "lawn" }]
        })
    }

    #[test]
    fn a_deleted_row_comes_back_whole_and_in_its_place() {
        for (list, id) in [
            (LIST, "a"),
            (LIST, "b"),
            (LIST, "c"),
            ("/manual_schedules", "b"),
        ] {
            let mut cfg = config();
            let row = DeletedRow::take(&mut cfg, list, id).expect("the row is there");
            assert_ne!(cfg, config());
            row.put_back(&mut cfg);
            assert_eq!(cfg, config(), "{list} {id}");
        }
        assert_eq!(DeletedRow::take(&mut config(), LIST, "gone"), None);
    }

    /// The configuration can be another one by the time Undo is pressed.
    #[test]
    fn a_row_comes_back_once_into_a_list_that_changed() {
        let row = DeletedRow::take(&mut config(), LIST, "c").unwrap();
        for (now, want) in [
            (json!({ "engine": {} }), vec!["c"]),
            (
                json!({ "engine": { "watering_restrictions": [{ "id": "z" }] } }),
                vec!["z", "c"],
            ),
            (config(), vec!["a", "b", "c"]),
        ] {
            let mut cfg = now;
            row.put_back(&mut cfg);
            let ids: Vec<_> = cfg
                .pointer(LIST)
                .and_then(Value::as_array)
                .unwrap()
                .iter()
                .map(|r| r["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, want);
        }
    }

    #[test]
    fn a_row_is_called_by_its_name_else_its_id() {
        for (id, name) in [("a", "First"), ("b", "b"), ("c", "c")] {
            let row = DeletedRow::take(&mut config(), LIST, id).unwrap();
            assert_eq!(row.name(), name);
        }
        assert_eq!(row_name(&json!({})), "Row");
    }
}
