// SettingsNotifications. This device first (its own subscription and choices),
// then cfg.notifications for the whole installation: one panel per channel, all
// on the page. The two are stored by two requests; one save bar covers both.

use leptos::prelude::*;

use super::notification_test::{
    is_web_address, same_address, token_to_send, NotificationTest, SAVED_SECRET,
};
#[cfg(feature = "hydrate")]
use super::page::{save_form, Whole};
use super::page::{Refused, SettingsPage};
use super::pwa_notifications::DeviceForm;
use crate::components::settings_ui::{BadgeTone, SettingsBadge, SettingsResult};
use crate::components::ui::{
    Button, ByHand, FormField, Panel, SaveBar, SecretInput, SkeletonRows, Toggle,
};
use crate::notification_preferences::PushPreferences;

/// A channel's state in one word, read from the form as it stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Channel {
    On,
    Off,
    NotSetUp,
}

/// The state word in a channel's title row. Nothing until the form has loaded.
fn state_badge(loaded: RwSignal<bool>, state: Signal<Channel>) -> AnyView {
    (move || {
        loaded.get().then(|| {
            let (word, tone) = match state.get() {
                Channel::On => ("On", BadgeTone::Good),
                Channel::Off => ("Off", BadgeTone::Muted),
                Channel::NotSetUp => ("Not set up", BadgeTone::Muted),
            };
            view! { <SettingsBadge label=word.to_string() tone=tone/> }
        })
    })
    .into_any()
}

/// The bar's sentence after a save, None when nothing failed: which part is not
/// saved and why, and whether the other one is. A part that had nothing to save
/// is None.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn not_saved(
    device: Option<Result<(), String>>,
    channels: Option<Result<(), String>>,
) -> Option<String> {
    let why = |e: String| {
        let e = e.strip_prefix("Not saved: ").unwrap_or(&e).trim();
        let end = if e.ends_with(['.', '!', '?']) {
            ""
        } else {
            "."
        };
        format!("{e}{end}")
    };
    Some(match (device, channels) {
        (Some(Err(d)), Some(Err(c))) => format!(
            "This device's choices were not saved: {} The shared channels were not saved: {}",
            why(d),
            why(c)
        ),
        (Some(Ok(())), Some(Err(c))) => format!(
            "This device's choices were saved. The shared channels were not: {}",
            why(c)
        ),
        (Some(Err(d)), Some(Ok(()))) => format!(
            "The shared channels were saved. This device's choices were not: {}",
            why(d)
        ),
        (Some(Err(d)), None) => format!("This device's choices were not saved: {}", why(d)),
        (None, Some(Err(c))) => format!("The shared channels were not saved: {}", why(c)),
        _ => return None,
    })
}

#[component]
pub fn SettingsNotifications() -> impl IntoView {
    let mqtt_host = RwSignal::new(String::new());
    let mqtt_port = RwSignal::new(1883u16);
    let mqtt_tls = RwSignal::new(false);
    let mqtt_username = RwSignal::new(String::new());
    let mqtt_password = RwSignal::new(String::new());
    let mqtt_discovery_prefix = RwSignal::new("homeassistant".to_string());
    let mqtt_publish_enabled = RwSignal::new(true);

    let ntfy_base_url = RwSignal::new(String::new());
    let ntfy_topic = RwSignal::new(String::new());

    // The stored token never reaches the browser: the field holds only what
    // is typed, and these two hold its placeholder and whether it is to go.
    let ntfy_token = RwSignal::new(String::new());
    let ntfy_token_saved = RwSignal::new(None::<String>);
    let ntfy_token_removing = RwSignal::new(false);
    let ntfy_edits = RwSignal::new(0u32);
    // The saved token belongs to the address it was saved with. With another
    // address in the field it is not sent, and Save removes it.
    let ntfy_saved_url = RwSignal::new(String::new());
    let ntfy_moved =
        Signal::derive(move || !same_address(&ntfy_base_url.get(), &ntfy_saved_url.get()));
    // The last save removed it, until a new one is typed.
    let ntfy_token_dropped = RwSignal::new(false);

    let slack_webhook = RwSignal::new(String::new());
    let slack_edits = RwSignal::new(0u32);

    // An address is judged when its field loses focus (or on Save), and the
    // message goes as soon as the user edits it again.
    let ntfy_url_left = RwSignal::new(false);
    let slack_url_left = RwSignal::new(false);
    let ntfy_url_bad = Signal::derive(move || {
        let url = ntfy_base_url.get();
        !url.trim().is_empty() && !is_web_address(&url)
    });
    let slack_url_bad = Signal::derive(move || {
        let url = slack_webhook.get();
        !url.trim().is_empty() && url != SAVED_SECRET && !is_web_address(&url)
    });

    let web_push_enabled = RwSignal::new(true);
    let channels_loaded = RwSignal::new(false);
    let server_revision = RwSignal::new(0u32);
    let daily_outlook_enabled = RwSignal::new(false);
    let daily_outlook_time = RwSignal::new("09:00".to_string());

    let device = DeviceForm::empty();
    let device_known = RwSignal::new(false);
    let saving = RwSignal::new(false);
    // Why the shared channels could not be read; nothing else shows there.
    let result_msg = RwSignal::new(String::new());
    let result_ok = RwSignal::new(false);

    // What a save would store, from the fields as they are.
    let draft = move || NotificationsDraft {
        mqtt_host: mqtt_host.get(),
        mqtt_port: mqtt_port.get(),
        mqtt_tls: mqtt_tls.get(),
        mqtt_username: mqtt_username.get(),
        mqtt_password: mqtt_password.get(),
        mqtt_discovery_prefix: mqtt_discovery_prefix.get(),
        mqtt_publish_enabled: mqtt_publish_enabled.get(),
        ntfy_base_url: ntfy_base_url.get().trim().to_string(),
        ntfy_topic: ntfy_topic.get().trim().to_string(),
        ntfy_token: token_to_send(
            &ntfy_token.get(),
            ntfy_token_saved.get(),
            ntfy_token_removing.get() || ntfy_moved.get(),
        ),
        slack_webhook: slack_webhook.get().trim().to_string(),
        web_push_enabled: web_push_enabled.get(),
        daily_outlook_enabled: daily_outlook_enabled.get(),
        daily_outlook_time: daily_outlook_time.get(),
    };
    // Two text fields sit beside a password field, as in a login (`ByHand`).
    let topic_hand = ByHand::new();
    let broker_hand = ByHand::new();

    // The form as it was loaded or last saved; None until it has loaded.
    let saved = RwSignal::new(None::<NotificationsDraft>);
    // The same as it was read from the settings: what the next save compares
    // the settings with.
    let seen = RwSignal::new(None::<NotificationsDraft>);
    let channels_unsaved = Memo::new(move |_| saved.get().is_some_and(|saved| saved != draft()));
    let unsaved = Memo::new(move |_| channels_unsaved.get() || device.unsaved());

    // Both parts as they stand, and a count of their changes for the bar.
    let form = Memo::new(move |_| (draft(), device.choices()));
    let edits = Memo::new(move |n: Option<&u32>| {
        form.track();
        n.map_or(0, |n| n.wrapping_add(1))
    });
    // The last save's failure, with the form it was about. It goes with the
    // next change: the sentence no longer describes what is on the page.
    let failed = RwSignal::new(
        None::<(
            (NotificationsDraft, PushPreferences),
            Refused<NotificationsDraft>,
        )>,
    );
    Effect::new(move |_| {
        let now = form.get();
        if failed.with(|f| f.as_ref().is_some_and(|(then, _)| *then != now)) {
            failed.set(None);
        }
    });
    let problem = Signal::derive(move || failed.get().map(|(_, no)| no.why).unwrap_or_default());
    let behind = Signal::derive(move || {
        failed.with(|f| f.as_ref().is_some_and(|(_, no)| no.current.is_some()))
    });
    let fill = move |d: NotificationsDraft| {
        mqtt_host.set(d.mqtt_host);
        mqtt_port.set(d.mqtt_port);
        mqtt_tls.set(d.mqtt_tls);
        mqtt_username.set(d.mqtt_username);
        mqtt_password.set(d.mqtt_password);
        mqtt_discovery_prefix.set(d.mqtt_discovery_prefix);
        mqtt_publish_enabled.set(d.mqtt_publish_enabled);
        ntfy_saved_url.set(d.ntfy_base_url.clone());
        ntfy_base_url.set(d.ntfy_base_url);
        ntfy_topic.set(d.ntfy_topic);
        ntfy_token.set(String::new());
        ntfy_token_saved.set(d.ntfy_token);
        ntfy_token_removing.set(false);
        slack_webhook.set(d.slack_webhook);
        web_push_enabled.set(d.web_push_enabled);
        daily_outlook_enabled.set(d.daily_outlook_enabled);
        daily_outlook_time.set(d.daily_outlook_time);
    };
    // After a refusal: the page goes on from the channels as they are now. The
    // answer is the same with what was typed here on top.
    let catch_up = move || {
        let current = failed.get_untracked()?.1.current?;
        fill(current.stored.clone());
        saved.set(Some(untrack(draft)));
        seen.set(Some(current.stored));
        Some(current.with_mine)
    };
    let on_discard = Callback::new(move |()| {
        catch_up();
        failed.set(None);
        device.discard();
        let Some(d) = saved.get_untracked() else {
            return;
        };
        fill(d);
        ntfy_url_left.set(false);
        slack_url_left.set(false);
        // A test's result described the values that are gone.
        ntfy_edits.update(|n| *n += 1);
        slack_edits.update(|n| *n += 1);
    });

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            wasm_bindgen_futures::spawn_local(async move {
                let answer = crate::components::config_client::get_config().await;
                // The page may be gone by now, and reading a field of a page
                // that is gone stops the whole app.
                if saved.is_disposed() {
                    return;
                }
                match answer {
                    Ok(cfg) => {
                        let d = notifications_of(&cfg);
                        fill(d.clone());
                        saved.set(Some(untrack(draft)));
                        seen.set(Some(d));
                        channels_loaded.set(true);
                    }
                    Err(e) => {
                        result_msg.set(e);
                        result_ok.set(false);
                    }
                }
            });
        });
    }

    #[cfg(feature = "hydrate")]
    let toasts = crate::components::ui::use_toast();
    let on_save = Callback::new(move |()| {
        if saving.get_untracked() {
            return;
        }
        let removing = ntfy_token_removing.get_untracked();
        if let Some(mine) = catch_up() {
            // The stored address and token are the ones loaded just now; what
            // was typed about them counts as typed. A token goes when its
            // address was changed here, or when "Remove token" was pressed.
            let (url, token) = (
                ntfy_saved_url.get_untracked(),
                ntfy_token_saved.get_untracked(),
            );
            let typed = mine.ntfy_token.clone().filter(|t| t != SAVED_SECRET);
            let removing = removing && token.is_some();
            fill(mine);
            ntfy_saved_url.set(url);
            ntfy_token_saved.set(token);
            ntfy_token.set(typed.unwrap_or_default());
            ntfy_token_removing.set(removing && !ntfy_moved.get_untracked());
            failed.set(None);
            return;
        }
        failed.set(None);
        let choices = untrack(|| device.unsaved().then(|| device.choices()));
        let channels = untrack(|| channels_unsaved.get().then(draft));
        let bad_address =
            channels.is_some() && (ntfy_url_bad.get_untracked() || slack_url_bad.get_untracked());
        if bad_address {
            ntfy_url_left.set(true);
            slack_url_left.set(true);
        }
        #[cfg(feature = "hydrate")]
        {
            saving.set(true);
            // Without an address and a topic the whole ntfy entry goes.
            let token_kept = channels.as_ref().is_some_and(|d| {
                d.ntfy_token.is_some() && !d.ntfy_base_url.is_empty() && !d.ntfy_topic.is_empty()
            });
            let dropped = ntfy_moved.get_untracked() && ntfy_token_saved.get_untracked().is_some();
            let saved_url = channels.as_ref().map(|d| d.ntfy_base_url.clone());
            let before = seen.get_untracked();
            // The fields wait for the answer, so what was typed is what is sent.
            let typed = move || (!saved.is_disposed()).then(|| untrack(draft));
            wasm_bindgen_futures::spawn_local(async move {
                // Each part that changed is saved, whatever becomes of the other.
                let (device_saved, channels_saved) = futures::future::join(
                    async {
                        match choices {
                            Some(c) => Some(super::pwa_notifications::save_device(c).await),
                            None => None,
                        }
                    },
                    async {
                        match channels {
                            Some(_) if bad_address => Some(Err(Refused::from(
                                "Correct the address marked above.".to_string(),
                            ))),
                            Some(d) => {
                                let before = before.unwrap_or_else(|| d.clone());
                                let (read, write) = (notifications_of, write_notifications);
                                let whole = Some(every_channel as Whole<NotificationsDraft>);
                                let saved = save_form(&before, &d, read, write, whole, typed);
                                Some(saved.await)
                            }
                            None => None,
                        }
                    },
                )
                .await;
                // As above: nothing of a page that is gone may be read.
                if saved.is_disposed() {
                    return;
                }
                let device_saved = device_saved.map(|answer| answer.map(|p| device.stored(p)));
                let mut current = None;
                let channels_saved = match channels_saved {
                    Some(Ok(stored)) => {
                        ntfy_token_dropped.set(dropped && !token_kept);
                        ntfy_saved_url.set(saved_url.unwrap_or_default());
                        ntfy_token.set(String::new());
                        ntfy_token_saved.set(token_kept.then(|| SAVED_SECRET.to_string()));
                        ntfy_token_removing.set(false);
                        // Another channel was changed somewhere else.
                        if let Some(form) = stored.show {
                            fill(form);
                        }
                        saved.set(Some(untrack(draft)));
                        seen.set(Some(stored.form));
                        server_revision.update(|n| *n += 1);
                        Some(Ok(()))
                    }
                    Some(Err(refused)) => {
                        current = refused.current;
                        Some(Err(if current.is_some() {
                            "They were changed somewhere else. What you typed is still here.".into()
                        } else {
                            refused.why
                        }))
                    }
                    None => None,
                };
                match not_saved(device_saved, channels_saved) {
                    Some(why) => {
                        failed.set(Some((form.get_untracked(), Refused { why, current })));
                    }
                    None => toasts.success(crate::voice::SAVED_LIVE),
                }
                saving.set(false);
            });
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = choices;
    });

    let on_if = |on: bool| if on { Channel::On } else { Channel::Off };
    let web_push_state = Signal::derive(move || on_if(web_push_enabled.get()));
    let outlook_state = Signal::derive(move || on_if(daily_outlook_enabled.get()));
    let ntfy_state = Signal::derive(move || {
        if ntfy_base_url.get().trim().is_empty() || ntfy_topic.get().trim().is_empty() {
            Channel::NotSetUp
        } else {
            Channel::On
        }
    });
    let slack_state = Signal::derive(move || {
        if slack_webhook.get().trim().is_empty() {
            Channel::NotSetUp
        } else {
            Channel::On
        }
    });
    let mqtt_state = Signal::derive(move || {
        if mqtt_host.get().is_empty() {
            Channel::NotSetUp
        } else {
            on_if(mqtt_publish_enabled.get())
        }
    });

    let ntfy_blocked = Signal::derive(move || {
        if ntfy_base_url.get().trim().is_empty() || ntfy_topic.get().trim().is_empty() {
            Some("Enter a base URL and a topic to send a test.")
        } else if ntfy_url_bad.get() {
            Some("Correct the base URL to send a test.")
        } else {
            None
        }
    });
    let slack_blocked = Signal::derive(move || {
        if slack_webhook.get().trim().is_empty() {
            Some("Enter a webhook URL to send a test.")
        } else if slack_url_bad.get() {
            Some("Correct the webhook URL to send a test.")
        } else {
            None
        }
    });
    let ntfy_test = Callback::new(move |()| {
        serde_json::json!({
            "channel": "ntfy",
            "ntfy": {
                "base_url": ntfy_base_url.get_untracked().trim(),
                "topic": ntfy_topic.get_untracked().trim(),
                "auth_token": token_to_send(
                    &ntfy_token.get_untracked(),
                    ntfy_token_saved.get_untracked(),
                    ntfy_token_removing.get_untracked() || ntfy_moved.get_untracked(),
                ),
            },
        })
    });
    let slack_test = Callback::new(move |()| {
        serde_json::json!({
            "channel": "slack",
            "slack": { "webhook_url": slack_webhook.get_untracked().trim() },
        })
    });

    view! {
        <SettingsPage
            title="Notifications"
            help="notifications"
            intro="Choose what reaches this device and when."
        >
            // What this device may do is asked of the browser, and the answer
            // changes how much stands above the shared channels.
            <Show when=move || !device_known.get()><SkeletonRows count=5/></Show>
            <div class="notify-page" class:is-waiting=move || !device_known.get()>
            <super::pwa_notifications::PwaNotifications
                known=device_known
                server_revision=server_revision
                form=device
                unsaved=unsaved
                saving=saving
            />

            <header class="notify-shared__head">
                <h2>"The whole installation"</h2>
                <p class="settings-page__subtitle">"These channels serve everyone who uses this LocalSky."</p>
            </header>
            <fieldset class="notify-shared pwa-preferences__fields" disabled=move || !channels_loaded.get() || saving.get()>
            <legend class="sr-only">"Shared channel settings"</legend>
            <Panel title="Push to phones and browsers".to_string() badge=state_badge(channels_loaded, web_push_state)>
                <Toggle
                    checked=web_push_enabled
                    label="Send push alerts".to_string()
                    helptext="Off pauses every connected device; their choices are kept.".to_string()
                />
            </Panel>

            <Panel title="ntfy".to_string() badge=state_badge(channels_loaded, ntfy_state)>
                <div class="grid settings-field-grid">
                    <FormField
                        label="Base URL".to_string()
                        helptext="e.g. https://ntfy.sh, or your self-hosted instance.".to_string()
                        error=Signal::derive(move || (ntfy_url_left.get() && ntfy_url_bad.get())
                            .then(|| "Enter the full address, starting with http:// or https://.".to_string()))
                    >
                        <input
                            type="url"
                            class="ui-input"
                            placeholder="https://ntfy.sh"
                            prop:value=move || ntfy_base_url.get()
                            on:input=move |ev| {
                                ntfy_url_left.set(false);
                                ntfy_base_url.set(event_target_value(&ev));
                                ntfy_edits.update(|n| *n += 1);
                            }
                            on:blur=move |_| ntfy_url_left.set(true)
                        />
                    </FormField>
                    <FormField
                        label="Topic".to_string()
                        helptext="Pick something unique; ntfy topics are public by default.".to_string()
                        error=Signal::derive(|| None::<String>)
                    >
                        <input
                            type="text"
                            class="ui-input"
                            name="ntfy-topic"
                            autocomplete="off"
                            prop:value=move || ntfy_topic.get()
                            on:pointerdown=move |ev| topic_hand.used(&ev)
                            on:keydown=move |ev| { if ev.key() != "Tab" { topic_hand.used(&ev) } }
                            on:input=move |ev| {
                                if let Some(v) = topic_hand.entered(&ev, &ntfy_topic.get_untracked()) {
                                    ntfy_topic.set(v);
                                    ntfy_edits.update(|n| *n += 1);
                                }
                            }
                        />
                    </FormField>
                </div>
                // A grid of its own: the rows of one grid share a height, and
                // this field is taller while a token is saved.
                <div class="grid settings-field-grid">
                    <FormField
                        label="Access token (optional)".to_string()
                        error=Signal::derive(|| None::<String>)
                    >
                        <SecretInput
                            value=ntfy_token
                            autocomplete="new-password"
                            by_hand=true
                            on_input=Callback::new(move |v: String| {
                                ntfy_token.set(v);
                                ntfy_edits.update(|n| *n += 1);
                            })
                        />
                        <Show when=move || {
                            (ntfy_token_saved.get().is_some() || ntfy_token_dropped.get())
                                && ntfy_token.get().is_empty()
                        }>
                            <div class="notify-token">
                                <p class="ui-form-field__helptext" aria-live="polite">
                                    {move || if ntfy_token_saved.get().is_none() {
                                        "The saved token was removed because the address changed. Enter it again for the new server."
                                    } else if ntfy_moved.get() {
                                        "The saved token is removed when you save, because the address changed. Enter it again for the new server."
                                    } else if ntfy_token_removing.get() {
                                        "The saved token is removed when you save."
                                    } else {
                                        "A token is saved. Type a new one to replace it."
                                    }}
                                </p>
                                <Show when=move || ntfy_token_saved.get().is_some() && !ntfy_moved.get()>
                                    <Button
                                        variant="ghost"
                                        on_click=Callback::new(move |_| {
                                            ntfy_token_removing.update(|r| *r = !*r);
                                            ntfy_edits.update(|n| *n += 1);
                                        })
                                    >
                                        {move || if ntfy_token_removing.get() { "Keep token" } else { "Remove token" }}
                                    </Button>
                                </Show>
                            </div>
                        </Show>
                    </FormField>
                </div>
                <NotificationTest
                    channel="ntfy"
                    app="ntfy"
                    blocked=ntfy_blocked
                    edits=ntfy_edits
                    payload=ntfy_test
                />
            </Panel>

            <Panel title="Slack".to_string() badge=state_badge(channels_loaded, slack_state)>
                <div class="grid settings-field-grid">
                    <FormField
                        label="Incoming webhook URL".to_string()
                        helptext="Slack makes one under Apps, Incoming Webhooks. Blank turns Slack off.".to_string()
                        error=Signal::derive(move || (slack_url_left.get() && slack_url_bad.get())
                            .then(|| "Paste the whole URL, starting with https://.".to_string()))
                    >
                        <input
                            type="url"
                            class="ui-input"
                            placeholder="https://hooks.slack.com/services/..."
                            prop:value=move || slack_webhook.get()
                            on:input=move |ev| {
                                slack_url_left.set(false);
                                slack_webhook.set(event_target_value(&ev));
                                slack_edits.update(|n| *n += 1);
                            }
                            on:blur=move |_| slack_url_left.set(true)
                        />
                    </FormField>
                </div>
                <NotificationTest
                    channel="slack"
                    app="Slack"
                    blocked=slack_blocked
                    edits=slack_edits
                    payload=slack_test
                />
            </Panel>

            <Panel title="Home Assistant over MQTT".to_string() badge=state_badge(channels_loaded, mqtt_state)>
                <div class="grid settings-field-grid">
                    <FormField
                        label="Broker host".to_string()
                        helptext="Blank turns MQTT off.".to_string()
                        error=Signal::derive(|| None::<String>)
                    >
                        <input
                            type="text"
                            class="ui-input"
                            placeholder="broker.local"
                            prop:value=move || mqtt_host.get()
                            on:input=move |ev| mqtt_host.set(event_target_value(&ev))
                        />
                    </FormField>

                    <FormField
                        label="Port".to_string()
                        helptext="Usually 1883, or 8883 for an encrypted connection.".to_string()
                        error=Signal::derive(|| None::<String>)
                    >
                        <input
                            type="number"
                            class="ui-input"
                            min="1"
                            max="65535"
                            prop:value=move || mqtt_port.get().to_string()
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<u16>() {
                                    mqtt_port.set(v);
                                }
                            }
                        />
                    </FormField>

                    <FormField
                        label="Username".to_string()
                        helptext="Only if your broker asks for one.".to_string()
                        error=Signal::derive(|| None::<String>)
                    >
                        <input
                            type="text"
                            class="ui-input"
                            name="mqtt-connect-as"
                            autocomplete="off"
                            prop:value=move || mqtt_username.get()
                            on:pointerdown=move |ev| broker_hand.used(&ev)
                            on:keydown=move |ev| { if ev.key() != "Tab" { broker_hand.used(&ev) } }
                            on:input=move |ev| {
                                if let Some(v) = broker_hand.entered(&ev, &mqtt_username.get_untracked()) {
                                    mqtt_username.set(v);
                                }
                            }
                        />
                    </FormField>

                    <FormField
                        label="Password".to_string()
                        error=Signal::derive(|| None::<String>)
                    >
                        <SecretInput
                            value=mqtt_password
                            autocomplete="new-password"
                            name="mqtt-connect-secret"
                            by_hand=true
                            on_input=Callback::new(move |v: String| mqtt_password.set(v))
                        />
                    </FormField>

                    <FormField
                        label="Discovery prefix".to_string()
                        helptext="The one set in Home Assistant, usually homeassistant.".to_string()
                        error=Signal::derive(|| None::<String>)
                    >
                        <input
                            type="text"
                            class="ui-input"
                            prop:value=move || mqtt_discovery_prefix.get()
                            on:input=move |ev| mqtt_discovery_prefix.set(event_target_value(&ev))
                        />
                    </FormField>
                </div>

                <Toggle
                    checked=mqtt_tls
                    label="Encrypted connection (TLS)".to_string()
                    helptext="The broker's certificate must come from a public authority or your own, set with LOCALSKY_EXTRA_CA_CERTS.".to_string()
                />
                <Toggle
                    checked=mqtt_publish_enabled
                    label="Publish discovery + state".to_string()
                    helptext="Off stops the sensors in Home Assistant and keeps the broker.".to_string()
                />
            </Panel>

            <Panel title="Daily outlook for ntfy and Slack".to_string() badge=state_badge(channels_loaded, outlook_state)>
                <Toggle
                    checked=daily_outlook_enabled
                    label="Daily outlook for ntfy and Slack".to_string()
                    helptext="One summary a day; forecast changes stay in the app.".to_string()
                />
                <div class="grid settings-field-grid">
                    <FormField
                        label="Summary time".to_string()
                        helptext="In the time zone under Settings, Location.".to_string()
                        error=Signal::derive(|| None::<String>)
                    >
                        <input type="time" class="ui-input" aria-label="Summary time"
                            prop:value=move || daily_outlook_time.get()
                            disabled=move || !daily_outlook_enabled.get()
                            on:input=move |ev| daily_outlook_time.set(event_target_value(&ev))
                        />
                    </FormField>
                </div>
                <p class="settings-page__subtitle">"Each connected device chooses its own outlook under This device."</p>
            </Panel>
            </fieldset>
            </div>
            // A load that failed shows here; what stopped a save, in the bar.
            <SettingsResult result_msg=result_msg result_ok=result_ok/>
            <SaveBar visible=unsaved saving=saving edits=edits problem=problem behind=behind on_save=on_save on_discard=on_discard/>
        </SettingsPage>
    }
}

#[derive(Clone, Default, PartialEq)]
#[cfg_attr(test, derive(Debug))]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
struct NotificationsDraft {
    mqtt_host: String,
    mqtt_port: u16,
    mqtt_tls: bool,
    mqtt_username: String,
    mqtt_password: String,
    mqtt_discovery_prefix: String,
    mqtt_publish_enabled: bool,
    ntfy_base_url: String,
    ntfy_topic: String,
    /// The placeholder for a stored token, a typed one, or none.
    ntfy_token: Option<String>,
    slack_webhook: String,
    web_push_enabled: bool,
    daily_outlook_enabled: bool,
    daily_outlook_time: String,
}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn notifications_of(cfg: &serde_json::Value) -> NotificationsDraft {
    let n = cfg
        .get("notifications")
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    let mqtt = n.get("mqtt").cloned().unwrap_or(serde_json::Value::Null);
    let ntfy = n.get("ntfy").cloned().unwrap_or(serde_json::Value::Null);
    let slack = n.get("slack").cloned().unwrap_or(serde_json::Value::Null);

    NotificationsDraft {
        mqtt_host: get_str(&mqtt, "host").to_string(),
        mqtt_port: mqtt.get("port").and_then(|v| v.as_u64()).unwrap_or(1883) as u16,
        mqtt_tls: mqtt.get("tls").and_then(|v| v.as_bool()).unwrap_or(false),
        mqtt_username: get_str(&mqtt, "username").to_string(),
        mqtt_password: get_str(&mqtt, "password").to_string(),
        mqtt_discovery_prefix: if mqtt.get("discovery_prefix").is_some() {
            get_str(&mqtt, "discovery_prefix").to_string()
        } else {
            "homeassistant".to_string()
        },
        mqtt_publish_enabled: mqtt
            .get("publish_enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        ntfy_base_url: get_str(&ntfy, "base_url").to_string(),
        ntfy_topic: get_str(&ntfy, "topic").to_string(),
        ntfy_token: Some(get_str(&ntfy, "auth_token").to_string()).filter(|t| !t.is_empty()),
        slack_webhook: get_str(&slack, "webhook_url").to_string(),
        web_push_enabled: n
            .get("web_push_enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        daily_outlook_enabled: n
            .get("daily_outlook")
            .and_then(|d| d.get("enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        daily_outlook_time: n
            .get("daily_outlook")
            .and_then(|d| d.get("time"))
            .and_then(|v| v.as_str())
            .unwrap_or("09:00")
            .to_string(),
    }
}

fn get_str<'a>(v: &'a serde_json::Value, key: &str) -> &'a str {
    v.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

/// Every field of the form in its place in a config document, a channel
/// without an address too.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn every_channel(cfg: &mut serde_json::Value, d: &NotificationsDraft) {
    let or_none = |text: &String| Some(text.clone()).filter(|t| !t.is_empty());
    let n = |of: &str| cfg.pointer(&format!("/notifications/{of}")).cloned();
    let notifications = serde_json::json!({
        "daily_outlook": { "enabled": d.daily_outlook_enabled, "time": d.daily_outlook_time },
        "web_push_enabled": d.web_push_enabled,
        "mqtt": {
            "host": d.mqtt_host,
            "port": d.mqtt_port,
            "tls": d.mqtt_tls,
            "username": or_none(&d.mqtt_username),
            "password": or_none(&d.mqtt_password),
            "discovery_prefix": d.mqtt_discovery_prefix,
            "publish_enabled": d.mqtt_publish_enabled,
            "subscribe_enabled": n("mqtt/subscribe_enabled").unwrap_or(false.into()),
        },
        "ntfy": {
            "base_url": d.ntfy_base_url,
            "topic": d.ntfy_topic,
            "auth_token": d.ntfy_token,
        },
        "slack": { "webhook_url": d.slack_webhook },
        // web_push retained from existing config if present; otherwise null.
        // VAPID keypair config is operator-side env/file, not editable here.
        "web_push": n("web_push"),
    });
    cfg["notifications"] = notifications;
}

/// Put the channels back into a config document. One without its address is
/// not set up, and the settings have nothing of it.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn write_notifications(cfg: &mut serde_json::Value, d: NotificationsDraft) -> Result<(), String> {
    let outlook = crate::config::schema::DailyOutlook {
        enabled: d.daily_outlook_enabled,
        time: d.daily_outlook_time.clone(),
    };
    // Checked before anything is changed.
    if outlook.minute_of_day().is_none() {
        return Err("Choose a valid summary time.".into());
    }

    every_channel(cfg, &d);
    for (channel, not_set_up) in [
        ("mqtt", d.mqtt_host.is_empty()),
        (
            "ntfy",
            d.ntfy_base_url.is_empty() || d.ntfy_topic.is_empty(),
        ),
        ("slack", d.slack_webhook.is_empty()),
    ] {
        if not_set_up {
            cfg["notifications"][channel] = serde_json::Value::Null;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::settings::page::on_top;

    fn stored(d: &NotificationsDraft) -> serde_json::Value {
        let mut cfg = serde_json::json!({});
        write_notifications(&mut cfg, d.clone()).unwrap();
        cfg
    }

    /// The form after somebody else saved `now`, with what was typed on top.
    fn shown(
        now: &NotificationsDraft,
        seen: &NotificationsDraft,
        typed: &NotificationsDraft,
    ) -> NotificationsDraft {
        on_top(
            &stored(now),
            (seen, typed),
            &notifications_of,
            &write_notifications,
            Some(every_channel),
        )
    }

    fn form() -> NotificationsDraft {
        NotificationsDraft {
            mqtt_host: "broker.example".into(),
            mqtt_port: 1883,
            mqtt_username: "yard".into(),
            mqtt_password: SAVED_SECRET.into(),
            mqtt_discovery_prefix: "homeassistant".into(),
            ntfy_base_url: "https://old.example".into(),
            ntfy_topic: "yard".into(),
            ntfy_token: Some(SAVED_SECRET.into()),
            daily_outlook_time: "09:00".into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_form_holds_the_current_channels_with_only_what_was_typed() {
        let seen = form();
        assert_eq!(notifications_of(&stored(&seen)), seen);

        // Another ntfy server and another broker, with a topic and a prefix
        // typed here.
        let now = NotificationsDraft {
            mqtt_host: "other.example".into(),
            mqtt_port: 8883,
            mqtt_tls: true,
            ntfy_base_url: "https://new.example".into(),
            ..form()
        };
        let mut typed = form();
        typed.ntfy_topic = "garden".into();
        typed.mqtt_discovery_prefix = "ha".into();
        let want = NotificationsDraft {
            ntfy_topic: "garden".into(),
            mqtt_discovery_prefix: "ha".into(),
            ..now.clone()
        };
        assert_eq!(shown(&now, &seen, &typed), want);
    }

    /// A channel that somebody else turned off stays off, and an address
    /// without its topic is still in its field.
    #[test]
    fn a_channel_that_is_not_complete_keeps_what_was_typed() {
        let seen = form();
        let mut now = form();
        now.mqtt_host.clear();
        let mut typed = form();
        typed.mqtt_discovery_prefix = "ha".into();
        let there = shown(&now, &seen, &typed);
        assert_eq!(there.mqtt_host, "");
        assert_eq!(there.mqtt_discovery_prefix, "ha");
        assert!(stored(&there)["notifications"]["mqtt"].is_null());

        let mut seen = form();
        (seen.ntfy_base_url, seen.ntfy_topic, seen.ntfy_token) = Default::default();
        let now = NotificationsDraft {
            slack_webhook: SAVED_SECRET.into(),
            ..seen.clone()
        };
        let mut typed = seen.clone();
        typed.ntfy_base_url = "https://ntfy.example".into();
        let there = shown(&now, &seen, &typed);
        assert_eq!(there.ntfy_base_url, "https://ntfy.example");
        assert_eq!(there.slack_webhook, SAVED_SECRET);
    }

    #[test]
    fn the_bar_names_the_part_that_failed_and_why() {
        let failed = |why: &str| Some(Err(why.to_string()));
        assert_eq!(not_saved(None, None), None);
        assert_eq!(not_saved(Some(Ok(())), Some(Ok(()))), None);
        assert_eq!(not_saved(None, Some(Ok(()))), None);
        assert_eq!(
            not_saved(Some(Ok(())), failed("Not saved: the broker port is 0")).as_deref(),
            Some("This device's choices were saved. The shared channels were not: the broker port is 0.")
        );
        assert_eq!(
            not_saved(failed("Storage is unavailable."), Some(Ok(()))).as_deref(),
            Some("The shared channels were saved. This device's choices were not: Storage is unavailable.")
        );
        assert_eq!(
            not_saved(None, failed("Correct the address marked above.")).as_deref(),
            Some("The shared channels were not saved: Correct the address marked above.")
        );
        assert_eq!(
            not_saved(failed("One"), failed("Two")).as_deref(),
            Some("This device's choices were not saved: One. The shared channels were not saved: Two.")
        );
    }
}
