//! Rows of a list that is kept in the configuration: watering rules,
//! restrictions, manual schedules, sources, zones and soil probes. A deleted row
//! goes at once and can come back for as long as its notice is there, on
//! whichever page the user is.

use crate::components::config_client::rebased;
use crate::components::settings_ui::SettingsResult;
use crate::components::ui::{use_toast, with_move, Button, Move, ToastHub};
use crate::config::put_back::{take_out, Removable};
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
        let saved = crate::components::config_client::change(|cfg| {
            self.put_back(cfg);
            Ok(())
        });
        match saved.await {
            Ok((_, outcome)) => {
                came_back.0.update(|n| *n += 1);
                toast.success(outcome.confirmation(&format!("{} is back.", self.name())));
            }
            Err(e) => toast.error(e),
        }
    }
}

/// The restart message of a page.
#[derive(Clone, Copy)]
pub struct RestartNote {
    pub reasons: RwSignal<Vec<String>>,
    pub dismissed: RwSignal<bool>,
}

impl RestartNote {
    /// Show what the last save left waiting for a restart.
    pub fn show(self, reasons: Vec<String>) {
        self.dismissed.set(false);
        self.reasons.set(reasons);
    }
}

/// A source, a zone or a soil probe that a page removes. A password never came to
/// the browser and other settings point to the thing, so the server puts it
/// back, from the configuration it kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Removed {
    pub kind: Removable,
    pub id: String,
    /// What the page calls it.
    pub name: String,
}

impl Removed {
    /// Take it out of the configuration a page holds.
    pub fn take_out(&self, cfg: &mut Value) {
        take_out(cfg, self.kind, &self.id);
    }

    /// Save the configuration without it, say so and offer to put it back.
    /// The answer is what was saved. When the save is refused, the page brings
    /// its row back.
    #[cfg(feature = "hydrate")]
    pub async fn save(
        self,
        note: RestartNote,
        toast: ToastHub,
        came_back: CameBack,
    ) -> Result<Value, String> {
        let (cfg, outcome) = crate::components::config_client::change(|cfg| {
            self.take_out(cfg);
            Ok(())
        })
        .await?;
        let said = outcome.confirmation(&format!("{} removed.", self.name));
        note.show(outcome.restart_reasons);
        self.offer_undo(said, Some(note), toast, came_back);
        Ok(cfg)
    }

    /// The same for a soil probe. The server frees its zone and hides it at
    /// once, and deletes its readings when Undo is over.
    #[cfg(feature = "hydrate")]
    pub async fn remove_probe(self, toast: ToastHub, came_back: CameBack) -> Result<(), String> {
        let gateway = crate::components::config_client::remove_soil_probe(&self.id).await?;
        let said = format!("{} removed. {gateway}", self.name);
        self.offer_undo(said.trim_end().to_string(), None, toast, came_back);
        Ok(())
    }

    #[cfg(feature = "hydrate")]
    fn offer_undo(
        self,
        said: String,
        note: Option<RestartNote>,
        toast: ToastHub,
        came_back: CameBack,
    ) {
        toast.undo(said, move || {
            leptos::task::spawn_local(self.clone().bring_back(note, toast, came_back));
        });
    }

    #[cfg(feature = "hydrate")]
    async fn bring_back(self, note: Option<RestartNote>, toast: ToastHub, came_back: CameBack) {
        match crate::components::config_client::put_back(self.kind, &self.id).await {
            Ok(outcome) => {
                came_back.0.update(|n| *n += 1);
                toast.success(outcome.confirmation(&format!("{} is back.", self.name)));
                if let Some(note) = note {
                    note.show(outcome.restart_reasons);
                }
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

/// An id for a new row, made from its name. A name that gives the id of another
/// row gets a number, so an added row never takes the place of one that is
/// there. `list` is the path of the rows in the configuration.
pub fn new_row_id(cfg: &Value, list: &str, name: &str, fallback: &str) -> String {
    let base = match crate::text::slugify(name) {
        base if base.is_empty() => fallback.to_string(),
        base => base,
    };
    let taken = |id: &str| {
        cfg.pointer(list)
            .and_then(Value::as_array)
            .is_some_and(|rows| {
                rows.iter()
                    .any(|row| row.get("id").and_then(Value::as_str) == Some(id))
            })
    };
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|id| !taken(id))
        .unwrap_or(base)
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
    /// The settings the page's copy was made from.
    base: RwSignal<Value>,
    /// Somebody else changed what was changed here: the settings as they were
    /// then, and the same with what was entered here.
    mine: RwSignal<Option<(Value, Value)>>,
    /// What the page adds to the document on its way out.
    finish: Option<Callback<Value, Value>>,
    /// What the page takes from a document before it draws it.
    loaded: RwSignal<Option<Callback<Value>>>,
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
            base: RwSignal::new(Value::Null),
            mine: RwSignal::new(None),
            finish,
            loaded: RwSignal::new(None),
            toast: use_toast(),
            came_back: use_came_back(),
        }
    }

    /// Load the list now, and again when a row came back. `loaded` sees every
    /// configuration before the page draws it.
    pub fn load(self, loaded: impl Fn(&Value) + Send + Sync + 'static) {
        self.loaded
            .set(Some(Callback::new(move |cfg| loaded(&cfg))));
        #[cfg(feature = "hydrate")]
        Effect::new(move |before: Option<u32>| {
            let count = self.came_back.count();
            self.busy.set(true);
            leptos::task::spawn_local(async move {
                match crate::components::config_client::get_config().await {
                    Ok(_) if self.gone() => return,
                    // Something was changed here meanwhile. It is saved next,
                    // into these settings, and that answer shows both.
                    Ok(_) if before.is_some() && self.again.get_untracked() => {}
                    Ok(cfg) => {
                        self.read(&cfg);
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
    }

    /// The page goes on from this copy of the settings.
    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    fn read(self, cfg: &Value) {
        self.base.set(cfg.clone());
        self.tell(cfg);
    }

    fn tell(self, cfg: &Value) {
        if let Some(Some(loaded)) = self.loaded.try_get_untracked() {
            loaded.run(cfg.clone());
        }
    }

    /// The document as a save sends it.
    fn finished_off(self, cfg: Value) -> Value {
        match self.finish {
            Some(finish) => finish.run(cfg),
            None => cfg,
        }
    }

    /// What the last save answered, under the list. When somebody else changed
    /// the same thing, the list shows theirs, and what was entered here can
    /// still go in.
    pub fn result(self) -> impl IntoView {
        let save_mine = Callback::new(move |_| {
            let mine = self.mine.get_untracked();
            self.mine.set(None);
            let shown = self.config.get_untracked();
            let doc = mine.and_then(|(then, mine)| rebased(&then, &mine, &shown, true));
            if let Some(doc) = doc {
                self.tell(&doc);
                self.show(doc);
                self.save();
            }
        });
        let changed = move || self.mine.with(Option::is_some);
        view! {
            <SettingsResult result_msg=self.result_msg result_ok=self.result_ok/>
            // Always in the page, so a screen reader hears it when it fills.
            <p
                role="status"
                class:setup-result=changed
                class:setup-result--err=changed
                class:sr-only=move || !changed()
            >
                {move || changed().then(|| {
                    format!("{} The list shows the current ones.", crate::voice::CHANGED_ELSEWHERE)
                })}
            </p>
            {move || changed().then(|| view! {
                <div class="settings-actions">
                    <Button variant="secondary" disabled=self.busy on_click=save_mine>
                        "Save what I entered instead"
                    </Button>
                    <Button variant="ghost" on_click=Callback::new(move |_| self.mine.set(None))>
                        "Keep the current ones"
                    </Button>
                </div>
            })}
        }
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

    fn send(self, asked: Value, deleted: Option<DeletedRow>) {
        let cfg = self.finished_off(asked.clone());
        self.result_msg.set(String::new());
        #[cfg(feature = "hydrate")]
        {
            self.busy.set(true);
            let base = self.base.get_untracked();
            leptos::task::spawn_local(async move {
                use crate::components::config_client::{adopt, save_change};
                match save_change(&base, &cfg).await {
                    Ok((stored, outcome)) => {
                        let waits = self.again.try_get_untracked() == Some(true);
                        if !waits && adopt(self.config, &asked, stored.clone()) {
                            self.read(&stored);
                        } else {
                            // The next save is on its way, with what is newer,
                            // some of it in the page's own fields.
                            self.base.set(cfg);
                        }
                        match deleted {
                            Some(row) => {
                                let said = format!("{} deleted.", row.name());
                                self.toast.undo(outcome.confirmation(&said), move || {
                                    self.undo(row.clone())
                                });
                            }
                            None => self.toast.success(crate::voice::SAVED_LIVE),
                        }
                    }
                    Err(e) if e == crate::voice::CHANGED_ELSEWHERE => {
                        self.catch_up(&base, deleted).await;
                    }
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

    /// Somebody else changed what was changed here. The list shows the
    /// settings as they are now, and what was entered here is kept.
    async fn catch_up(self, base: &Value, deleted: Option<DeletedRow>) {
        let now = match crate::components::config_client::get_config().await {
            Ok(now) => now,
            Err(e) => return self.refused(e),
        };
        let Some(shown) = self.config.try_get_untracked() else {
            return;
        };
        let mut mine = self.finished_off(shown);
        if let Some(row) = &deleted {
            row.put_back(&mut mine);
            self.refused(format!(
                "{} The list shows the current ones. Delete {} again if it should go.",
                crate::voice::CHANGED_ELSEWHERE,
                row.name()
            ));
        }
        self.read(&now);
        match rebased(base, &mine, &now, false) {
            Some(joined) => {
                self.again
                    .set(deleted.is_none() || self.again.get_untracked());
                self.tell(&joined);
                self.show(joined);
            }
            None => {
                self.again.set(false);
                let mine = rebased(base, &mine, &now, true);
                self.mine.set(mine.map(|mine| (now.clone(), mine)));
                self.show(now);
            }
        }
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

/// The ids a list of the configuration has, without the one that is being
/// edited: a second entry of the same id would take the first one's place.
pub fn entry_ids(config: &serde_json::Value, list: &str, except: &str) -> Vec<String> {
    let entries = config.get(list).and_then(|v| v.as_array());
    entries
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("id")?.as_str())
        .filter(|id| *id != except)
        .map(str::to_string)
        .collect()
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
    fn a_new_row_gets_an_id_of_its_own() {
        let id = |name| new_row_id(&config(), LIST, name, "rule");
        assert_eq!(id("No midday watering"), "no_midday_watering");
        assert_eq!(id("A"), "a_2");
        assert_eq!(id("  "), "rule");
        // Another list may use the same id.
        let elsewhere = new_row_id(&config(), "/manual_schedules", "A", "schedule");
        assert_eq!(elsewhere, "a");
    }

    #[test]
    fn the_ids_of_a_list_leave_out_the_entry_that_is_open() {
        let config = json!({ "sources": [{ "id": "mqtt" }, { "id": "tempest" }, {}] });
        assert_eq!(entry_ids(&config, "sources", "mqtt"), ["tempest"]);
        assert_eq!(entry_ids(&config, "sources", ""), ["mqtt", "tempest"]);
        assert!(entry_ids(&config, "controllers", "").is_empty());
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
