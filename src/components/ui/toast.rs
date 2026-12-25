// Toast notifications. A `ToastHub` (Copy handle over two signals) is
// provided once at the shell level via context; any component calls
// `use_toast().success("Saved")` etc. The `<ToastViewport/>` is rendered
// once in the app shell and shows the live stack. Routine toasts
// auto-dismiss after a few seconds; ERROR toasts stay until dismissed,
// because they carry the server's own reason and are the only copy of
// it. Every toast is manually dismissable, and none leaves while the
// pointer or the keyboard is on it.
//
// `undo(...)` is the notice for a change that is already saved and can be
// taken back: it stays longer and carries the Undo button. It replaces an
// "Are you sure?" wherever putting the thing back is complete.
//
// The stack starts empty on SSR (no toasts exist server-side), so the
// SSR/hydrate first frame match, toasts only ever appear from
// client-side event handlers.
//
// A11y: the viewport keeps two permanently-mounted live-region
// containers (polite role="status" + assertive role="alert"), rendered
// empty from SSR, and toast messages are inserted INTO them. ARIA live
// regions are only reliably announced when the region exists in the DOM
// before its content changes; a role="status" node inserted together
// with its text is skipped by several screen reader / browser pairs.

use std::{sync::Arc, time::Duration};

use leptos::prelude::*;

use crate::components::ui::{DiagnosticDetails, Icon};

/// How long a routine notice stays.
const ROUTINE: Duration = Duration::from_secs(5);
/// How long an Undo stays: long enough to read the line and reach for it.
const WITH_UNDO: Duration = Duration::from_secs(8);
/// How soon a notice that is being read is looked at again.
const STILL_READ: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warn,
    Error,
}

impl ToastKind {
    fn icon(self) -> &'static str {
        match self {
            ToastKind::Info => "info",
            ToastKind::Success => "check",
            ToastKind::Warn => "bell",
            ToastKind::Error => "x",
        }
    }
    fn class(self) -> &'static str {
        match self {
            ToastKind::Info => "ui-toast--info",
            ToastKind::Success => "ui-toast--success",
            ToastKind::Warn => "ui-toast--warn",
            ToastKind::Error => "ui-toast--error",
        }
    }
}

/// The notice owns what its Undo does, because it outlives the page that made
/// it. For the same reason nothing in there may count on that page.
type Undo = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct ToastItem {
    pub id: u64,
    pub kind: ToastKind,
    pub message: String,
    pub diagnostic: Option<serde_json::Value>,
    /// What Undo does. The notice leaves before it runs, so it runs once.
    pub undo: Option<Undo>,
}

/// Copy handle to the toast stack. Stored in context.
#[derive(Clone, Copy)]
pub struct ToastHub {
    items: RwSignal<Vec<ToastItem>>,
    next_id: RwSignal<u64>,
    /// The notice under the pointer or the keyboard. It is not taken away.
    held: RwSignal<Option<u64>>,
}

impl Default for ToastHub {
    fn default() -> Self {
        Self::new()
    }
}

impl ToastHub {
    pub fn new() -> Self {
        Self {
            items: RwSignal::new(Vec::new()),
            next_id: RwSignal::new(1),
            held: RwSignal::new(None),
        }
    }

    pub fn push(&self, kind: ToastKind, message: impl Into<String>) {
        self.push_details(kind, message.into(), None, None);
    }

    /// Say that a change is saved, with a button that takes it back.
    pub fn undo(&self, message: impl Into<String>, undo: impl Fn() + Send + Sync + 'static) {
        let undo: Undo = Arc::new(undo);
        self.push_details(ToastKind::Success, message.into(), None, Some(undo));
    }

    fn push_details(
        &self,
        kind: ToastKind,
        message: String,
        diagnostic: Option<serde_json::Value>,
        undo: Option<Undo>,
    ) {
        let wait = if undo.is_some() { WITH_UNDO } else { ROUTINE };
        let id = self.next_id.get_untracked();
        self.next_id.set(id + 1);
        self.items.update(|v| {
            v.push(ToastItem {
                id,
                kind,
                message,
                diagnostic,
                undo,
            })
        });
        // Auto-dismiss ROUTINE toasts only. An error toast carries the
        // server's own reason, which on the controller action paths is a
        // multi-sentence hint naming the zone map's keys and the remedies
        // (the unknown-zone body alone runs past 250 characters). Five
        // seconds is well short of reading that, there is no toast
        // history to re-read it from, and re-triggering it costs another
        // call against the controller's daily budget. Errors stay until
        // dismissed; toast_view renders the close button on every kind.
        if kind != ToastKind::Error {
            self.leave_after(id, wait);
        }
    }

    /// Take a notice away after `wait`, or later when it is being read.
    fn leave_after(self, id: u64, wait: Duration) {
        let leave = move || {
            if self.held.get_untracked() == Some(id) {
                self.leave_after(id, STILL_READ);
            } else {
                self.dismiss(id);
            }
        };
        set_timeout(leave, wait);
    }

    pub fn info(&self, m: impl Into<String>) {
        self.push(ToastKind::Info, m);
    }
    pub fn success(&self, m: impl Into<String>) {
        self.push(ToastKind::Success, m);
    }
    pub fn warn(&self, m: impl Into<String>) {
        self.push(ToastKind::Warn, m);
    }
    pub fn error(&self, m: impl Into<String>) {
        self.push(ToastKind::Error, m);
    }

    pub fn error_details(&self, message: impl Into<String>, diagnostic: Option<serde_json::Value>) {
        self.push_details(ToastKind::Error, message.into(), diagnostic, None);
    }

    pub fn dismiss(&self, id: u64) {
        self.release(id);
        self.items.update(|v| v.retain(|t| t.id != id));
    }

    /// The pointer or the keyboard left this notice.
    fn release(&self, id: u64) {
        if self.held.get_untracked() == Some(id) {
            self.held.set(None);
        }
    }
}

/// Fetch the toast hub from context. Panics only if the shell forgot to
/// provide it (a programming error caught immediately in dev).
pub fn use_toast() -> ToastHub {
    use_context::<ToastHub>().expect("ToastHub not provided at shell level")
}

#[component]
pub fn ToastViewport() -> impl IntoView {
    let hub = use_toast();
    let items = hub.items;
    // Two permanently-mounted sibling live regions, both present (empty)
    // in the SSR HTML so they pre-exist any content change: routine
    // toasts (info/success/warn) go into the polite role="status"
    // region, error toasts into the assertive role="alert" region. This
    // preserves the per-kind politeness the old per-toast roles encoded
    // while making announcements actually fire (dynamically-inserted
    // role="status" nodes are skipped by several SR/browser combos).
    // aria-atomic="false" scopes re-announcement to the toast that was
    // added instead of re-reading the whole stack.
    //
    // Each region is a keyed list: a notice that is on screen keeps its
    // element, its focus and its scroll position when another one comes or
    // goes, and a reader hears only the new one.
    let routine = move || {
        let mut shown = items.get();
        shown.retain(|t| t.kind != ToastKind::Error);
        shown
    };
    let errors = move || {
        let mut shown = items.get();
        shown.retain(|t| t.kind == ToastKind::Error);
        shown
    };
    view! {
        <div class="ui-toast-viewport">
            <div class="ui-toast-region" role="status" aria-live="polite" aria-atomic="false">
                <For each=routine key=|t| t.id children=move |t| toast_view(t, hub)/>
            </div>
            <div class="ui-toast-region" role="alert" aria-atomic="false">
                <For each=errors key=|t| t.id children=move |t| toast_view(t, hub)/>
            </div>
        </div>
    }
}

/// One toast row, built once per notice by the keyed list.
fn toast_view(t: ToastItem, hub: ToastHub) -> impl IntoView {
    let id = t.id;
    let hold = move || hub.held.set(Some(id));
    let release = move || hub.release(id);

    // A long answer scrolls inside its notice. Only then is the text a stop
    // for the keyboard, with a name, so the arrow keys can reach the rest.
    let message = NodeRef::<leptos::html::Div>::new();
    let scrolls = RwSignal::new(false);
    let measure = move || {
        request_animation_frame(move || {
            if let Some(el) = message.try_get_untracked().flatten() {
                scrolls.try_set(el.scroll_height() > el.client_height());
            }
        });
    };
    Effect::new(move |_| {
        if message.get().is_some() {
            measure();
        }
    });

    view! {
        <div
            class=format!("ui-toast {}", t.kind.class())
            on:pointerenter=move |_| hold()
            on:pointerleave=move |_| release()
            on:focusin=move |_| hold()
            on:focusout=move |_| release()
        >
            <span class="ui-toast__icon"><Icon name=t.kind.icon() size=16/></span>
            <div
                class="ui-toast__msg"
                node_ref=message
                tabindex=move || scrolls.get().then_some("0")
                role=move || scrolls.get().then_some("group")
                aria-label=move || scrolls.get().then_some("Message, scrolls")
                on:click=move |_| measure()
            >
                {t.message}
                {t.diagnostic.map(|record| view! { <DiagnosticDetails record/> })}
            </div>
            {t.undo.map(|undo| view! {
                <button
                    type="button"
                    class="ui-toast__undo"
                    on:click=move |_| {
                        hub.dismiss(id);
                        undo();
                    }
                >
                    "Undo"
                </button>
            })}
            <button
                type="button"
                class="ui-toast__close"
                aria-label="Dismiss"
                on:click=move |_| hub.dismiss(id)
            >
                <Icon name="x" size=14/>
            </button>
        </div>
    }
}
