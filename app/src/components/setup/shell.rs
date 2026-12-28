// SetupShell. Top-level container for the first-run wizard. Mounted
// under /setup/* by app.rs. Renders the current step (picked by URL)
// inside a consistent header + progress strip + footer (back/next).
//
// Draft persistence flows through /api/wizard/draft: GET on mount,
// PUT on every field change (debounced by the caller; for now we PUT
// on each Next/Back transition).

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};

use crate::components::ui::{Button, Panel, SkeletonRows};

/// (route id, human label, optional). The step picker names optional extras.
const STEPS: &[(&str, &str, bool)] = &[
    ("welcome", "Welcome", false),
    ("location", "Your location", false),
    ("sources", "Weather", false),
    // Optional: somebody who waters may still have no controller at hand.
    ("controllers", "Controller", true),
    ("zones", "Zones", true),
    ("rules", "Watering rules", true),
    ("sensors", "Sensors", true),
    ("llm", "AI explanations", true),
    ("notifications", "Notifications", true),
    ("account", "Account", true),
    ("review", "Review", false),
];

/// The steps of "Weather only". Everything the others ask about is watering.
const WEATHER_ONLY: &[&str] = &[
    "welcome",
    "location",
    "sources",
    "notifications",
    "account",
    "review",
];

/// What the steps share about the setup they are part of.
#[derive(Clone, Copy)]
pub struct SetupState {
    /// The answer of the welcome step, kept in the draft.
    pub weather_only: RwSignal<bool>,
    /// LocalSky was set up before; the wizard changes that setup.
    pub configured: RwSignal<bool>,
}

pub fn use_setup() -> SetupState {
    expect_context::<SetupState>()
}

/// The steps on the chosen way through setup. The address of a step that
/// "Weather only" leaves out still opens it, among all of them.
fn steps_for(weather_only: bool, current: &str) -> Vec<(&'static str, &'static str, bool)> {
    let short = weather_only && WEATHER_ONLY.contains(&current);
    STEPS
        .iter()
        .copied()
        .filter(|(id, ..)| !short || WEATHER_ONLY.contains(id))
        .collect()
}

/// Where Back and Next lead from a step.
fn neighbors(weather_only: bool, step: &str) -> (Option<String>, Option<String>) {
    let steps = steps_for(weather_only, step);
    let Some(at) = steps.iter().position(|(id, ..)| *id == step) else {
        return (None, None);
    };
    let href = |i: usize| steps.get(i).map(|(id, ..)| format!("/setup/{id}"));
    (at.checked_sub(1).and_then(href), href(at + 1))
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
enum EntryStage {
    Loading,
    Choices,
    Editing,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryAction {
    Current,
    Resume,
    Fresh,
}

/// Whether LocalSky is set up, and whether a draft waits.
#[cfg(feature = "hydrate")]
async fn entry_state() -> Result<(bool, bool), ()> {
    #[derive(serde::Deserialize)]
    struct State {
        config_present: bool,
        draft_present: bool,
    }
    let response = gloo_net::http::Request::get("/api/wizard/state")
        .send()
        .await
        .map_err(|_| ())?;
    if !response.ok() {
        return Err(());
    }
    let state: State = response.json().await.map_err(|_| ())?;
    Ok((state.config_present, state.draft_present))
}

/// Whether the draft is for weather only.
#[cfg(feature = "hydrate")]
async fn draft_is_weather_only() -> bool {
    crate::components::setup::draft::fetch()
        .await
        .and_then(|draft| draft.get("weather_only")?.as_bool())
        .unwrap_or(false)
}

/// The wizard, at the address of one of its steps.
#[component]
pub fn SetupShell() -> impl IntoView {
    let params = use_params_map();
    let is_step = Memo::new(move |_| {
        let named = params.read().get("step");
        named.is_none_or(|step| STEPS.iter().any(|(id, ..)| *id == step))
    });
    move || {
        if is_step.get() {
            view! { <Wizard/> }.into_any()
        } else {
            view! { <crate::app::NotFound/> }.into_any()
        }
    }
}

#[component]
fn Wizard() -> impl IntoView {
    let params = use_params_map();
    let current_step = move || {
        params
            .read()
            .get("step")
            .unwrap_or_else(|| "welcome".to_string())
    };

    // Welcome saves license acceptance. Do not mount it before the state
    // check: that used to create a blank draft on configured instances.
    // A saved draft is a choice, not evidence that it matches live settings.
    let stage = RwSignal::new(EntryStage::Loading);
    // The page says whether there is a choice to make first. Without one the
    // steps follow, so their strip is there from the start.
    let facts = crate::install_facts::InstallFacts::current();
    let straight_to_steps = !facts.configured || facts.demo;
    let configured = RwSignal::new(false);
    let weather_only = RwSignal::new(false);
    provide_context(SetupState {
        weather_only,
        configured,
    });
    let has_draft = RwSignal::new(false);
    let editing = RwSignal::new(EntryAction::Fresh);
    let busy = RwSignal::new(false);
    let error: RwSignal<Option<String>> = RwSignal::new(None);
    let retry = RwSignal::new(0_u32);
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        retry.get();
        stage.set(EntryStage::Loading);
        leptos::task::spawn_local(async move {
            match entry_state().await {
                Ok((config, draft)) => {
                    configured.set(config && !facts.demo);
                    has_draft.set(draft);
                    if config && !facts.demo {
                        stage.set(EntryStage::Choices);
                    } else {
                        if draft {
                            weather_only.set(draft_is_weather_only().await);
                        }
                        stage.set(EntryStage::Editing);
                    }
                }
                Err(()) => stage.set(EntryStage::Failed),
            }
        });
    });

    #[allow(unused_variables)]
    let navigate = use_navigate();
    #[allow(unused_variables)]
    let open = Callback::new(move |action: EntryAction| {
        if busy.get_untracked() {
            return;
        }
        error.set(None);
        busy.set(true);
        #[cfg(feature = "hydrate")]
        {
            let navigate = navigate.clone();
            let from_welcome = current_step() == "welcome";
            leptos::task::spawn_local(async move {
                let answer = match action {
                    EntryAction::Resume => None,
                    EntryAction::Current => Some(
                        gloo_net::http::Request::post("/api/wizard/seed_current")
                            .send()
                            .await,
                    ),
                    EntryAction::Fresh => Some(
                        gloo_net::http::Request::delete("/api/wizard/draft")
                            .send()
                            .await,
                    ),
                };
                match answer {
                    Some(Ok(response)) if !response.ok() => {
                        let code = response.status();
                        let body = response.text().await.unwrap_or_default();
                        error.set(Some(crate::components::settings_ui::save_error_message(
                            code, &body,
                        )));
                    }
                    Some(Err(_)) => error.set(Some("Could not open your setup. Try again.".into())),
                    _ => {
                        let weather = draft_is_weather_only().await;
                        weather_only.set(weather);
                        editing.set(action);
                        stage.set(EntryStage::Editing);
                        match action {
                            EntryAction::Resume if !from_welcome => {}
                            EntryAction::Fresh => navigate("/setup/welcome", Default::default()),
                            // Somebody with weather alone may be here to add
                            // watering: that is the welcome step's question.
                            EntryAction::Current if weather => {
                                navigate("/setup/welcome", Default::default())
                            }
                            _ => navigate("/setup/location", Default::default()),
                        }
                    }
                }
                busy.set(false);
            });
        }
        #[cfg(not(feature = "hydrate"))]
        busy.set(false);
    });

    view! {
        <div class="setup-shell">
            <header class="setup-shell__header">
                <div class="setup-shell__top">
                    <a href="/" class="setup-brand" aria-label="LocalSky home">
                        <img src=crate::base::url("/brand-mark.svg") alt="" width="40" height="40"/>
                        <span>"LocalSky"<small>"Setup"</small></span>
                    </a>
                    <crate::components::settings::theme::AppearancePicker/>
                </div>
                <h1 class="setup-shell__title">{move || if configured.get() { "Edit LocalSky setup" } else { "Set up LocalSky" }}</h1>
                <p class="setup-shell__subtitle setup-live-intro">
                    {move || if configured.get() && stage.get() == EntryStage::Editing {
                        match editing.get() {
                            EntryAction::Current => "Your current settings are loaded. Review changes before applying.",
                            EntryAction::Resume => "Your saved draft is loaded. Review changes before applying.",
                            EntryAction::Fresh => "You're editing a blank draft. Your running setup is unchanged.",
                        }
                    } else if configured.get() {
                        "Choose where to begin. Your running setup changes only when you select Save and finish."
                    } else {
                        "Your answers are saved as you go."
                    }}
                </p>
                <p class="setup-shell__subtitle setup-demo-intro" role="status">
                    "This demo is read-only. You can explore setup, but changes aren't saved and device probes are disabled."
                </p>
                <Show when=move || match stage.get() {
                    EntryStage::Loading => straight_to_steps,
                    stage => stage == EntryStage::Editing,
                }><ProgressStrip current=current_step/></Show>
            </header>

            <Panel title="".to_string()>
                {move || match stage.get() {
                    EntryStage::Loading => view! {
                        <p class="sr-only" role="status">"Loading your setup…"</p>
                        <SkeletonRows count=4/>
                    }.into_any(),
                    EntryStage::Failed => view! {
                        <div class="setup-step">
                            <p role="alert">"Could not load your current setup. Try again."</p>
                            <div class="setup-reentry">
                                <Button variant="primary" on_click=Callback::new(move |_| retry.update(|n| *n += 1))>"Try again"</Button>
                                <Button variant="ghost" href="/settings">"Back to Settings"</Button>
                            </div>
                        </div>
                    }.into_any(),
                    EntryStage::Choices => view! {
                        <div class="setup-step">
                            <h2 class="setup-step__title">"This LocalSky is already set up"</h2>
                            <div class="setup-entry-options">
                                <section>
                                    <h3>"Current setup"</h3>
                                    <p>"Load your running settings into the wizard."</p>
                                    <Show when=move || has_draft.get()><p class="sensors-section__hint">"This replaces the saved draft."</p></Show>
                                    <Button variant="primary" disabled=Signal::derive(move || busy.get())
                                        on_click=Callback::new(move |_| open.run(EntryAction::Current))>"Edit current setup"</Button>
                                </section>
                                <Show when=move || has_draft.get()>
                                    <section>
                                        <h3>"Saved draft"</h3>
                                        <p>"Continue your unfinished setup. It may differ from your running settings."</p>
                                        <Button variant="secondary" disabled=Signal::derive(move || busy.get())
                                            on_click=Callback::new(move |_| open.run(EntryAction::Resume))>"Resume saved draft"</Button>
                                    </section>
                                </Show>
                                <section>
                                    <h3>"Start from scratch"</h3>
                                    <p>"Create a blank draft instead of using your current settings. This replaces any saved draft."</p>
                                    <Button variant="secondary" disabled=Signal::derive(move || busy.get())
                                        on_click=Callback::new(move |_| open.run(EntryAction::Fresh))>"Create blank draft"</Button>
                                </section>
                            </div>
                            {move || error.get().map(|message| view! { <p role="alert">{message}</p> })}
                            <Show when=move || busy.get()><p role="status">"Opening your setup…"</p></Show>
                            <Button variant="ghost" href="/settings">"Back to Settings"</Button>
                        </div>
                    }.into_any(),
                    EntryStage::Editing => render_step(&current_step()).into_any(),
                }}
            </Panel>
        </div>
    }
}

#[component]
fn ProgressStrip<F>(current: F) -> impl IntoView
where
    F: Fn() -> String + Copy + Send + Sync + 'static,
{
    let navigate = use_navigate();
    let save_status = crate::components::setup::draft::status();
    let setup = use_setup();
    // Not a memo: the address is one already, and a view that reads a memo of
    // it first (the steps, the same on every page of setup) and the address
    // after it is not drawn again when only the address changes.
    let steps = move || steps_for(setup.weather_only.get(), &current());
    let count = move || steps().len();
    let idx = move || {
        let here = current();
        let at = steps().iter().position(|(id, ..)| *id == here);
        at.unwrap_or(0)
    };
    view! {
        <div class="setup-progress" aria-label="Setup progress">
            <div class="setup-progress__meta">
                <div>
                <span class="setup-progress__count">
                    {move || format!("Step {} of {}", idx() + 1, count())}
                </span>
                <span class="setup-progress__name">
                    {move || {
                        let (_, label, optional) = steps()[idx()];
                        if optional { format!("{label} (optional)") } else { label.to_string() }
                    }}
                </span>
                </div>
                <label class="setup-progress__jump">
                    <span>"Jump to step"</span>
                    // Wait for in-flight saves, but keep read-only demo steps explorable.
                    <select class="ui-input"
                        disabled=move || { save_status.get().pending > 0 }
                        on:change=move |ev| {
                            let id = event_target_value(&ev);
                            if STEPS.iter().any(|(step, _, _)| *step == id) {
                                navigate(&format!("/setup/{id}"), Default::default());
                            }
                        }>
                        {move || steps().into_iter().enumerate().map(|(i, (id, label, _))| view! {
                            <option value=id prop:selected=move || current() == id>
                                {format!("{}. {label}", i + 1)}
                            </option>
                        }).collect_view()}
                    </select>
                </label>
            </div>
            <div class="setup-progress__track" role="progressbar"
                aria-label="Setup progress"
                aria-valuemin="1"
                aria-valuemax=move || count().to_string()
                aria-valuenow=move || (idx() + 1).to_string()
            >
                <div
                    class="setup-progress__fill"
                    style:width=move || format!("{:.1}%", ((idx() + 1) as f64 / count() as f64) * 100.0)
                ></div>
            </div>
        </div>
    }
}

fn render_step(step: &str) -> impl IntoView {
    use crate::components::setup::{
        AccountStep, ControllersStep, LlmStep, LocationStep, NotificationsStep, ReviewStep,
        RulesStep, SensorsStep, SourcesStep, WelcomeStep, ZonesStep,
    };
    match step {
        "location" => view! { <LocationStep/> }.into_any(),
        "sources" => view! { <SourcesStep/> }.into_any(),
        "controllers" => view! { <ControllersStep/> }.into_any(),
        "zones" => view! { <ZonesStep/> }.into_any(),
        "rules" => view! { <RulesStep/> }.into_any(),
        "sensors" => view! { <SensorsStep/> }.into_any(),
        "llm" => view! { <LlmStep/> }.into_any(),
        "notifications" => view! { <NotificationsStep/> }.into_any(),
        "account" => view! { <AccountStep/> }.into_any(),
        "review" => view! { <ReviewStep/> }.into_any(),
        _ => view! { <WelcomeStep/> }.into_any(),
    }
}

/// The end of a step: Back, "Save and finish later" and Next. Next keeps its
/// place while it cannot be used.
#[component]
pub fn SetupFooter(
    step: &'static str,
    /// An add form with its own Save is open in this step: Next steps back
    /// until the form is saved or canceled.
    #[prop(into, optional)]
    editing: Signal<bool>,
    /// The step still needs something before Next.
    #[prop(into, optional)]
    held: Signal<bool>,
    /// What it needs, under Next.
    #[prop(into, optional)]
    needs: Signal<Option<&'static str>>,
    /// The last step's own button, in Next's place.
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    let setup = use_setup();
    let way = Memo::new(move |_| neighbors(setup.weather_only.get(), step));
    let save_status = crate::components::setup::draft::status();
    let can_leave = Signal::derive(move || {
        let status = save_status.get();
        status.pending == 0 && status.error.is_none()
    });
    let save_status = crate::components::setup::draft::status();
    let pending_status = save_status.clone();
    let next = move || {
        let href = way.get().1.filter(|_| can_leave.get() && !held.get());
        let variant = Signal::derive(move || {
            if editing.get() {
                "secondary"
            } else {
                "primary"
            }
            .to_string()
        });
        match href {
            Some(href) => view! { <Button variant=variant href=href>"Next"</Button> }.into_any(),
            None => view! { <Button variant=variant disabled=true>"Next"</Button> }.into_any(),
        }
    };
    let last = children.is_some();
    let main = match children {
        Some(button) => button(),
        None => next.into_any(),
    };
    view! {
        <footer class="setup-footer">
            <div class="setup-footer__back">
            {move || way.get().0.map(|href| view! {
                <Button variant="ghost" href=href>"Back"</Button>
            })}
            </div>
            {(!last).then(|| view! {
                <div class="setup-footer__later">
                {move || if can_leave.get() {
                    view! { <Button variant="ghost" href="/".to_string()>"Save and finish later"</Button> }.into_any()
                } else {
                    view! { <Button variant="ghost" disabled=true>"Save and finish later"</Button> }.into_any()
                }}
                </div>
            })}
            <div class="setup-footer__next">
                {main}
                {move || needs.get().map(|needs| view! {
                    <p class="setup-footer__needs">{needs}</p>
                })}
            </div>
            {move || (pending_status.get().pending > 0).then(|| view! {
                <p role="status">"Saving your setup..."</p>
            })}
            {move || save_status.get().error.map(|error| view! {
                <p role="alert">{error}</p>
            })}
        </footer>
    }
}

#[cfg(test)]
mod steps_tests {
    use super::*;

    fn ids(weather_only: bool, current: &str) -> Vec<&'static str> {
        steps_for(weather_only, current)
            .into_iter()
            .map(|(id, ..)| id)
            .collect()
    }

    #[test]
    fn weather_only_leaves_the_watering_steps_out() {
        let all: Vec<_> = STEPS.iter().map(|(id, ..)| *id).collect();
        assert_eq!(ids(false, "welcome"), all);
        assert_eq!(ids(true, "welcome"), WEATHER_ONLY);
        // Every one of them exists, in the same order.
        let in_order: Vec<_> = all
            .iter()
            .copied()
            .filter(|id| WEATHER_ONLY.contains(id))
            .collect();
        assert_eq!(in_order, WEATHER_ONLY);
        // A link to a watering step opens it, with a way on.
        assert_eq!(ids(true, "zones"), all);
    }

    #[test]
    fn back_and_next_follow_the_chosen_way() {
        let to = |step: &str| Some(format!("/setup/{step}"));
        assert_eq!(neighbors(false, "welcome"), (None, to("location")));
        assert_eq!(
            neighbors(false, "sources"),
            (to("location"), to("controllers"))
        );
        assert_eq!(
            neighbors(true, "sources"),
            (to("location"), to("notifications"))
        );
        assert_eq!(
            neighbors(true, "notifications"),
            (to("sources"), to("account"))
        );
        assert_eq!(neighbors(false, "notifications").0, to("llm"));
        for weather_only in [false, true] {
            assert_eq!(neighbors(weather_only, "review"), (to("account"), None));
        }
        assert_eq!(neighbors(true, "nowhere"), (None, None));
    }
}

#[cfg(test)]
mod vocabulary_tests {
    /// The string literals of a source, each with the line it starts on. A
    /// text over several lines counts as one.
    fn literals(src: &str) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        let mut chars = src.chars().peekable();
        let mut line = 1;
        let mut before = ' ';
        while let Some(c) = chars.next() {
            match c {
                '/' if chars.peek() == Some(&'/') => {
                    while chars.next_if(|c| *c != '\n').is_some() {}
                }
                '"' if before != '\'' => {
                    let (start, mut text) = (line, String::new());
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => {
                                // A line that goes on, or an escaped character.
                                if let Some('\n') = chars.next() {
                                    line += 1;
                                    while chars.next_if(|c| *c == ' ').is_some() {}
                                }
                            }
                            c => {
                                line += usize::from(c == '\n');
                                text.push(c);
                            }
                        }
                    }
                    out.push((start, text));
                }
                '\n' => line += 1,
                _ => {}
            }
            before = c;
        }
        out
    }

    /// The wizard speaks to a homeowner. Engineering vocabulary in a
    /// string a person reads during setup is a bug: the reader did not
    /// choose the file format, the standards body or the environment.
    #[test]
    fn the_wizard_speaks_to_a_homeowner() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/components/setup");
        let banned = [
            "FAO-56",
            "IANA",
            "env var",
            ".toml",
            "/api/",
            "ET0",
            "null island",
            "VAPID",
            "Web Push",
            "anomaly",
            "deployment",
            "the UI and API",
            "best-effort",
            "argon2id",
            "reverse proxy",
            "treat the login",
            " -- ",
            "->",
            "deficit",
            "trigger",
            "A rerun",
            "None bound",
            "weather evidence",
            "LLM advisor",
            "low-recovery",
            "interleave",
            "YAML",
        ];
        let mut hits = Vec::new();
        for path in crate::engine::clock::rust_sources(&root) {
            let src = std::fs::read_to_string(&path).unwrap();
            let shipped = crate::engine::clock::without_tests(&src);
            for (line, text) in literals(&shipped) {
                // Names, keys and addresses in the code are one lower-case
                // word; a person reads the rest.
                if !text.contains(' ') && !text.starts_with(char::is_uppercase) {
                    continue;
                }
                for b in banned.iter().filter(|b| text.contains(**b)) {
                    hits.push(format!("{}:{line}: {b} in {text:?}", path.display()));
                }
            }
        }
        assert!(
            hits.is_empty(),
            "wizard strings use engineering vocabulary:\n{}",
            hits.join("\n")
        );
    }

    #[test]
    fn a_text_over_two_lines_is_one_text() {
        let src = "let a = \"one \\\n    two\"; // \"not this\"\nlet b = \"three\";";
        assert_eq!(
            literals(src),
            [(1, "one two".to_string()), (3, "three".to_string())]
        );
    }

    #[test]
    fn the_steps_include_rules() {
        assert!(super::STEPS
            .iter()
            .any(|(id, label, optional)| *id == "rules"
                && *label == "Watering rules"
                && *optional));
    }
}
