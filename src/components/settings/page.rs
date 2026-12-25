// The frame every settings page stands in, on its own route and in the shell's
// pane: the way back, the title with its help hint, one sentence, then the
// page's panels at one width with one gap between them. What a panel or a
// field needs to say goes there; how it works goes to the help hint.
//
// `FormDraft` is the other half: a page whose form saves keeps the shared
// SaveBar as its last child, and nothing else on the page saves it.

use leptos::prelude::*;

use crate::components::ui::{HelpHint, Icon, SaveBar};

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
        <div class="settings-page">
            <header class="settings-page__header">
                <a class="settings-page__back" href="/settings">
                    <Icon name="chevron-left" size=16/>
                    "Settings"
                </a>
                {move || (!editing.get()).then(|| view! {
                    <h1 class="settings-page__title">
                        {title.clone()}
                        {(!help.is_empty()).then(|| view! { <HelpHint topic=help.clone()/> })}
                    </h1>
                    <p class="settings-page__subtitle">{intro.clone()}</p>
                })}
            </header>
            {children()}
        </div>
    }
}

/// A settings form beside the values it was loaded with: whether the two
/// differ, and why the last save did not happen.
pub(super) struct FormDraft<T: Clone + PartialEq + Send + Sync + 'static> {
    now: Memo<T>,
    /// The form as it was loaded or last saved; None until it has loaded.
    saved: RwSignal<Option<T>>,
    /// The last save's failure, with the form it was about.
    failed: RwSignal<Option<(T, String)>>,
    saving: RwSignal<bool>,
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
        let failed = RwSignal::new(None::<(T, String)>);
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
            failed,
            saving: RwSignal::new(false),
            #[cfg(feature = "hydrate")]
            toasts: crate::components::ui::use_toast(),
        }
    }

    /// The form as it was loaded or last saved.
    pub fn stored(self) -> Option<T> {
        self.saved.get_untracked()
    }

    /// The fields hold what the server has: after a load.
    pub fn loaded(self) {
        // The answer can come after the reader has left the page.
        if let Some(now) = self.now.try_get_untracked() {
            self.saved.set(Some(now));
        }
    }

    /// Why the last save did not happen; empty once the form has changed.
    pub fn problem(self) -> Signal<String> {
        let failed = self.failed;
        Signal::derive(move || failed.get().map(|(_, why)| why).unwrap_or_default())
    }

    /// Says in the bar why a save did not happen.
    pub fn fail(self, why: String) {
        self.failed.set(Some((self.now.get_untracked(), why)));
    }

    /// Sends the form as it stands with `put` and says how it went: a toast
    /// with `put`'s sentence, or the reason in the bar.
    #[cfg(feature = "hydrate")]
    pub fn save<F>(self, put: impl FnOnce(T) -> F + 'static)
    where
        F: std::future::Future<Output = Result<&'static str, String>> + 'static,
    {
        if self.saving.get_untracked() {
            return;
        }
        self.failed.set(None);
        self.saving.set(true);
        let sent = self.now.get_untracked();
        leptos::task::spawn_local(async move {
            let answer = put(sent.clone()).await;
            // The page may be gone by now, and reading a field of a page that
            // is gone stops the whole app.
            if self.saved.is_disposed() {
                return;
            }
            match answer {
                Ok(said) => {
                    self.saved.set(Some(sent));
                    self.toasts.success(said);
                }
                Err(why) => self.fail(why),
            }
            self.saving.set(false);
        });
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
        let unsaved =
            Memo::new(move |_| saved.with(|s| s.as_ref().is_some_and(|s| *s != now.get())));
        let edits = Memo::new(move |n: Option<&u32>| {
            now.track();
            n.map_or(0, |n| n.wrapping_add(1))
        });
        let problem = self.problem();
        let on_discard = Callback::new(move |()| {
            failed.set(None);
            if let Some(stored) = saved.get_untracked() {
                fill(stored);
            }
        });
        view! {
            <SaveBar visible=unsaved saving=saving edits=edits problem=problem on_save=on_save on_discard=on_discard/>
        }
    }
}
