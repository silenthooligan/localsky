// Rule Lab, the skip-ladder provenance view (marquee feature 2, first
// cut). Reads the structured DecisionTrace the refresher now attaches to
// the live IrrigationSnapshot and renders the ladder top-to-bottom: every
// rule, the data values it saw, and which one fired. The deciding rule is
// highlighted; rules after it are shown as "not reached" (first-match
// wins, exactly mirroring the engine).
//
// A "recent decisions" rail lets you click any past day to load the trace
// that was captured at decision time (persisted via M0007); "Today (live)"
// shows the running trace off the snapshot. The thresholds are edited in
// Settings, Skip rules.

pub mod conditions;

use leptos::prelude::*;
use leptos_router::hooks::{use_location, use_navigate};

use crate::components::rules::conditions::ConditionsSection;
use crate::components::ui::{Button, ConfirmSheet, Disclosure, PageHead, Switch, ViewSwitch};
use crate::components::units_fmt::{use_unit_prefs, UnitPrefs};
use crate::components::verdict::{verdict_label, verdict_token};
use crate::first_frame::PageRows;
use crate::gates_catalog::{check_name, rule_name};
use crate::history::types::DecisionRecord;
use crate::measure::Text;
use crate::model::{DecisionTrace, IrrigationSnapshot, RuleEval};
use crate::reason_render::{
    plain_watering_reason, render_reason, render_rule_detail, render_trace_reason,
};
use crate::timefmt::{day_key_in_tz, format_md, format_wday_short};
use serde::{Deserialize, Serialize};

/// What Rule Lab opens with (`first_frame`): the rules, or the days on which
/// something was decided, whichever its address asks for.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RuleRows {
    /// The parts of `/api/config` the page shows. A change is made to a
    /// configuration read again just before it.
    config: Option<serde_json::Value>,
    /// Without what each check saw, which the page asks for by itself.
    days: Option<Vec<(DecisionRecord, usize)>>,
}

impl RuleRows {
    /// How far back the recorded decisions go.
    pub const DAYS: i64 = 30;

    pub fn opens_on_decisions(search: &str) -> bool {
        search.contains("tab=decisions")
    }

    #[cfg(feature = "ssr")]
    pub fn of_config(config: &serde_json::Value) -> Self {
        let rules = config.pointer("/conditions/rules");
        let off = config.pointer("/engine/skip_rules/disabled_rules");
        // A rule can be for some zones, and says and asks for them by name.
        let zones = config.get("zones").and_then(serde_json::Value::as_object);
        let zones: serde_json::Map<_, _> = zones
            .into_iter()
            .flatten()
            .map(|(slug, zone)| {
                let name = serde_json::json!({ "display_name": zone.get("display_name") });
                (slug.clone(), name)
            })
            .collect();
        Self {
            config: Some(serde_json::json!({
                "conditions": { "rules": rules },
                "engine": { "skip_rules": { "disabled_rules": off } },
                "zones": zones,
            })),
            days: None,
        }
    }

    /// `decided` is newest first.
    #[cfg(feature = "ssr")]
    pub fn of_decisions(decided: Vec<DecisionRecord>, tz: &str) -> Self {
        Self {
            config: None,
            days: Some(group_by_day(&decided, tz)),
        }
    }

    fn brought() -> Self {
        match PageRows::brought() {
            Some(PageRows::Rules(rows)) => rows,
            _ => Self::default(),
        }
    }

    /// The rules the page came with; null when it has to ask for them.
    fn config() -> serde_json::Value {
        Self::brought().config.unwrap_or_default()
    }
}

/// The home's day, whatever zone the reader is in.
fn fmt_day(epoch: i64, tz: &str) -> String {
    format!("{} {}", format_wday_short(epoch, tz), format_md(epoch, tz))
}

/// Collapse the raw decision log (the engine re-evaluates many times a day,
/// so a single day can hold dozens of identical entries) to one row per
/// calendar day of the home: the latest decision that day, plus how many
/// evaluations it represents. Input is newest-first; output preserves that order.
/// The checks behind a decision stay behind: the list does not show them.
fn group_by_day(decisions: &[DecisionRecord], tz: &str) -> Vec<(DecisionRecord, usize)> {
    use std::collections::HashMap;
    let mut counts: HashMap<String, usize> = HashMap::new();
    for d in decisions {
        *counts.entry(day_key_in_tz(d.epoch, tz)).or_insert(0) += 1;
    }
    let mut seen: HashMap<String, ()> = HashMap::new();
    let mut out = Vec::new();
    for d in decisions {
        let k = day_key_in_tz(d.epoch, tz);
        if seen.insert(k.clone(), ()).is_none() {
            let n = *counts.get(&k).unwrap_or(&1);
            let shown = DecisionRecord {
                epoch: d.epoch,
                verdict: d.verdict.clone(),
                reason: d.reason.clone(),
                reason_text: d.reason_text.clone(),
                trace: None,
            };
            out.push((shown, n));
        }
    }
    out
}

#[component]
pub fn RuleLabPage(snap: ReadSignal<IrrigationSnapshot>) -> impl IntoView {
    // Past decisions (newest first). None selected = show today's live trace.
    // The list is in a page that opens on it; the checks of each decision
    // come after it, `None` until they have.
    let first_days = RuleRows::brought().days;
    let listed = first_days.is_some();
    let decisions = RwSignal::new(None::<Vec<DecisionRecord>>);
    let selected: RwSignal<Option<i64>> = RwSignal::new(None);
    let history_error = RwSignal::new(false);
    let history_loading = RwSignal::new(!listed);
    let history_retry = RwSignal::new(0_u32);
    let timezone = Memo::new(move |_| snap.with(|s| s.timezone.clone()));
    let days = Memo::new(move |_| {
        decisions.with(|loaded| match loaded {
            Some(loaded) => group_by_day(loaded, &timezone.get()),
            None => first_days.clone().unwrap_or_default(),
        })
    });
    // Per-device unit preference; the ladder's per-rule detail + margin re-render
    // unit-aware from the structured RuleEval (P2 units architecture).
    let prefs = use_unit_prefs();

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            history_retry.get();
            history_loading.set(!listed);
            history_error.set(false);
            leptos::task::spawn_local(async move {
                let loaded = async {
                    let resp = gloo_net::http::Request::get(&crate::base::url(
                        "/api/v1/irrigation/decisions?days=30",
                    ))
                    .send()
                    .await
                    .ok()?;
                    if !resp.ok() {
                        return None;
                    }
                    resp.json::<crate::history::types::DecisionWindow>()
                        .await
                        .ok()
                }
                .await;
                match loaded {
                    Some(w) => {
                        let mut d = w.decisions;
                        d.reverse(); // newest first
                        decisions.set(Some(d));
                    }
                    None => history_error.set(true),
                }
                history_loading.set(false);
            });
        });
    }

    // Two tabs: Rules (configure, front and center) and Decisions (audit). The
    // active tab is URL state (?tab=decisions) not a bare signal, so the phone
    // back gesture switches tabs / leaves Rule Lab one step at a time instead of
    // jumping straight out, and a tab deep-links.
    let loc = use_location();
    let tab = Signal::derive(move || {
        if RuleRows::opens_on_decisions(&loc.search.get()) {
            "decisions"
        } else {
            "rules"
        }
    });
    let navigate = use_navigate();
    let go = Callback::new(move |to: String| {
        let to = if to == "decisions" {
            "/rules?tab=decisions"
        } else {
            "/rules"
        };
        navigate(to, Default::default());
    });

    view! {
        <div class="rulelab-page">
            <PageHead
                title="Rule Lab"
                help="skip-rules"
                intro="Set watering rules and review how a decision was made."
            />

            <ViewSwitch
                shown=Signal::derive(move || tab.get().to_string())
                options=vec![("rules", "Rules"), ("decisions", "Decisions")]
                aria_label="Rule Lab view"
                go
            />

            {move || if tab.get() == "decisions" {
                view! {
                    <div class="rulelab-layout">
                        <aside class="rulelab-history" aria-label="Recent decisions">
                            <button
                                type="button"
                                class="rulelab-history__item"
                                class:is-active=move || selected.get().is_none()
                                aria-pressed=move || selected.get().is_none().to_string()
                                on:click=move |_| selected.set(None)
                            >
                                <span class="rulelab-history__day">"Live decision"</span>
                                <span class="rulelab-history__reason">"Current conditions"</span>
                            </button>
                            <Show when=move || history_loading.get()><p role="status">"Loading recorded decisions…"</p></Show>
                            <Show when=move || history_error.get()>
                                <div class="rulelab-load-error" role="alert">
                                    <p>{move || if days.with(Vec::is_empty) {
                                        "Recorded decisions could not be loaded."
                                    } else {
                                        "The details of these decisions could not be loaded."
                                    }}</p>
                                    <Button variant="ghost" on_click=Callback::new(move |_| history_retry.update(|n| *n += 1))>"Retry decisions"</Button>
                                </div>
                            </Show>
                            <Show when=move || !history_loading.get() && !history_error.get() && days.with(Vec::is_empty)>
                                <p class="empty-note">"No recorded decisions in the last 30 days."</p>
                            </Show>
                            {move || {
                                let tz = timezone.get();
                                let p = prefs.get();
                                days.get().into_iter().map(|(d, n)| {
                                    let ep = d.epoch;
                                    let tok = verdict_token(&d.verdict);
                                    let lab = verdict_label(&d.verdict);
                                    let day = fmt_day(d.epoch, &tz);
                                    let reason = if d.reason.is_empty() { "No reason recorded".to_string() } else { render_reason(&d.reason, &d.reason_text, p) };
                                    view! {
                                        <button
                                            type="button"
                                            class="rulelab-history__item"
                                            class:is-active=move || selected.get() == Some(ep)
                                            aria-pressed=move || (selected.get() == Some(ep)).to_string()
                                            on:click=move |_| selected.set(Some(ep))
                                        >
                                            <span class="rulelab-history__day">
                                                {day}
                                                {(n > 1).then(|| view! {
                                                    <span class="plain-kind" title="Decisions recorded that day">{n}" checks"</span>
                                                })}
                                            </span>
                                            <span class="rulelab-history__pill" style=format!("--v:{tok}")>{lab}</span>
                                            <span class="rulelab-history__reason">{reason}</span>
                                        </button>
                                    }
                                }).collect_view()
                            }}
                        </aside>

                        <div class="rulelab-main">
                            {move || {
                                match selected.get() {
                                    None => match snap.get().decision_trace {
                                        Some(trace) => view! { <TraceView trace prefs heading="Live decision".to_string()/> }.into_any(),
                                        None => view! { <p class="empty-note">"No live decision is available yet."</p> }.into_any(),
                                    },
                                    Some(ep) => {
                                        let Some(loaded) = decisions.get() else {
                                            // The line beside the list says when they cannot be loaded.
                                            return (!history_error.get()).then(|| view! {
                                                <p class="empty-note" role="status">"Loading the details of this decision…"</p>
                                            }).into_any();
                                        };
                                        let rec = loaded.into_iter().find(|d| d.epoch == ep);
                                        match rec.and_then(|d| d.trace) {
                                            Some(trace) => view! { <TraceView trace prefs heading=format!("Recorded decision · {}", fmt_day(ep, &timezone.get()))/> }.into_any(),
                                            None => view! { <p class="empty-note">"Rule details were not recorded for this decision."</p> }.into_any(),
                                        }
                                    }
                                }
                            }}
                        </div>
                    </div>
                }.into_any()
            } else {
                view! {
                    <ConditionsSection snap=snap/>
                    <SafetyGates/>
                }.into_any()
            }}
        </div>
    }
}

/// The built-in gate ladder, shown under the custom-rule editor so users
/// understand what their rules layer on top of. Weather gates are operator
/// togglable via BuiltinGateManager; control and legal gates stay locked.
#[component]
fn SafetyGates() -> impl IntoView {
    view! {
        <Disclosure label="Built-in watering rules" open=true class="rulelab-gates">
                <p class="sensors-section__hint">
                    "Each skips watering when its weather or soil says so. Open Decisions to see which checks affected watering."
                </p>
                <Button variant="secondary" href="/settings/skip-rules" class="rulelab-gates__cta">
                    "Change these limits"
                </Button>
                <BuiltinGateManager/>
        </Disclosure>
    }
}

#[component]
fn TraceView(trace: DecisionTrace, prefs: Signal<UnitPrefs>, heading: String) -> impl IntoView {
    let vtoken = verdict_token(&trace.verdict);
    let vlabel = match trace.verdict.as_str() {
        "run" => "Watering allowed",
        "run_extended" => "Extended watering allowed",
        "skip" => "Watering skipped",
        _ => "Decision unavailable",
    };
    let deciding = trace
        .rules
        .iter()
        .enumerate()
        .find(|(_, r)| r.decided())
        .map(|(i, r)| format!("Check {} · {}", i + 1, check_name(r)));
    let (checked, unchecked): (Vec<_>, Vec<_>) = trace
        .rules
        .iter()
        .cloned()
        .enumerate()
        .partition(|(_, r)| r.outcome != "not_reached");
    let unchecked_count = unchecked.len();
    let reason_trace = trace.clone();
    view! {
        <div class="rulelab">
            <div class="rulelab-verdict" style=format!("--v:{vtoken}")>
                <span class="rulelab-verdict__eyebrow">{heading}</span>
                <div class="rulelab-verdict__row">
                    <span class="rulelab-verdict__pill">{vlabel}</span>
                    {trace.degraded.then(|| view! {
                        <span class="ha-chip ha-chip--warn">
                            <span class="ha-chip__dot" aria-hidden="true"></span>
                            "Limited weather data"
                        </span>
                    })}
                </div>
                <span class="rulelab-verdict__reason">{move || if reason_trace.reason.is_empty() {
                    if matches!(reason_trace.verdict.as_str(), "run" | "run_extended") {
                        "No rule blocks watering.".to_string()
                    } else { "No reason was recorded.".to_string() }
                } else { render_trace_reason(&reason_trace, prefs.get()) }}</span>
                {deciding.map(|label| view! { <span class="rulelab-verdict__source">{label}</span> })}
            </div>
            <section class="rulelab-path" aria-label="Decision path">
                <header class="rulelab-path__head">
                    <h2>"How it was decided"</h2>
                    <p>"The checks in their order. The highlighted one decided."</p>
                </header>
                <ol class="rulelab-ladder">
                    {checked.into_iter().map(|(i, r)| view! { <RuleRow r prefs step={i+1}/> }).collect_view()}
                </ol>
                { (unchecked_count > 0).then(|| view! {
                    <Disclosure
                        class="rulelab-unchecked"
                        label=format!("Not checked · {unchecked_count} {}", if unchecked_count == 1 { "check" } else { "checks" })
                    >
                        <p>"An earlier check had already decided."</p>
                        <ol class="rulelab-ladder">
                            {unchecked.into_iter().map(|(i, r)| view! { <RuleRow r prefs step={i+1}/> }).collect_view()}
                        </ol>
                    </Disclosure>
                })}
            </section>
        </div>
    }
}

#[component]
fn RuleRow(r: RuleEval, prefs: Signal<UnitPrefs>, step: usize) -> impl IntoView {
    // An overridden row keeps outcome "fired" -- the gate really did trip --
    // so it must be matched BEFORE the plain "fired" arm, or it renders as
    // the deciding rule it is not.
    let (badge_label, badge_class, accent) = if r.overridden() {
        (
            "Overridden".to_string(),
            "rule-row__badge rule-row__badge--overridden",
            "var(--accent-warn)",
        )
    } else {
        match r.outcome.as_str() {
            "fired" => {
                let v = r.verdict.clone().unwrap_or_default();
                (
                    "Decided".to_string(),
                    "rule-row__badge rule-row__badge--fired",
                    verdict_token(&v),
                )
            }
            "passed" => (
                "Clear".to_string(),
                "rule-row__badge rule-row__badge--passed",
                "var(--accent-good)",
            ),
            "skipped" => (
                if r.detail == "disabled by operator" {
                    "Off"
                } else {
                    "Not applicable"
                }
                .to_string(),
                "rule-row__badge rule-row__badge--skipped",
                "var(--text-faint)",
            ),
            "not_reached" => (
                "Not checked".to_string(),
                "rule-row__badge rule-row__badge--skipped",
                "var(--text-faint)",
            ),
            _ => (
                "Unknown".to_string(),
                "rule-row__badge rule-row__badge--skipped",
                "var(--text-faint)",
            ),
        }
    };
    let row_class = if r.overridden() {
        "rule-row is-overridden"
    } else if r.outcome == "fired" {
        "rule-row is-fired"
    } else if r.outcome == "not_reached" {
        "rule-row is-muted"
    } else {
        "rule-row"
    };
    // Keep numeric evidence unit-aware and clarify older control-rule wording.
    let show_detail =
        r.outcome != "not_reached" && !r.detail.is_empty() && r.detail != "disabled by operator";
    let name = check_name(&r);
    let r_detail = r.clone();
    // Name what set this gate aside, so the row explains itself without the
    // reader having to compare value against threshold by hand.
    let overridden_note = match (&r.overridden_detail, &r.overridden_by) {
        (Some(detail), _) => Some(Text::of(detail, &r.overridden_text)),
        (None, Some(by)) => Some(format!("set aside by {}", rule_name(by).unwrap_or(by)).into()),
        (None, None) => None,
    };
    view! {
        <li class=row_class value=step style=format!("--accent-row:{accent}")>
            <span class="rule-row__step" aria-label=format!("Check {step}")>{step}</span>
            <div class="rule-row__body">
                <div class="rule-row__head">
                    <span class="rule-row__label">{name}</span>
                    <span class=badge_class>{badge_label}</span>
                </div>
                {show_detail.then(|| view! {
                    <span class="rule-row__detail">
                        {move || readable_rule_detail(&r_detail, prefs.get())}
                    </span>
                })}
                {overridden_note.map(|note| view! {
                    <span class="rule-row__overridden" aria-label="Overridden">
                        {"Did not decide: "}{move || render_reason("", &note, prefs.get())}
                    </span>
                })}
            </div>
        </li>
    }
}

fn readable_rule_detail(rule: &RuleEval, prefs: UnitPrefs) -> String {
    let detail = render_rule_detail(rule, prefs);
    match (rule.id.as_str(), detail.as_str()) {
        ("paused", "paused = false") => "Not paused".into(),
        ("paused", "paused = true") => "Paused until you resume".into(),
        ("pause_until", "no timed pause set") => "No rain delay is set".into(),
        ("restart_required", "startup configuration is active") => {
            "Current settings are active".into()
        }
        ("override", "no global override; tomorrow override only applies to the tomorrow cell") => {
            "No manual override applies to this decision".into()
        }
        _ => plain_watering_reason(&detail, prefs),
    }
}

/// Operator control over the built-in ladder. Catalog comes from the
/// engine (id, label, what-disabling-means, protected); the disable set
/// lives at engine.skip_rules.disabled_rules. Disabling demands an
/// explicit acknowledgement that names the consequence.
#[component]
fn BuiltinGateManager() -> impl IntoView {
    let config = RwSignal::new(RuleRows::config());
    let loading = RwSignal::new(config.with_untracked(serde_json::Value::is_null));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let retry = RwSignal::new(0_u32);
    #[cfg(feature = "hydrate")]
    Effect::new(move |before: Option<()>| {
        retry.get();
        // The page came with them.
        if before.is_none() && !loading.get_untracked() {
            return;
        }
        loading.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            match crate::components::config_client::get_config().await {
                Ok(v) => config.set(v),
                Err(e) => error.set(Some(format!("Rules could not be loaded. {e}"))),
            }
            loading.set(false);
        });
    });
    #[cfg(not(feature = "hydrate"))]
    let _ = config;

    let disabled_now = move || -> Vec<String> {
        config
            .get()
            .pointer("/engine/skip_rules/disabled_rules")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };

    // Turning a gate off needs an explicit acknowledgement, so it stages
    // behind the shared ConfirmSheet instead of a native confirm(): the
    // row asks, the sheet's on_confirm writes. Re-enabling restores the
    // safe default and applies straight away. The gate the sheet is
    // about is parked here as (id, what-disabling-means); None = nothing
    // pending.
    let pending_gate: RwSignal<Option<(String, String)>> = RwSignal::new(None);
    let confirm_open = RwSignal::new(false);

    // The write itself, with no confirmation in it: the direct re-enable
    // and the sheet's on_confirm both land here.
    let set_disabled = move |id: String, disable: bool| {
        #[cfg(feature = "hydrate")]
        {
            if busy.get_untracked() || loading.get_untracked() || config.get_untracked().is_null() {
                return;
            }
            busy.set(true);
            error.set(None);
            let toast = crate::components::ui::use_toast();
            leptos::task::spawn_local(async move {
                // Read current configuration before changing this one field. Do
                // not display success or flip the switch before the save replies.
                let result = crate::components::config_client::change(|candidate| {
                    let sr = candidate
                        .pointer_mut("/engine/skip_rules")
                        .and_then(|v| v.as_object_mut())
                        .ok_or_else(|| {
                            "Watering rules are unavailable in this configuration.".to_string()
                        })?;
                    let arr = sr
                        .entry("disabled_rules")
                        .or_insert(serde_json::json!([]))
                        .as_array_mut()
                        .ok_or_else(|| "The disabled-rule list could not be read.".to_string())?;
                    arr.retain(|x| x.as_str() != Some(id.as_str()));
                    if disable {
                        arr.push(serde_json::Value::String(id.clone()));
                    }
                    Ok(())
                })
                .await;
                match result {
                    Ok((stored, outcome)) => {
                        config.set(stored);
                        toast.success(outcome.save_confirmation());
                    }
                    Err(e) => {
                        // A response can fail after the server saved; reconcile
                        // with the server rather than inventing a rollback.
                        if let Ok(current) = crate::components::config_client::get_config().await {
                            config.set(current);
                        }
                        error.set(Some(format!("Could not confirm the rule change. {e}")));
                    }
                }
                busy.set(false);
            });
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = (id, disable);
    };

    let do_disable = Callback::new(move |()| {
        if let Some((id, _)) = pending_gate.get_untracked() {
            set_disabled(id, true);
        }
        pending_gate.set(None);
    });

    view! {
        <div class="gate-list">
            <Show when=move || loading.get()><p role="status">"Loading watering rules…"</p></Show>
            <Show when=move || busy.get()><p role="status">"Saving rule…"</p></Show>
            <Show when=move || error.get().is_some()>
                <div class="rulelab-load-error" role="alert">
                    <p>{move || error.get().unwrap_or_default()}</p>
                    <Button variant="ghost" disabled=Signal::derive(move || loading.get() || busy.get())
                        on_click=Callback::new(move |_| retry.update(|n| *n += 1))>"Reload rules"</Button>
                </div>
            </Show>
            <Show when=move || !loading.get() && !config.get().is_null()>
            // What can be switched, first: the switch right before the name.
            <section class="gate-group">
            <h3>"Weather and soil"</h3>
            {crate::gates_catalog::builtin_rule_catalog().iter().filter(|g| !g.3).map(|(id, label, meaning, _)| {
                let id_s = id.to_string();
                let on_press = {
                    let id_c = id_s.clone();
                    let meaning_c = meaning.to_string();
                    move |()| {
                        let currently_disabled = disabled_now().contains(&id_c);
                        if currently_disabled {
                            // Re-enabling restores the safe default: no confirm.
                            set_disabled(id_c.clone(), false);
                        } else {
                            // Ask first; the sheet's on_confirm does the write.
                            pending_gate.set(Some((id_c.clone(), meaning_c.clone())));
                            confirm_open.set(true);
                        }
                    }
                };
                let id_chk = id_s.clone();
                let switch_id = format!("gate-{id_s}");
                view! {
                    <div
                        class="gate-row"
                        class:gate-row--off=move || disabled_now().contains(&id_chk)
                    >
                        <label class="gate-row__label" for=switch_id.clone()>{label.to_string()}</label>
                        <Switch
                            id=switch_id
                            name=format!("{label} rule")
                            on=Signal::derive(move || !disabled_now().contains(&id_s))
                            disabled=busy
                            on_press=Callback::new(on_press)
                        />
                    </div>
                }
            }).collect_view()}
            <Disclosure label="What each of these does when it is off" quiet=true>
                <GateMeanings protected=false/>
            </Disclosure>
            </section>
            <section class="gate-group">
            <h3>"Always on"</h3>
            <GateMeanings protected=true/>
            </section>
            </Show>

            // Always mounted, outside the row map: a row's Off opens it,
            // it hides itself, and the disable writes from its on_confirm.
            <ConfirmSheet
                visible=confirm_open
                title=Signal::derive(move || match pending_gate.get() {
                    Some((id, _)) => {
                        let name = crate::gates_catalog::rule_name(&id).unwrap_or("this rule");
                        format!("Turn off \u{201c}{name}\u{201d}?")
                    },
                    None => "Turn off this rule?".to_string(),
                })
                body=Signal::derive(move || {
                    let Some((_, meaning)) = pending_gate.get() else {
                        return String::new();
                    };
                    format!(
                        "{meaning} You can turn this rule back on here."
                    )
                })
                confirm_label=Signal::derive(|| "Turn off rule".to_string())
                on_confirm=do_disable
            />
        </div>
    }
}

/// The built-in rules of one kind, each with what it does.
#[component]
fn GateMeanings(protected: bool) -> impl IntoView {
    view! {
        <dl class="gate-meanings">
            {crate::gates_catalog::builtin_rule_catalog().iter().filter(|g| g.3 == protected).map(|(_, label, meaning, _)| view! {
                <div><dt>{label.to_string()}</dt><dd>{meaning.to_string()}</dd></div>
            }).collect_view()}
        </dl>
    }
}

#[cfg(all(test, feature = "ssr", not(feature = "hydrate")))]
mod tests {
    use super::*;

    #[test]
    fn past_decisions_are_listed_by_the_homes_days() {
        let record = |epoch: i64| -> DecisionRecord {
            serde_json::from_value(serde_json::json!({
                "epoch": epoch, "verdict": "skip", "reason": "",
            }))
            .unwrap()
        };
        // 28 June 2026 at 14:05 and 22:05 in New York; the later one is
        // already 29 June in London.
        let (noon, night) = (1_782_669_900, 1_782_669_900 + 8 * 3600);
        let days = |tz| {
            group_by_day(&[record(night), record(noon)], tz)
                .into_iter()
                .map(|(d, n)| (fmt_day(d.epoch, tz), n))
                .collect::<Vec<_>>()
        };
        assert_eq!(days("America/New_York"), [("Sun Jun 28".to_string(), 2)]);
        assert_eq!(
            days("Europe/London"),
            [("Mon Jun 29".to_string(), 1), ("Sun Jun 28".to_string(), 1)]
        );
    }
}
