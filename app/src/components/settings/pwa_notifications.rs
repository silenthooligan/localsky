use super::notification_permission::AllowSteps;
use super::notification_test::NotificationTest;
use crate::components::settings_ui::{BadgeTone, SettingsBadge};
use crate::components::ui::{Button, Panel, Toggle};
use crate::notification_preferences::{EventKind, PushPreferences};
use leptos::prelude::*;

/// This device's choices, as they stand and as they were loaded or last saved.
/// The page holds them, so its one save bar covers them.
#[derive(Clone, Copy)]
pub struct DeviceForm {
    prefs: RwSignal<PushPreferences>,
    /// None until they have loaded, and while this device is not connected.
    saved: RwSignal<Option<PushPreferences>>,
}

impl DeviceForm {
    pub fn empty() -> Self {
        Self {
            prefs: RwSignal::new(PushPreferences::default()),
            saved: RwSignal::new(None),
        }
    }

    pub fn choices(self) -> PushPreferences {
        self.prefs.get()
    }

    pub fn unsaved(self) -> bool {
        self.saved
            .get()
            .is_some_and(|saved| saved != self.prefs.get())
    }

    /// The choices as the server holds them.
    pub fn stored(self, prefs: PushPreferences) {
        self.prefs.set(prefs.clone());
        self.saved.set(Some(prefs));
    }

    pub fn discard(self) {
        if let Some(saved) = self.saved.get_untracked() {
            self.prefs.set(saved);
        }
    }
}

/// Save this device's choices; the answer is what the server then holds.
#[cfg(feature = "hydrate")]
pub async fn save_device(choices: PushPreferences) -> Result<PushPreferences, String> {
    choices.validate()?;
    crate::push_client::preferences(Some(&choices))
        .await?
        .ok_or_else(|| "Reconnect this device, then save again.".to_string())
}

#[component]
fn PreferenceSwitch(
    value: Signal<bool>,
    label: &'static str,
    #[prop(into)] help: Signal<String>,
    on_change: Callback<bool>,
) -> impl IntoView {
    let checked = RwSignal::new(value.get_untracked());
    Effect::new(move |_| checked.set(value.get()));
    let id = format!(
        "pwa-device-{}",
        label.to_ascii_lowercase().replace(' ', "-")
    );
    view! {
        {move || view! { <Toggle id=id.clone() checked=checked label=label.to_string() helptext=help.get() on_change=on_change/> }}
    }
}

#[component]
pub fn PwaNotifications(
    /// Set once this device's state is known, or has kept the page waiting.
    known: RwSignal<bool>,
    server_revision: RwSignal<u32>,
    /// Saved and discarded by the page.
    form: DeviceForm,
    /// The page has unsaved changes: its Save is then the filled button, and
    /// Connect steps back.
    #[prop(into)]
    unsaved: Signal<bool>,
    #[prop(into)] saving: Signal<bool>,
) -> impl IntoView {
    #[cfg(not(feature = "hydrate"))]
    let _ = (server_revision, known);
    let demo = crate::install_facts::InstallFacts::current().demo;
    let prefs = form.prefs;
    let units = crate::components::units_fmt::use_unit_prefs();
    let loaded = Signal::derive(move || form.saved.with(Option::is_some));
    let subscribed = RwSignal::new(false);
    let available = RwSignal::new(false);
    let server_ready = RwSignal::new(false);
    let server_enabled = RwSignal::new(false);
    let timezone = RwSignal::new(String::new());
    let state = RwSignal::new("Checking this device…".to_string());
    let connecting = RwSignal::new(false);
    let busy = Signal::derive(move || connecting.get() || saving.get());
    let error = RwSignal::new(String::new());
    let retry = RwSignal::new(0u32);
    // The browser refuses notifications from this address and does not ask.
    let blocked = RwSignal::new(false);
    // It asked, or was meant to, and nobody answered: it may ask again.
    let unanswered = RwSignal::new(false);

    // Somebody has followed the steps, or has blocked LocalSky elsewhere. An
    // answer to Connect is Connect's to read, and a choice that is not saved
    // yet stays; "Check again" waits for it as well.
    #[cfg(feature = "hydrate")]
    super::notification_permission::watch(move || {
        if !connecting.get_untracked() && !untrack(move || form.unsaved()) {
            retry.update(|n| *n += 1);
        }
    });

    // Refresh delivery status after a shared-channel save without discarding
    // this device's unsaved choices.
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if server_revision.get() == 0 {
            return;
        }
        leptos::task::spawn_local(async move {
            if let Ok(s) = crate::push_client::status().await {
                server_ready.set(s.ready);
                server_enabled.set(s.enabled);
                timezone.set(s.timezone);
            }
        });
    });

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let run = retry.get();
        // Asked again meanwhile, or the page has been left: this answer is old.
        let old = move || retry.try_get_untracked() != Some(run);
        form.saved.set(None);
        available.set(false);
        blocked.set(false);
        unanswered.set(false);
        error.set(String::new());
        let read = async move {
            let status = crate::push_client::status().await;
            if old() {
                return;
            }
            match status {
                Ok(s) => {
                    server_ready.set(s.ready);
                    server_enabled.set(s.enabled);
                    timezone.set(s.timezone);
                }
                Err(e) => {
                    state.set("Connection unavailable".into());
                    error.set(e);
                    return;
                }
            }
            match crate::push_client::permission_state() {
                Err(_) => {
                    state.set(super::notification_permission::unavailable().into());
                    return;
                }
                Ok(p) if p == "denied" => {
                    subscribed.set(false);
                    blocked.set(true);
                    state.set("This browser is blocking notifications from LocalSky.".into());
                    return;
                }
                _ => available.set(true),
            }
            let choices = crate::push_client::preferences(None).await;
            if old() {
                return;
            }
            match choices {
                Ok(Some(p)) => {
                    subscribed.set(true);
                    form.stored(p);
                    state.set("Connected".into());
                }
                Ok(None) => {
                    subscribed.set(false);
                    state.set("This device is not connected".into());
                }
                Err(e) => {
                    state.set("Reconnect or retry to load this device".into());
                    error.set(e);
                }
            }
        };
        leptos::task::spawn_local(async move {
            read.await;
            let _ = known.try_set(true);
        });
    });
    // A first visit still installs the service worker, which takes seconds.
    // A browser that sets no timer says so in its console, and the page then
    // waits for this device's state.
    #[cfg(feature = "hydrate")]
    leptos::task::spawn_local(async move {
        gloo_timers::future::TimeoutFuture::new(1_500).await;
        let _ = known.try_set(true);
    });

    let connect = move |_| {
        connecting.set(true);
        unanswered.set(false);
        error.set(String::new());
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            use crate::push_client::{permission_state, subscribe};
            let permission = || permission_state().unwrap_or_default();
            if permission() == "default" {
                state.set(
                    "Choose Allow in the question your browser shows now. If you see none, look for an icon beside the address."
                        .into(),
                );
            }
            let outcome = subscribe().await;
            match (outcome, permission().as_str()) {
                // Read the state anew: connected, or blocked by the answer.
                (Ok(()), _) | (Err(_), "denied") => retry.update(|n| *n += 1),
                (Err(_), "default") => {
                    state.set("This device is not connected".into());
                    unanswered.set(true);
                }
                (Err(e), _) => {
                    state.set("This device is not connected".into());
                    error.set(e);
                }
            }
            connecting.set(false);
        });
        #[cfg(not(feature = "hydrate"))]
        connecting.set(false);
    };
    let disconnect = move |_| {
        connecting.set(true);
        error.set(String::new());
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            match crate::push_client::unsubscribe().await {
                Ok(()) => {
                    subscribed.set(false);
                    form.saved.set(None);
                    retry.update(|n| *n += 1);
                }
                Err(e) => error.set(e),
            }
            connecting.set(false);
        });
        #[cfg(not(feature = "hydrate"))]
        connecting.set(false);
    };
    // One word, once it is known. The sentence in the panel says the rest.
    let badge = (move || {
        let (word, tone) = if blocked.get() {
            ("Blocked", BadgeTone::Warm)
        } else if !loaded.get() {
            if !available.get() {
                return None;
            }
            ("Not connected", BadgeTone::Muted)
        } else if !server_ready.get() {
            ("Not available", BadgeTone::Muted)
        } else if !server_enabled.get() {
            ("Server delivery off", BadgeTone::Muted)
        } else if !prefs.get().enabled {
            ("Paused", BadgeTone::Muted)
        } else {
            ("Connected", BadgeTone::Good)
        };
        Some(view! { <SettingsBadge label=word.to_string() tone=tone/> })
    })
    .into_any();

    view! {
        <section class="pwa-preferences" aria-label="This device's notifications">
            <Panel title="This device".to_string() badge=badge>
                <p class="pwa-preferences__state">{move || if loaded.get() { "Your choices apply to this device, even with LocalSky closed.".to_string() } else { state.get() }}</p>
                <Show when=move || blocked.get()>
                    <p class="pwa-preferences__note">"Only the browser can allow them:"</p>
                    <AllowSteps/>
                    <p class="pwa-preferences__note">"This page notices the change by itself."</p>
                </Show>
                // Always in the page, so a screen reader announces what appears in it.
                <div role="status">
                    <Show when=move || unanswered.get()>
                        <p class="pwa-preferences__note">"The browser's question was closed without an answer. Press Connect this device and choose Allow this time."</p>
                        <p class="pwa-preferences__note">"If no question appears, the browser is holding it back. You can allow notifications there:"</p>
                        <AllowSteps/>
                    </Show>
                </div>
                <Show when=move || available.get() && !loaded.get() && !unanswered.get()>
                    <p class="settings-page__subtitle">"Connect this phone or browser to choose its alerts."</p>
                </Show>
                <div class="pwa-preferences__connection">
                    <Show when=move || available.get() && !loaded.get()>
                        <Button variant=Signal::derive(move || if unsaved.get() { "secondary" } else { "primary" }.to_string()) disabled=Signal::derive(move || busy.get() || !server_ready.get() || !server_enabled.get()) on_click=Callback::new(connect)>"Connect this device"</Button>
                    </Show>
                    <Show when=move || subscribed.get()>
                        <Button variant="secondary" disabled=busy on_click=Callback::new(disconnect)>"Disconnect"</Button>
                    </Show>
                    <Button variant="ghost" disabled=Signal::derive(move || busy.get() || form.unsaved()) on_click=Callback::new(move |_| retry.update(|n| *n += 1))>"Check again"</Button>
                </div>
                <Show when=move || loaded.get() && server_ready.get() && server_enabled.get()>
                    <NotificationTest
                        channel="device"
                        app="this device's notifications"
                        blocked=Signal::derive(|| None)
                        edits=retry
                    />
                </Show>
                <Show when=move || !server_ready.get() && server_enabled.get()>
                    <p class="pwa-preferences__note">{if demo {
                        "The demo sends no push alerts."
                    } else {
                        "This LocalSky cannot send push alerts: its key for them cannot be read or made. Its log names the file."
                    }}</p>
                </Show>
                <Show when=move || !server_enabled.get() && !timezone.get().is_empty()>
                    <p class="pwa-preferences__note">"Server delivery is off. Turn on Send push alerts under Push to phones and browsers below."</p>
                </Show>
            </Panel>
            <Show when=move || loaded.get()>
                <fieldset class="pwa-preferences__fields" disabled=move || busy.get()>
                    <legend class="sr-only">"Device preferences"</legend>
                    <Panel title="Delivery".to_string()>
                        <PreferenceSwitch value=Signal::derive(move || prefs.get().enabled) label="Notifications on this device" help="Pause all alerts here without changing your other devices."
                            on_change=Callback::new(move |v| { prefs.update(|p| p.enabled = v); })/>
                        <PreferenceSwitch value=Signal::derive(move || prefs.get().quiet_hours.enabled) label="Quiet hours" help="Skip routine alerts during these hours. They will not arrive later."
                            on_change=Callback::new(move |v| { prefs.update(|p| p.quiet_hours.enabled = v); })/>
                        <div class="pwa-preferences__times">
                            <label>"From"<input class="ui-input" type="time" aria-label="Quiet hours start" disabled=move || !prefs.get().quiet_hours.enabled
                                prop:value=move || prefs.get().quiet_hours.start on:input=move |ev| { prefs.update(|p| p.quiet_hours.start = event_target_value(&ev)); }/></label>
                            <label>"Until"<input class="ui-input" type="time" aria-label="Quiet hours end" disabled=move || !prefs.get().quiet_hours.enabled
                                prop:value=move || prefs.get().quiet_hours.end on:input=move |ev| { prefs.update(|p| p.quiet_hours.end = event_target_value(&ev)); }/></label>
                        </div>
                        <p class="settings-page__subtitle">{move || format!("Times use the LocalSky location timezone ({}).", timezone.get())}</p>
                        <PreferenceSwitch value=Signal::derive(move || prefs.get().quiet_hours.allow_urgent) label="Urgent alerts during quiet hours" help="Let enabled urgent equipment alerts through. Pausing this device still silences everything."
                            on_change=Callback::new(move |v| { prefs.update(|p| p.quiet_hours.allow_urgent = v); })/>
                    </Panel>
                    { ["Irrigation", "Equipment and sensors", "Weather", "Updates"].into_iter().map(move |group| view! {
                        <Panel title=group.to_string()>
                            {(group == "Weather").then(|| view! { <p class="pwa-preferences__note">"Optional alerts from fresh station measurements. These are not official weather warnings."</p> })}
                            {EventKind::ALL.into_iter().filter(move |kind| kind.group() == group).map(move |kind| view! {
                                <PreferenceSwitch value=Signal::derive(move || prefs.get().events.contains(&kind)) label=kind.label() help=Signal::derive(move || kind.trigger().show(units.get()))
                                    on_change=Callback::new(move |v| { prefs.update(|p| { if v { p.events.insert(kind); } else { p.events.remove(&kind); } }); })/>
                            }).collect_view()}
                            {(group == "Weather").then(|| view! {
                                <h3 class="pwa-preferences__subhead">"When weather alerts repeat"</h3>
                                <p class="pwa-preferences__note">"One alert when a reading passes its limit. The next of that kind comes after it was back below, an hour later at the earliest. Nothing for what is already past its limit when you switch this on, except lightning."</p>
                            })}
                        </Panel>
                    }).collect_view() }
                    <Panel title="Daily outlook".to_string()>
                        <PreferenceSwitch value=Signal::derive(move || prefs.get().daily_outlook.enabled) label="Daily watering outlook on this device" help="One optional summary per day. Forecast updates stay in the app."
                            on_change=Callback::new(move |v| { prefs.update(|p| p.daily_outlook.enabled = v); })/>
                        <label class="pwa-preferences__summary-time">"Delivery time"<input class="ui-input" type="time" aria-label="Device outlook time" disabled=move || !prefs.get().daily_outlook.enabled
                            prop:value=move || prefs.get().daily_outlook.time on:input=move |ev| { prefs.update(|p| p.daily_outlook.time = event_target_value(&ev)); }/></label>
                        <p class="settings-page__subtitle">"Choose a time outside quiet hours. Missed outlooks are skipped."</p>
                    </Panel>
                    <p class="settings-page__subtitle">"Offline devices do not receive a backlog. Your browser controls notification sound and delivery."</p>
                </fieldset>
            </Show>
            <Show when=move || !error.get().is_empty()><p class="pwa-preferences__error" role="alert">{move || error.get()}</p></Show>
        </section>
    }
}
