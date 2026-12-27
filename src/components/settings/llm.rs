// SettingsLlm. Edit cfg.llm. Loads + saves via /api/config.

use leptos::prelude::*;

use super::page::{FormDraft, SettingsPage};
use crate::components::settings_ui::SettingsLoadError;
use crate::components::ui::{FormField, Panel, SecretInput, SegmentedControl};

#[component]
pub fn SettingsLlm() -> impl IntoView {
    let provider = RwSignal::new("auto".to_string());
    let base_url = RwSignal::new(String::new());
    let model = RwSignal::new(String::new());
    let api_key = RwSignal::new(String::new());
    let timeout_s = RwSignal::new(20u32);

    let load_error = RwSignal::new(None::<String>);
    let load_retry = RwSignal::new(0u32);
    let form = FormDraft::new(move || LlmDraft {
        provider: provider.get(),
        base_url: base_url.get(),
        model: model.get(),
        api_key: api_key.get(),
        timeout_s: timeout_s.get(),
    })
    .whole(every_field);
    let fill = move |d: LlmDraft| {
        provider.set(d.provider);
        base_url.set(d.base_url);
        model.set(d.model);
        api_key.set(d.api_key);
        timeout_s.set(d.timeout_s);
    };

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            let _ = load_retry.get();
            wasm_bindgen_futures::spawn_local(async move {
                match crate::components::config_client::get_config().await {
                    Ok(cfg) => {
                        let d = draft_from(&cfg);
                        fill(d.clone());
                        form.loaded(d);
                        load_error.set(None);
                    }
                    Err(e) => load_error.set(Some(e)),
                }
            });
        });
    }

    let show_url = move || {
        matches!(
            provider.get().as_str(),
            "openai_compat" | "ollama" | "llamacpp"
        )
    };
    let show_model = move || {
        matches!(
            provider.get().as_str(),
            "ollama" | "openai_compat" | "llamacpp"
        )
    };
    let show_key = move || provider.get() == "openai_compat";

    // What the choice means as it stands.
    let meaning = move || match provider.get().as_str() {
        "none" => "Verdicts still show, without the explanation in plain words.".to_string(),
        "auto" => "Finds Ollama or llama.cpp on this machine by itself; nothing else to set up."
            .to_string(),
        "ollama" => "Explains verdicts through your Ollama server.".to_string(),
        "llamacpp" => "Explains verdicts through your llama.cpp server.".to_string(),
        "openai_compat" => "Explains verdicts through an OpenAI-compatible endpoint.".to_string(),
        _ => "Configured.".to_string(),
    };

    let on_save = Callback::new(move |()| {
        #[cfg(feature = "hydrate")]
        form.save(fill, draft_from, write_llm, |_| crate::voice::SAVED_LIVE);
    });

    view! {
        <SettingsPage
            title="AI explanations"
            help="llm"
            intro="Optional: a language model on your network explains each watering decision in plain words and never makes one."
        >
            // With the saved choice unknown, a form that shows "Auto" would
            // offer to save that over it.
            <Show
                when=move || load_error.get().is_none()
                fallback=move || view! { <SettingsLoadError error=load_error retry=load_retry/> }
            >
            <Panel title="Provider">
                <SegmentedControl
                    value=provider
                    options=vec![
                        ("auto".into(), "Auto".into()),
                        ("ollama".into(), "Ollama".into()),
                        ("llamacpp".into(), "llama.cpp".into()),
                        ("openai_compat".into(), "OpenAI-compatible".into()),
                        ("none".into(), "None".into()),
                    ]
                    aria_label="AI provider".to_string()
                />
                <p class="form-effect">{meaning}</p>
            </Panel>

            <Show when=show_url>
                <Panel title="Endpoint">
                    <div class="grid settings-field-grid">
                        <FormField
                            label="Base URL"
                            helptext="For example http://localhost:11434 (Ollama), http://localhost:8080 (llama.cpp) or https://api.openai.com."
                        >
                            <input
                                type="url"
                                class="ui-input"
                                prop:value=move || base_url.get()
                                on:input=move |ev| base_url.set(event_target_value(&ev))
                            />
                        </FormField>

                        <Show when=show_model>
                            <FormField
                                label="Model"
                                helptext="For example llama3.2:3b-instruct or gpt-4o-mini."
                            >
                                <input
                                    type="text"
                                    class="ui-input"
                                    prop:value=move || model.get()
                                    on:input=move |ev| model.set(event_target_value(&ev))
                                />
                            </FormField>
                        </Show>

                        <Show when=show_key>
                            <FormField
                                label="API key"
                                helptext="OpenAI needs one; leave it blank for a local provider."
                            >
                                <SecretInput
                                    value=api_key
                                    on_input=Callback::new(move |v: String| api_key.set(v))
                                />
                            </FormField>
                        </Show>
                    </div>
                </Panel>
            </Show>

            </Show>
            {form.bar(on_save, fill)}
        </SettingsPage>
    }
}

#[derive(Clone, PartialEq)]
#[cfg_attr(test, derive(Debug))]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
struct LlmDraft {
    provider: String,
    base_url: String,
    model: String,
    api_key: String,
    timeout_s: u32,
}

/// The form for a stored configuration. "None" is stored as no advisor at
/// all, and that is also what a new installation has.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn draft_from(cfg: &serde_json::Value) -> LlmDraft {
    let llm = cfg.get("llm").cloned().unwrap_or(serde_json::Value::Null);
    let provider = llm
        .get("provider")
        .and_then(|v| v.as_str())
        .unwrap_or("none")
        .to_string();
    let config = llm
        .get("config")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    LlmDraft {
        provider,
        base_url: config
            .get("base_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        model: config
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        api_key: config
            .get("api_key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        timeout_s: llm.get("timeout_s").and_then(|v| v.as_u64()).unwrap_or(20) as u32,
    }
}

/// Every field of the form in its place in a config document, also those the
/// chosen provider has no use for.
fn every_field(cfg: &mut serde_json::Value, d: &LlmDraft) {
    cfg["llm"] = serde_json::json!({
        "provider": d.provider,
        "config": { "base_url": d.base_url, "model": d.model, "api_key": d.api_key },
        "timeout_s": d.timeout_s,
    });
}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn write_llm(cfg: &mut serde_json::Value, d: LlmDraft) -> Result<(), String> {
    let config_block = match d.provider.as_str() {
        "auto" => serde_json::json!({ "probe_order": [] }),
        "ollama" => serde_json::json!({
            "base_url": d.base_url,
            "model": d.model,
        }),
        "llamacpp" => serde_json::json!({
            "base_url": d.base_url,
            "model": if d.model.is_empty() { serde_json::Value::Null } else { serde_json::json!(d.model) },
        }),
        "openai_compat" => serde_json::json!({
            "base_url": d.base_url,
            "model": d.model,
            "api_key": if d.api_key.is_empty() { serde_json::Value::Null } else { serde_json::json!(d.api_key) },
        }),
        _ => serde_json::Value::Null,
    };
    if d.provider == "none" {
        cfg["llm"] = serde_json::Value::Null;
    } else {
        cfg["llm"] = serde_json::json!({
            "provider": d.provider,
            "config": config_block,
            "timeout_s": d.timeout_s,
            "explanation_ttl_s": 300,
            "anomaly_ttl_s": 3600,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::settings::page::on_top;

    /// "None" is stored as no advisor, and the page read that back as "Auto".
    #[test]
    fn no_advisor_reads_as_none_and_a_stored_one_as_itself() {
        let provider = |cfg| draft_from(&cfg).provider;
        assert_eq!(provider(serde_json::json!({ "llm": null })), "none");
        assert_eq!(provider(serde_json::json!({})), "none");
        assert_eq!(
            provider(serde_json::json!({ "llm": { "provider": "auto", "config": {} } })),
            "auto"
        );
    }

    /// The provider, the address and the key are the current ones; only the
    /// model was typed here.
    #[test]
    fn a_model_typed_over_another_provider_leaves_that_provider() {
        let form = |provider: &str, base_url: &str, model: &str, api_key: &str| LlmDraft {
            provider: provider.into(),
            base_url: base_url.into(),
            model: model.into(),
            api_key: api_key.into(),
            timeout_s: 20,
        };
        let shown = |now: &LlmDraft, seen: &LlmDraft, typed: &LlmDraft| {
            let mut cfg = serde_json::json!({});
            write_llm(&mut cfg, now.clone()).unwrap();
            let step = (seen, typed);
            on_top(&cfg, step, &draft_from, &write_llm, Some(every_field))
        };
        let seen = form("ollama", "http://a.example", "small", "");
        let typed = form("ollama", "http://a.example", "large", "");
        let now = form(
            "openai_compat",
            "https://b.example",
            "other",
            "***redacted***",
        );
        assert_eq!(
            shown(&now, &seen, &typed),
            form(
                "openai_compat",
                "https://b.example",
                "large",
                "***redacted***"
            )
        );
        // Turned off by somebody else: it stays off, and the model is there
        // when the provider is chosen again.
        let off = form("none", "", "", "");
        assert_eq!(shown(&off, &seen, &typed), form("none", "", "large", ""));
    }
}
