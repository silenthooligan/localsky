// The frame every settings page stands in, on its own route and in the shell's
// pane: the way back, the title with its help hint, one sentence, then the
// page's panels at one width with one gap between them. What a panel or a
// field needs to say goes there; how it works goes to the help hint.
//
// `FormDraft` is the other half: a page whose form saves keeps the shared
// SaveBar as its last child, and nothing else on the page saves it.

use leptos::prelude::*;
use leptos_meta::Title;
use serde_json::Value;

use crate::components::config_client::{rebased, SaveOutcome};
use crate::components::ui::{HelpHint, Icon, SaveBar};
use crate::voice::CHANGED_ELSEWHERE;

#[component]
pub fn SettingsPage(
    #[prop(into)] title: String,
    /// Help topic for the "?" beside the title.
    #[prop(into, optional)]
    help: String,
    /// What the page is for, in one sentence.
    #[prop(into)]
    intro: String,
    /// An editor with a title of its own fills the page, so this page's title
    /// and sentence step back.
    #[prop(into, optional)]
    editing: Signal<bool>,
    children: Children,
) -> impl IntoView {
    view! {
        <Title text=format!("{title} · Settings")/>
        <div class="settings-page">
            <header class="settings-page__header">
                <a class="settings-page__back" href="/settings">
                    <Icon name="chevron-left" size=16/>
                    "Settings"
                </a>
                {move || (!editing.get()).then(|| view! {
                    // The help mark stands beside the title, not in it: a
                    // title is read out whole.
                    <div class="settings-page__heading">
                        <h1 class="settings-page__title">{title.clone()}</h1>
                        {(!help.is_empty()).then(|| view! { <HelpHint topic=help.clone()/> })}
                    </div>
                    <p class="settings-page__subtitle">{intro.clone()}</p>
                })}
            </header>
            {children()}
        </div>
    }
}

/// A form that somebody else changed while it was open.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Current<T> {
    /// As the server has it now.
    pub stored: T,
    /// The same with what was typed here on top.
    pub with_mine: T,
    /// The form is one text, so `with_mine` holds nothing of the others.
    pub one_text: bool,
}

/// Why a form was not saved.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Refused<T> {
    pub why: String,
    /// Somebody else was faster: what the bar offers in place of Save.
    pub current: Option<Current<T>>,
}

impl<T> From<String> for Refused<T> {
    fn from(why: String) -> Self {
        Self { why, current: None }
    }
}

impl<T> From<Current<T>> for Refused<T> {
    fn from(current: Current<T>) -> Self {
        Self {
            why: format!("{CHANGED_ELSEWHERE} What you typed is still here."),
            current: Some(current),
        }
    }
}

/// What a save of a form makes of the settings as they are.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
#[derive(Debug, PartialEq)]
enum Edit<T> {
    /// Save this. `joined`: it holds what somebody else changed in the form.
    Save { doc: Value, joined: bool },
    /// Somebody else changed the very same thing.
    Overlap(Current<T>),
}

/// The step from one state of a form to another, made in these settings.
/// `None` when they hold something else at that place, unless `mine_wins`.
fn step<T: Clone>(
    doc: &Value,
    (from, to): (&T, &T),
    write: &impl Fn(&mut Value, T) -> Result<(), String>,
    mine_wins: bool,
) -> Result<Option<Value>, String> {
    let with = |form: &T| {
        let mut doc = doc.clone();
        write(&mut doc, form.clone()).map(|()| doc)
    };
    Ok(rebased(&with(from)?, &with(to)?, doc, mine_wins))
}

/// Puts every field of a form into the settings, whatever is in the others.
///
/// For a form whose settings leave out what is not complete, such as a channel
/// without its address: the fields still hold what was typed there.
pub(super) type Whole<T> = fn(&mut Value, &T);

/// The form as these settings fill it, with the step from one state of the
/// form to another on top: what the fields have to show. A field that did not
/// change in that step shows what the settings hold.
pub(super) fn on_top<T: Clone>(
    doc: &Value,
    (from, to): (&T, &T),
    read: &impl Fn(&Value) -> T,
    write: &impl Fn(&mut Value, T) -> Result<(), String>,
    whole: Option<Whole<T>>,
) -> T {
    let with = |form: &T| {
        let mut doc = doc.clone();
        match whole {
            Some(whole) => whole(&mut doc, form),
            None => write(&mut doc, form.clone()).ok()?,
        }
        Some(doc)
    };
    let shown = || rebased(&with(from)?, &with(to)?, &with(&read(doc))?, true);
    shown().map_or_else(|| to.clone(), |doc| read(&doc))
}

/// `seen` is the form as it was when the person began, `sent` as it is now.
/// Only the difference is written, so a value this form holds and nobody
/// touched here never goes over somebody else's.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn edit<T: Clone + PartialEq>(
    now: &Value,
    seen: &T,
    sent: &T,
    read: &impl Fn(&Value) -> T,
    write: &impl Fn(&mut Value, T) -> Result<(), String>,
    whole: Option<Whole<T>>,
) -> Result<Edit<T>, String> {
    let stored = read(now);
    let joined = stored != *seen;
    if let Some(doc) = step(now, (seen, sent), write, !joined)? {
        return Ok(Edit::Save { doc, joined });
    }
    Ok(Edit::Overlap(Current {
        with_mine: on_top(now, (seen, sent), read, write, whole),
        stored,
        one_text: false,
    }))
}

/// A form that was saved.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
pub(super) struct Stored<T> {
    pub form: T,
    /// What the fields have to show when somebody else had changed another
    /// part of the form: that too, and what was typed since on top.
    pub show: Option<T>,
    pub outcome: SaveOutcome,
}

/// What a stored form has to show once the page is told of the others'
/// changes: `typed` differs from `sent` by what was typed since, and by what
/// `sent` held that the settings do not keep.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn to_show<T: Clone>(
    doc: &Value,
    (sent, typed): (&T, &T),
    read: &impl Fn(&Value) -> T,
    write: &impl Fn(&mut Value, T) -> Result<(), String>,
    whole: Option<Whole<T>>,
) -> T {
    let mut with_sent = doc.clone();
    let kept = write(&mut with_sent, sent.clone()).map(|()| read(&with_sent));
    let from = kept.unwrap_or_else(|_| sent.clone());
    on_top(doc, (&from, typed), read, write, whole)
}

/// Save what changed in a form between `seen` and `sent`. `typed` reads the
/// fields when the answer is there.
#[cfg(feature = "hydrate")]
pub(super) async fn save_form<T: Clone + PartialEq>(
    seen: &T,
    sent: &T,
    read: impl Fn(&Value) -> T,
    write: impl Fn(&mut Value, T) -> Result<(), String>,
    whole: Option<Whole<T>>,
    typed: impl FnOnce() -> Option<T>,
) -> Result<Stored<T>, Refused<T>> {
    let mut with_others = false;
    let mut overlap = None;
    let answer = crate::components::config_client::change(|now| {
        match edit(now, seen, sent, &read, &write, whole)? {
            Edit::Save { doc, joined } => {
                *now = doc;
                with_others = joined;
                Ok(())
            }
            Edit::Overlap(current) => {
                overlap = Some(current);
                Err(CHANGED_ELSEWHERE.to_string())
            }
        }
    })
    .await;
    let (doc, outcome) = match (answer, overlap) {
        (Ok(answer), _) => answer,
        (Err(_), Some(current)) => return Err(current.into()),
        (Err(why), None) => return Err(why.into()),
    };
    let typed = typed().filter(|_| with_others);
    let show = typed.map(|typed| to_show(&doc, (sent, &typed), &read, &write, whole));
    Ok(Stored {
        form: read(&doc),
        show,
        outcome,
    })
}

/// A settings form beside the values it was loaded with: whether the two
/// differ, and why the last save did not happen.
pub(super) struct FormDraft<T: Clone + PartialEq + Send + Sync + 'static> {
    now: Memo<T>,
    /// The form as it was loaded or last saved; None until it has loaded.
    saved: RwSignal<Option<T>>,
    /// The same as it was read from the settings, before it went through the
    /// fields: what the next save compares the settings with.
    seen: RwSignal<Option<T>>,
    /// The last save's failure, with the form it was about.
    failed: RwSignal<Option<(T, Refused<T>)>>,
    saving: RwSignal<bool>,
    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    whole: Option<Whole<T>>,
    // Taken while the page is built: a save runs outside it.
    #[cfg(feature = "hydrate")]
    toasts: crate::components::ui::ToastHub,
}

impl<T: Clone + PartialEq + Send + Sync + 'static> Clone for FormDraft<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: Clone + PartialEq + Send + Sync + 'static> Copy for FormDraft<T> {}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
impl<T: Clone + PartialEq + Send + Sync + 'static> FormDraft<T> {
    /// `now` reads the fields: what a save would store.
    pub fn new(now: impl Fn() -> T + Send + Sync + 'static) -> Self {
        let now = Memo::new(move |_| now());
        let failed = RwSignal::new(None::<(T, Refused<T>)>);
        // The sentence goes with the next change: it was about another form.
        Effect::new(move |_| {
            let now = now.get();
            if failed.with(|f| f.as_ref().is_some_and(|(then, _)| *then != now)) {
                failed.set(None);
            }
        });
        Self {
            now,
            saved: RwSignal::new(None),
            seen: RwSignal::new(None),
            failed,
            saving: RwSignal::new(false),
            whole: None,
            #[cfg(feature = "hydrate")]
            toasts: crate::components::ui::use_toast(),
        }
    }

    /// For a form whose settings leave out what is not complete.
    pub fn whole(mut self, whole: Whole<T>) -> Self {
        self.whole = Some(whole);
        self
    }

    /// The form as it was loaded or last saved.
    pub fn stored(self) -> Option<T> {
        self.saved.get_untracked()
    }

    /// The form as the fields hold it now; None once the page is gone.
    pub fn typed(self) -> Option<T> {
        self.now.try_get_untracked()
    }

    /// Whether something was typed that is not saved.
    pub fn changed(self) -> bool {
        let saved = |typed| self.stored().is_none_or(|stored| stored == typed);
        !self.typed().is_none_or(saved)
    }

    /// A part of the form is saved, and the rest may still fail.
    pub fn keep(self, stored: T) {
        self.saved.try_set(Some(stored));
    }

    /// The fields hold what the server has, `read`: after a load.
    pub fn loaded(self, read: T) {
        // The answer can come after the reader has left the page.
        if let Some(now) = self.now.try_get_untracked() {
            self.saved.set(Some(now));
            self.seen.set(Some(read));
        }
    }

    /// Why the last save did not happen; empty once the form has changed.
    pub fn problem(self) -> Signal<String> {
        let failed = self.failed;
        Signal::derive(move || failed.get().map(|(_, no)| no.why).unwrap_or_default())
    }

    /// Says in the bar why a save did not happen.
    pub fn fail(self, why: impl Into<Refused<T>>) {
        let now = self.now.get_untracked();
        self.failed.set(Some((now, why.into())));
    }

    /// Saves what changed in the form. `read` takes its values out of the
    /// settings, `write` puts them back, `fill` puts them into the fields and
    /// `said` is the sentence for a save that went through.
    #[cfg(feature = "hydrate")]
    pub fn save(
        self,
        fill: impl Fn(T) + 'static,
        read: impl Fn(&Value) -> T + 'static,
        write: impl Fn(&mut Value, T) -> Result<(), String> + 'static,
        said: impl FnOnce(&SaveOutcome) -> &'static str + 'static,
    ) {
        let seen = self.seen.get_untracked();
        self.send(move |sent| async move {
            let seen = seen.unwrap_or_else(|| sent.clone());
            let typed = move || self.now.try_get_untracked();
            let stored = save_form(&seen, &sent, read, write, self.whole, typed).await?;
            let _ = self.seen.try_set(Some(stored.form.clone()));
            let said = said(&stored.outcome);
            Ok(match stored.show {
                Some(form) => {
                    // The fields can hold a value in another form than the
                    // settings do, so the page goes by the fields.
                    let nothing_newer = form == stored.form || self.now.get_untracked() == sent;
                    fill(form);
                    let saved = nothing_newer.then(|| self.now.get_untracked());
                    (saved.unwrap_or(stored.form), said)
                }
                None => (sent, said),
            })
        });
    }

    /// Sends the form as it stands with `put` and says how it went: a toast
    /// with `put`'s sentence, or the reason in the bar. `put` answers with the
    /// form as it is saved now.
    #[cfg(feature = "hydrate")]
    pub fn send<F>(self, put: impl FnOnce(T) -> F + 'static)
    where
        F: std::future::Future<Output = Result<(T, &'static str), Refused<T>>> + 'static,
    {
        if self.saving.get_untracked() {
            return;
        }
        self.failed.set(None);
        self.saving.set(true);
        let sent = self.now.get_untracked();
        leptos::task::spawn_local(async move {
            let answer = put(sent).await;
            // The page may be gone by now, and reading a field of a page that
            // is gone stops the whole app.
            if self.saved.is_disposed() {
                return;
            }
            match answer {
                Ok((stored, said)) => {
                    self.saved.set(Some(stored));
                    self.toasts.success(said);
                }
                Err(why) => self.fail(why),
            }
            self.saving.set(false);
        });
    }

    /// After a refusal: the page goes on from the settings as they are now.
    fn catch_up(self) -> Option<Current<T>> {
        let (_, refused) = self.failed.get_untracked()?;
        self.failed.set(None);
        let current = refused.current?;
        self.seen.set(Some(current.stored.clone()));
        self.saved.set(Some(current.stored.clone()));
        Some(current)
    }

    /// The fields hold what the server has, `stored`.
    fn show_stored(self, stored: T, fill: Callback<T>) {
        fill.run(stored);
        self.saved.set(Some(self.now.get_untracked()));
    }

    /// The bar with Save and Discard. `fill` puts values into the fields.
    pub fn bar(
        self,
        on_save: Callback<()>,
        fill: impl Fn(T) + Send + Sync + 'static,
    ) -> impl IntoView {
        let FormDraft {
            now,
            saved,
            failed,
            saving,
            ..
        } = self;
        let fill = Callback::new(fill);
        let unsaved =
            Memo::new(move |_| saved.with(|s| s.as_ref().is_some_and(|s| *s != now.get())));
        let edits = Memo::new(move |n: Option<&u32>| {
            now.track();
            n.map_or(0, |n| n.wrapping_add(1))
        });
        let problem = self.problem();
        let behind = Signal::derive(move || {
            failed.with(|f| f.as_ref().is_some_and(|(_, no)| no.current.is_some()))
        });
        let on_save = Callback::new(move |()| match self.catch_up() {
            None => on_save.run(()),
            Some(current) => {
                self.show_stored(current.stored, fill);
                if current.one_text {
                    #[cfg(feature = "hydrate")]
                    self.toasts.undo(
                        "The current settings are loaded in place of what you typed.",
                        // The notice can outlive the page.
                        move || {
                            fill.try_run(current.with_mine.clone());
                        },
                    );
                } else {
                    fill.run(current.with_mine);
                }
            }
        });
        let on_discard = Callback::new(move |()| {
            self.catch_up();
            if let Some(stored) = saved.get_untracked() {
                self.show_stored(stored, fill);
            }
        });
        view! {
            <SaveBar visible=unsaved saving=saving edits=edits problem=problem behind=behind on_save=on_save on_discard=on_discard/>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Clone, Debug, PartialEq)]
    struct Form {
        name: String,
        days: i64,
    }

    fn form(name: &str, days: i64) -> Form {
        Form {
            name: name.into(),
            days,
        }
    }

    fn doc(form: &Form) -> Value {
        json!({ "name": form.name, "keep": { "days": form.days }, "elsewhere": 1 })
    }

    fn read(doc: &Value) -> Form {
        form(
            doc["name"].as_str().unwrap(),
            doc["keep"]["days"].as_i64().unwrap(),
        )
    }

    fn write(doc: &mut Value, form: Form) -> Result<(), String> {
        doc["name"] = form.name.into();
        doc["keep"]["days"] = form.days.into();
        Ok(())
    }

    fn save(now: &Form, seen: &Form, sent: &Form) -> Edit<Form> {
        edit(&doc(now), seen, sent, &read, &write, None).unwrap()
    }

    /// The form goes back whole, so a field nobody touched here would carry an
    /// old value over somebody else's.
    #[test]
    fn only_what_was_typed_is_saved() {
        let seen = form("Home", 30);
        let saved = |now: &Form, sent: &Form| match save(now, &seen, sent) {
            Edit::Save { doc, joined } => (read(&doc), joined),
            other => panic!("{other:?}"),
        };
        let typed = form("House", 30);
        assert_eq!(saved(&seen, &typed), (typed.clone(), false));
        assert_eq!(
            saved(&form("Home", 90), &typed),
            (form("House", 90), true),
            "the other person's days stay, and the page is told to show them"
        );
        assert_eq!(saved(&typed, &typed), (typed.clone(), true));
    }

    /// Both changed the same field: nothing is saved, and loading the current
    /// settings keeps what was typed here and shows the rest of theirs.
    #[test]
    fn a_field_that_both_changed_is_asked_about_and_nothing_typed_is_lost() {
        let (seen, sent) = (form("Home", 30), form("House", 30));
        let theirs = form("Yard", 90);
        let refused = save(&theirs, &seen, &sent);
        let current = Current {
            stored: theirs.clone(),
            with_mine: form("House", 90),
            one_text: false,
        };
        assert_eq!(refused, Edit::Overlap(current.clone()));
        // The next save starts from there and goes through.
        let again = save(&theirs, &current.stored, &current.with_mine);
        let doc = doc(&form("House", 90));
        assert_eq!(again, Edit::Save { doc, joined: false });
    }

    /// The same form for settings that keep nothing of it without a name.
    fn write_named(doc: &mut Value, form: Form) -> Result<(), String> {
        write(doc, form)?;
        if doc["name"] == "" {
            doc["keep"]["days"] = json!(0);
        }
        Ok(())
    }

    fn whole(doc: &mut Value, form: &Form) {
        write(doc, form.clone()).unwrap();
    }

    /// What is not complete is not in the settings, so a refused save would
    /// take it out of the fields too.
    #[test]
    fn a_part_that_is_not_complete_stays_in_the_fields() {
        let (seen, sent) = (form("Home", 30), form("", 45));
        let theirs = doc(&form("Yard", 90));
        let refused = edit(&theirs, &seen, &sent, &read, &write_named, Some(whole)).unwrap();
        let Edit::Overlap(current) = refused else {
            panic!("nothing was saved, so it is refused");
        };
        assert_eq!(current.stored, form("Yard", 90));
        assert_eq!(current.with_mine, sent);
    }

    /// After a save that others were in: their changes, what was typed since,
    /// and what was sent but is not in the settings.
    #[test]
    fn the_fields_show_the_others_changes_and_everything_typed() {
        let shown = |stored: &Form, sent: &Form, typed: &Form| {
            to_show(
                &doc(stored),
                (sent, typed),
                &read,
                &write_named,
                Some(whole),
            )
        };
        let (stored, sent) = (form("House", 90), form("House", 30));
        assert_eq!(shown(&stored, &sent, &sent), stored);
        assert_eq!(shown(&stored, &sent, &form("Yard", 30)), form("Yard", 90));
        let (stored, sent) = (form("", 0), form("", 45));
        assert_eq!(shown(&stored, &sent, &sent), sent);
    }
}
