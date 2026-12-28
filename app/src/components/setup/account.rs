// AccountStep. Create the owner account during first-run setup. The
// account posts to /api/auth/setup immediately (identity lives in
// SQLite, not the draft, so the password never touches the draft file);
// the session cookie comes back with the response, and the wizard apply
// then persists auth.mode = "required". Skipping leaves auth disabled,
// the right call behind a reverse proxy or on an isolated LAN.

use leptos::prelude::*;

use crate::components::setup::shell::SetupFooter;
use crate::components::ui::{Button, FormField, Panel, SecretInput};

#[component]
pub fn AccountStep() -> impl IntoView {
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let confirm = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let msg = RwSignal::new(String::new());
    let ok = RwSignal::new(false);
    // The deciding question: "" = unanswered, "external" = LocalSky is opened
    // from outside the home network too (offer the account), "lan" = only from
    // inside it. Local to the page: it decides what the step shows.
    let access = RwSignal::new(String::new());
    // Whether an account already exists (created earlier this wizard run
    // or this is a re-run). Hydrate-only probe of /api/auth/status.
    let already = RwSignal::new(false);
    #[cfg(feature = "hydrate")]
    let conn = crate::components::connection::use_conn_state();

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            if let Ok(resp) = gloo_net::http::Request::get("/api/auth/status")
                .send()
                .await
            {
                if let Ok(v) = resp.json::<serde_json::Value>().await {
                    if v.get("setup_complete").and_then(|b| b.as_bool()) == Some(true) {
                        already.set(true);
                    }
                }
            }
        });
    });

    let pw_error = Signal::derive(move || {
        let p = password.get();
        let c = confirm.get();
        if !p.is_empty() && p.len() < 8 {
            Some("at least 8 characters".to_string())
        } else if !c.is_empty() && c != p {
            Some("passwords do not match".to_string())
        } else {
            None
        }
    });

    let on_create = move |_| {
        if busy.get_untracked() {
            return;
        }
        let u = username.get_untracked().trim().to_string();
        let p = password.get_untracked();
        if u.is_empty() || p.len() < 8 || p != confirm.get_untracked() {
            ok.set(false);
            msg.set("Pick a username and matching password (8+ characters).".into());
            return;
        }
        busy.set(true);
        msg.set(String::new());
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            let result = async {
                let resp = gloo_net::http::Request::post("/api/auth/setup")
                    .json(&serde_json::json!({ "username": u, "password": p }))
                    .map_err(|e| e.to_string())?
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                if resp.ok() {
                    Ok(())
                } else {
                    let v = resp
                        .json::<serde_json::Value>()
                        .await
                        .unwrap_or(serde_json::Value::Null);
                    Err(v
                        .get("error")
                        .and_then(|e| e.as_str())
                        .unwrap_or("account creation failed")
                        .to_string())
                }
            }
            .await;
            match result {
                Ok(()) => {
                    ok.set(true);
                    already.set(true);
                    if let Some(conn) = conn {
                        conn.signed_out.set(false);
                    }
                    msg.set("Account created and you are signed in on this browser.".into());
                }
                Err(e) => {
                    ok.set(false);
                    msg.set(e);
                }
            }
            busy.set(false);
        });
        #[cfg(not(feature = "hydrate"))]
        {
            let _ = (u, p);
            busy.set(false);
        }
    };

    view! {
        <div class="setup-step">
            <h2 class="setup-step__title">"Protect this LocalSky "<span class="setup-step__optional">"optional"</span></h2>
            <p class="setup-step__body">
                "With a login, only you can open LocalSky. You need one if you open it from outside your home."
            </p>

            {move || (!already.get()).then(|| view! {
                <Panel title="How will you reach LocalSky?".to_string()>
                    <div class="setup-access-choice" role="radiogroup" aria-label="How will you reach LocalSky?">
                        <label class:u-touch-row-top=true>
                            <input
                                type="radio"
                                name="access-context"
                                prop:checked=move || access.get() == "external"
                                on:input=move |_| access.set("external".into())
                            />
                            <span>
                                <strong>"From outside my home network"</strong>
                                <span class="setup-step__hint" style="display:block">
                                    "For example on your phone when you are out. Create a login."
                                </span>
                            </span>
                        </label>
                        <label class:u-touch-row-top=true>
                            <input
                                type="radio"
                                name="access-context"
                                prop:checked=move || access.get() == "lan"
                                on:input=move |_| access.set("lan".into())
                            />
                            <span>
                                <strong>"Only on my home network"</strong>
                                <span class="setup-step__hint" style="display:block">
                                    "No login needed. You can add one later in Settings."
                                </span>
                            </span>
                        </label>
                    </div>
                </Panel>
            })}

            {move || if already.get() {
                view! {
                    <Panel title="Account ready".to_string()>
                        <p class="setup-step__body" class:u-mb0=true>
                            "LocalSky asks for this login once setup is finished."
                        </p>
                    </Panel>
                }.into_any()
            } else if access.get() != "external" {
                ().into_any()
            } else {
                view! {
                    <Panel title="Create the owner account".to_string()>
                        <FormField
                            label="Username".to_string()
                            helptext="The only account for now.".to_string()
                            error=Signal::derive(|| None::<String>)
                        >
                            <input
                                type="text"
                                class="ui-input"
                                autocomplete="username"
                                prop:value=move || username.get()
                                on:input=move |ev| username.set(event_target_value(&ev))
                            />
                        </FormField>
                        <FormField
                            label="Password".to_string()
                            helptext="At least 8 characters.".to_string()
                            error=pw_error
                        >
                            <SecretInput
                                value=password
                                autocomplete="new-password"
                                on_input=Callback::new(move |v: String| password.set(v))
                            />
                        </FormField>
                        <FormField
                            label="Confirm password".to_string()
                            helptext="".to_string()
                            error=Signal::derive(|| None::<String>)
                        >
                            <SecretInput
                                value=confirm
                                autocomplete="new-password"
                                on_input=Callback::new(move |v: String| confirm.set(v))
                            />
                        </FormField>
                        <div class="settings-form-actions" class:u-justify-start=true>
                            <Button
                                variant="secondary"
                                disabled=Signal::derive(move || busy.get())
                                on_click=Callback::new(on_create)
                            >
                                {move || if busy.get() { "Creating…" } else { "Create account" }}
                            </Button>
                        </div>
                    </Panel>
                }.into_any()
            }}

            {move || {
                let m = msg.get();
                (!m.is_empty()).then(|| {
                    let cls = if ok.get() { "setup-test-result is-ok" } else { "setup-test-result is-err" };
                    view! { <p class=cls class:u-pl0=true>{m}</p> }
                })
            }}

            <SetupFooter step="account"/>
        </div>
    }
}
