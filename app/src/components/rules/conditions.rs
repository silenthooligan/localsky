// Rules of your own, the other half of Rule Lab: "skip when the wind now is
// above 12 mph", put together from lists instead of written as code. Reads and
// writes config.conditions.rules through the read-modify-write every settings
// page uses.
//
// The engine (engine/conditions.rs) evaluates any tree of all, any and not.
// This editor makes the usual shape, all or any of a flat list of comparisons.
// A deeper tree still loads and runs; the list shows it without Edit.

use leptos::prelude::*;

use crate::components::config_rows::{row_name, use_came_back, CameBack, DeletedRow};
use crate::components::settings::zones::{zone_name, zone_options};
use crate::components::ui::{
    fixed, number_text, row_style, Button, Checks, Choice, FormActions, FormField, FormPart,
    NumberInput, Opt, Sheet, SheetVariant, Switch, ToastHub, Toggle,
};
use crate::components::units_fmt::{use_unit_prefs, Dimension, UnitPrefs};
use crate::model::IrrigationSnapshot;

/// What a measurement is counted in.
#[derive(Clone, Copy)]
enum Count {
    Percent,
    Days,
    In(Dimension),
}

impl Count {
    fn dimension(self) -> Option<Dimension> {
        match self {
            Count::In(dimension) => Some(dimension),
            Count::Percent | Count::Days => None,
        }
    }
    fn unit(self, p: UnitPrefs) -> &'static str {
        match self {
            Count::Percent => "%",
            Count::Days => "days",
            Count::In(dimension) => dimension.unit(p),
        }
    }
    /// A stored limit with its unit, in the viewer's units.
    fn said(self, stored: f64, p: UnitPrefs) -> String {
        let (number, unit) = (number_text(Some(stored), self.dimension(), p), self.unit(p));
        let gap = if unit.starts_with(char::is_alphabetic) {
            " "
        } else {
            ""
        };
        format!("{number}{gap}{unit}")
    }
}

/// A measurement a comparison can read.
struct Measurement {
    /// What is stored, the engine's `Metric`.
    stored: &'static str,
    /// Its name in the menu.
    name: &'static str,
    /// How a rule's sentence says it, before the limit.
    said: &'static str,
    count: Count,
}

const fn measurement(
    stored: &'static str,
    name: &'static str,
    said: &'static str,
    count: Count,
) -> Measurement {
    Measurement {
        stored,
        name,
        said,
        count,
    }
}

const METRICS: &[Measurement] = &[
    measurement(
        "zone_soil_pct",
        "Soil moisture of the zone",
        "the zone's soil moisture is",
        Count::Percent,
    ),
    measurement(
        "rain_today_in",
        "Rain today",
        "today's rain is",
        Count::In(Dimension::Depth),
    ),
    measurement(
        "rain_next4h_in",
        "Rain in the next 4 hours",
        "the rain in the next 4 hours is",
        Count::In(Dimension::Depth),
    ),
    measurement(
        "rain_prob_tomorrow",
        "Chance of rain tomorrow",
        "the chance of rain tomorrow is",
        Count::Percent,
    ),
    measurement(
        "rain3day_weighted_in",
        "Rain in the next 3 days, by its chance",
        "the likely rain in the next 3 days is",
        Count::In(Dimension::Depth),
    ),
    measurement(
        "days_since_rain",
        "Days since it rained",
        "it has not rained for",
        Count::Days,
    ),
    measurement(
        "wind_now_mph",
        "Wind now",
        "the wind is",
        Count::In(Dimension::Wind),
    ),
    measurement(
        "wind_max_today_mph",
        "Strongest wind today",
        "today's strongest wind is",
        Count::In(Dimension::Wind),
    ),
    measurement(
        "temp_now_f",
        "Temperature now",
        "the temperature is",
        Count::In(Dimension::Temp),
    ),
    measurement(
        "temp_min24h_f",
        "Lowest temperature in the next 24 hours",
        "the lowest temperature in the next 24 hours is",
        Count::In(Dimension::Temp),
    ),
    measurement(
        "temp_max3day_f",
        "Highest temperature in the next 3 days",
        "the highest temperature in the next 3 days is",
        Count::In(Dimension::Temp),
    ),
    measurement(
        "humidity_now_pct",
        "Humidity now",
        "the humidity is",
        Count::Percent,
    ),
];

/// What is stored, and what is read between the measurement and its limit.
const OPS: &[(&str, &str)] = &[
    ("gt", "is above"),
    ("gte", "is at least"),
    ("lt", "is below"),
    ("lte", "is at most"),
];

/// The same comparison inside a rule's sentence. A stretch of days is more
/// or less than seven, never above or below it.
fn op_said(stored: &str, count: Count) -> Option<&'static str> {
    Some(match (stored, count) {
        ("gt", Count::Days) => "more than",
        ("lt", Count::Days) => "less than",
        ("gt", _) => "above",
        ("lt", _) => "below",
        ("gte", _) => "at least",
        ("lte", _) => "at most",
        _ => return None,
    })
}

fn metric(stored: &str) -> Option<&'static Measurement> {
    METRICS.iter().find(|m| m.stored == stored)
}

fn metric_count(stored: &str) -> Count {
    metric(stored).map_or(Count::Percent, |m| m.count)
}

/// One comparison in the editor.
#[derive(Clone, Copy)]
struct Row {
    /// Tells the rows apart while they come and go.
    key: usize,
    metric: RwSignal<String>,
    op: RwSignal<String>,
    value: RwSignal<Option<f64>>,
}

impl Row {
    fn new(key: usize, metric: &str, op: &str, value: Option<f64>) -> Self {
        Self {
            key,
            metric: RwSignal::new(metric.to_string()),
            op: RwSignal::new(op.to_string()),
            value: RwSignal::new(value),
        }
    }
}

/// Only represent expressions this editor can round-trip without dropping terms.
fn simple_conditions(
    condition: Option<&serde_json::Value>,
) -> Option<(&'static str, Vec<serde_json::Value>)> {
    let condition = condition?;
    let (mode, rows) = if condition.get("compare").is_some() {
        ("all", vec![condition.clone()])
    } else if let Some(rows) = condition.get("all").and_then(|v| v.as_array()) {
        ("all", rows.clone())
    } else {
        ("any", condition.get("any")?.as_array()?.clone())
    };
    if rows.is_empty()
        || rows.iter().any(|row| {
            let Some(c) = row.get("compare") else {
                return true;
            };
            !METRICS
                .iter()
                .any(|m| Some(m.stored) == c.get("metric").and_then(|v| v.as_str()))
                || !OPS
                    .iter()
                    .any(|(op, _)| Some(*op) == c.get("op").and_then(|v| v.as_str()))
                || c.get("value").and_then(|v| v.as_f64()).is_none()
        })
    {
        return None;
    }
    Some((mode, rows))
}

/// Where the rules are in the configuration.
const RULES: &str = "/conditions/rules";

fn rule_list(config: &serde_json::Value) -> Vec<serde_json::Value> {
    config
        .pointer(RULES)
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

/// A rule as it is stored now, with what was changed in its form on top:
/// `opened` is what the form held at first. A condition, an action and a scope
/// are one choice each.
fn with_typed(
    now: &serde_json::Value,
    opened: &serde_json::Value,
    typed: serde_json::Value,
) -> serde_json::Value {
    let mut rule = now.clone();
    if let serde_json::Value::Object(typed) = typed {
        for (field, value) in typed {
            if opened.get(&field) != Some(&value) {
                rule[field] = value;
            }
        }
    }
    rule
}

#[cfg(feature = "hydrate")]
const RULES_CHANGED: &str = "Rules changed elsewhere.";

#[cfg(feature = "hydrate")]
async fn persist_rules(
    before: Vec<serde_json::Value>,
    next: Vec<serde_json::Value>,
) -> Result<
    (
        serde_json::Value,
        crate::components::config_client::SaveOutcome,
    ),
    String,
> {
    let (_, result) = crate::components::config_client::change(|fresh| {
        if rule_list(fresh) != before {
            return Err(RULES_CHANGED.into());
        }
        fresh["conditions"]["rules"] = serde_json::json!(next);
        Ok(())
    })
    .await?;
    // Keep the server's normalized representation for the next conflict check
    // (including numeric/default-field normalization), not the submitted JSON.
    let saved = crate::components::config_client::get_config()
        .await
        .map_err(|e| format!("Current rules could not be reloaded after saving. {e}"))?;
    Ok((saved, result))
}

/// How much longer or shorter a run gets: "25% longer". None as usual.
fn stretch(factor: f64) -> Option<String> {
    let percent = ((factor - 1.0) * 100.0).round();
    match percent {
        p if p > 0.0 => Some(format!("{p:.0}% longer")),
        p if p < 0.0 => Some(format!("{:.0}% shorter", -p)),
        _ => None,
    }
}

/// A stored rule in one sentence, for its row.
fn rule_summary(rule: &serde_json::Value, config: &serde_json::Value, p: UnitPrefs) -> String {
    let Some((mode, rows)) = simple_conditions(rule.get("condition")) else {
        return "Has conditions inside conditions. Change it in the configuration file."
            .to_string();
    };
    let said: Vec<String> = rows
        .iter()
        .filter_map(|row| {
            let compare = row.get("compare")?;
            let Measurement { said, count, .. } = metric(compare.get("metric")?.as_str()?)?;
            let op = op_said(compare.get("op")?.as_str()?, *count)?;
            let limit = count.said(compare.get("value")?.as_f64()?, p);
            Some(format!("{said} {op} {limit}"))
        })
        .collect();
    let action = match rule.get("action") {
        Some(serde_json::Value::String(s)) if s == "skip" => "Skip".to_string(),
        Some(serde_json::Value::String(s)) if s == "extend" => {
            "Mark the day as extended".to_string()
        }
        Some(v) if v.get("adjust_multiplier").is_some() => {
            let factor = v
                .pointer("/adjust_multiplier/factor")
                .and_then(|x| x.as_f64())
                .unwrap_or(1.0);
            stretch(factor).map_or("Water as usual".to_string(), |by| format!("Water {by}"))
        }
        _ => "Do nothing".to_string(),
    };
    let zones = rule
        .pointer("/scope/zones")
        .and_then(|v| v.as_array())
        .map(|zones| {
            let names: Vec<String> = zones
                .iter()
                .filter_map(|slug| Some(zone_name(config, slug.as_str()?)))
                .collect();
            match names.is_empty() {
                true => " For no zone yet.".to_string(),
                false => format!(" Only {}.", names.join(", ")),
            }
        })
        .unwrap_or_default();
    let joiner = if mode == "any" { " or " } else { " and " };
    format!("{action} when {}.{zones}", said.join(joiner))
}

/// Rules to start from. Each is added as a rule like any other, and its row
/// says in the same words what it does.
#[derive(Clone, Copy)]
struct RuleTemplate {
    name: &'static str,
    json: &'static str,
}

const RULE_TEMPLATES: &[RuleTemplate] = &[
    RuleTemplate {
        name: "Skip after heavy rain",
        json: r#"{"id":"skip_heavy_rain","name":"Skip after heavy rain","enabled":true,"scope":"all_zones","condition":{"compare":{"metric":"rain_today_in","op":"gt","value":0.5}},"action":"skip"}"#,
    },
    RuleTemplate {
        name: "Skip cold mornings",
        json: r#"{"id":"skip_cold_morning","name":"Skip cold mornings","enabled":true,"scope":"all_zones","condition":{"compare":{"metric":"temp_now_f","op":"lt","value":45.0}},"action":"skip"}"#,
    },
    RuleTemplate {
        name: "Skip in the wind",
        json: r#"{"id":"skip_windy","name":"Skip in the wind","enabled":true,"scope":"all_zones","condition":{"compare":{"metric":"wind_now_mph","op":"gt","value":12.0}},"action":"skip"}"#,
    },
    RuleTemplate {
        name: "Skip while the soil is moist",
        json: r#"{"id":"skip_soil_wet","name":"Skip while the soil is moist","enabled":true,"scope":"all_zones","condition":{"compare":{"metric":"zone_soil_pct","op":"gt","value":70.0}},"action":"skip"}"#,
    },
    RuleTemplate {
        name: "More in a heat wave",
        json: r#"{"id":"heat_boost","name":"More in a heat wave","enabled":true,"scope":"all_zones","condition":{"compare":{"metric":"temp_max3day_f","op":"gt","value":95.0}},"action":{"adjust_multiplier":{"factor":1.25}}}"#,
    },
    RuleTemplate {
        name: "More in a dry spell",
        json: r#"{"id":"dry_spell","name":"More in a dry spell","enabled":true,"scope":"all_zones","condition":{"compare":{"metric":"days_since_rain","op":"gt","value":7.0}},"action":{"adjust_multiplier":{"factor":1.25}}}"#,
    },
];

/// The rules as they are stored, and the one way every row changes them.
#[derive(Clone, Copy)]
struct RuleList {
    config: RwSignal<serde_json::Value>,
    busy: RwSignal<bool>,
    loading: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    editing: RwSignal<Option<usize>>,
    toast: ToastHub,
    came_back: CameBack,
}

impl RuleList {
    fn rules(self) -> Vec<serde_json::Value> {
        rule_list(&self.config.get_untracked())
    }

    /// A change can be sent: the rules are here and no other change is out.
    fn ready(self) -> bool {
        !(self.busy.get_untracked()
            || self.loading.get_untracked()
            || self.config.get_untracked().is_null())
    }

    /// Change the rules and save them.
    fn change(self, f: impl FnOnce(&mut Vec<serde_json::Value>)) {
        self.save(f, None);
    }

    /// Delete at once and offer to put the rule back. A rule holds nothing
    /// that is lost on the way, so Undo restores all of it, in its place.
    fn delete(self, idx: usize) {
        let Some(rule) = self.rules().get(idx).cloned() else {
            return;
        };
        let row = DeletedRow::new(RULES, idx, rule);
        self.save(
            move |rules| {
                if idx < rules.len() {
                    rules.remove(idx);
                }
            },
            Some(row),
        );
    }

    #[cfg(feature = "hydrate")]
    fn put_back(self, row: DeletedRow) {
        let Some(editing) = self.editing.try_get_untracked() else {
            // The page is gone, its notice is not.
            leptos::task::spawn_local(row.bring_back(self.toast, self.came_back));
            return;
        };
        if !self.ready() || editing.is_some() {
            let again = move || self.put_back(row.clone());
            self.toast
                .undo("Finish the rule you have open, then use Undo.", again);
            return;
        }
        self.change(move |rules| row.insert_into(rules));
    }

    /// One read-modify-write for every change. With `deleted`, the notice
    /// names the rule and carries Undo; the row leaves or comes back as a move
    /// instead of a jump.
    fn save(self, f: impl FnOnce(&mut Vec<serde_json::Value>), deleted: Option<DeletedRow>) {
        if !self.ready() {
            return;
        }
        let before = self.rules();
        let mut next = before.clone();
        f(&mut next);
        #[cfg(feature = "hydrate")]
        {
            use crate::components::ui::{with_move, Move};
            let rows_change = before.len() != next.len();
            self.busy.set(true);
            self.error.set(None);
            leptos::task::spawn_local(async move {
                match persist_rules(before, next).await {
                    Ok((saved, outcome)) => {
                        if rows_change {
                            with_move(Move::Rows, move || self.config.set(saved));
                        } else {
                            self.config.set(saved);
                        }
                        match deleted {
                            Some(row) => {
                                let said = format!("{} deleted.", row.name());
                                self.toast.undo(outcome.confirmation(&said), move || {
                                    self.put_back(row.clone())
                                });
                            }
                            None => self.toast.success(outcome.save_confirmation()),
                        }
                    }
                    Err(e) => {
                        if let Ok(current) = crate::components::config_client::get_config().await {
                            self.config.set(current);
                        }
                        let e = if e == RULES_CHANGED {
                            format!("{e} The list shows the current ones.")
                        } else {
                            e
                        };
                        self.error
                            .set(Some(format!("Could not confirm the rule change. {e}")));
                    }
                }
                self.busy.set(false);
            });
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = (
            next,
            deleted,
            self.error,
            self.editing,
            self.toast,
            self.came_back,
        );
    }
}

#[component]
pub fn ConditionsSection(snap: ReadSignal<IrrigationSnapshot>) -> impl IntoView {
    let config = RwSignal::new(super::RuleRows::config());
    let loading = RwSignal::new(config.with_untracked(serde_json::Value::is_null));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let retry = RwSignal::new(0_u32);
    let prefs = use_unit_prefs();
    // The rule that is open: its place in the list, usize::MAX for a new one.
    let editing: RwSignal<Option<usize>> = RwSignal::new(None);
    // What the sheet holds. It stays there while the sheet slides out.
    let shown: RwSignal<Option<usize>> = RwSignal::new(None);
    let open = RwSignal::new(false);
    let edit = move |idx: usize| {
        editing.set(Some(idx));
        shown.set(Some(idx));
        open.set(true);
    };
    Effect::new(move |_| {
        if !open.get() {
            editing.set(None);
        }
    });

    let came_back = use_came_back();
    #[cfg(feature = "hydrate")]
    Effect::new(move |before: Option<u32>| {
        use crate::components::ui::{with_move, Move};
        retry.get();
        let count = came_back.count();
        // The page came with them.
        if before.is_none() && !loading.get_untracked() {
            return count;
        }
        let quiet = before.is_some_and(|seen| seen != count);
        loading.set(!quiet);
        error.set(None);
        leptos::task::spawn_local(async move {
            match crate::components::config_client::get_config().await {
                Ok(v) if quiet => with_move(Move::Rows, move || config.set(v)),
                Ok(v) => config.set(v),
                Err(e) => error.set(Some(format!("Rules could not be loaded. {e}"))),
            }
            loading.set(false);
        });
        count
    });
    #[cfg(not(feature = "hydrate"))]
    let _ = config;

    let list = RuleList {
        config,
        busy,
        loading,
        error,
        editing,
        toast: crate::components::ui::use_toast(),
        came_back,
    };

    let rules_view = move || {
        let cfg = config.get();
        let rules = cfg
            .get("conditions")
            .and_then(|c| c.get("rules"))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if rules.is_empty() {
            return view! {
                <li class="empty-note">"No rules of your own yet. Add one, or start from an example below."</li>
            }.into_any();
        }
        let total = rules.len();
        rules
            .into_iter()
            .enumerate()
            .map(|(idx, r)| {
                let name = row_name(&r).to_string();
                let row = row_style("rule", r.get("id").and_then(|v| v.as_str()).unwrap_or(&idx.to_string()));
                let enabled = r.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                let summary = rule_summary(&r, &cfg, prefs.get());
                let editable = simple_conditions(r.get("condition")).is_some();
                let del = move |_| list.delete(idx);
                let toggle = move |()| {
                    list.change(|arr| {
                        if let Some(r) = arr.get_mut(idx) {
                            let cur = r.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                            r["enabled"] = serde_json::Value::Bool(!cur);
                        }
                    });
                };
                let up = move |_| { list.change(|arr| { if idx > 0 && idx < arr.len() { arr.swap(idx, idx - 1); } }); };
                let down = move |_| { list.change(|arr| { if idx + 1 < arr.len() { arr.swap(idx, idx + 1); } }); };
                view! {
                    <li class="cond-row cond-row--rule" class:cond-row--off=!enabled style=row>
                        <div class="cond-row__order">
                            <button type="button" class="cond-row__arrow" aria-label="Move rule earlier" title="Move up" on:click=up disabled=move || idx == 0 || busy.get() || editing.get().is_some()>{"\u{25B2}"}</button>
                            <button type="button" class="cond-row__arrow" aria-label="Move rule later" title="Move down" on:click=down disabled=move || idx + 1 == total || busy.get() || editing.get().is_some()>{"\u{25BC}"}</button>
                        </div>
                        <Switch
                            name=format!("{name} rule")
                            on=Signal::stored(enabled)
                            disabled=Signal::derive(move || busy.get() || editing.get().is_some())
                            on_press=Callback::new(toggle)
                        />
                        <div class="cond-row__text">
                            <span class="cond-row__name">{name.clone()}</span>
                            <span class="cond-row__sum">{summary}</span>
                        </div>
                        <div class="cond-row__actions">
                        <Button variant="ghost" disabled=Signal::derive(move || busy.get() || editing.get().is_some() || !editable) on_click=Callback::new(move |_| edit(idx))>"Edit"</Button>
                        <Button variant="ghost" disabled=Signal::derive(move || busy.get() || editing.get().is_some()) on_click=Callback::new(del)>"Delete"</Button>
                        </div>
                    </li>
                }
            })
            .collect_view()
            .into_any()
    };

    view! {
        <section class="rulelab-conditions">
            <div class="rulelab-conditions__head">
                <h2 class="rulelab__section-title">"Your own rules"</h2>
                // The open form has the main button, as on every page with one.
                <Button variant=Signal::derive(move || if open.get() { "secondary" } else { "primary" }.to_string())
                    disabled=Signal::derive(move || busy.get() || loading.get() || config.get().is_null() || editing.get().is_some())
                    on_click=Callback::new(move |_| edit(usize::MAX))>"+ New rule"</Button>
            </div>
            <p class="sensors-section__hint">
                "A rule can skip a zone or change how long it runs. It never gets past a safety check. Rules are read from top to bottom, and the first one that skips decides."
            </p>
            <Show when=move || loading.get()><p role="status">"Loading your rules…"</p></Show>
            <Show when=move || busy.get()><p role="status">"Saving rule…"</p></Show>
            <Show when=move || error.get().is_some()>
                <div class="rulelab-load-error" role="alert"><p>{move || error.get().unwrap_or_default()}</p>
                    <Button variant="ghost" disabled=Signal::derive(move || busy.get() || editing.get().is_some() || loading.get())
                        on_click=Callback::new(move |_| retry.update(|n| *n += 1))>"Reload your rules"</Button>
                </div>
            </Show>
            <Show when=move || !loading.get() && !config.get().is_null()><ul class="cond-list">{rules_view}</ul></Show>

            <section class="rule-templates" aria-labelledby="rule-templates-title">
                <h3 id="rule-templates-title" class="rule-templates__title">"Example rules"</h3>
                <div class="rule-templates__grid">
                    {RULE_TEMPLATES.iter().map(|t| {
                        let tpl = *t;
                        let add = move |_| {
                            let rule: serde_json::Value = serde_json::from_str(tpl.json).expect("template json");
                            list.change(|arr| {
                                let mut r = rule.clone();
                                let base = r.get("id").and_then(|v| v.as_str()).unwrap_or("rule");
                                let mut suffix = arr.len();
                                while arr.iter().any(|v| v.get("id").and_then(|v| v.as_str()) == Some(format!("{base}_{suffix}").as_str())) { suffix += 1; }
                                r["id"] = serde_json::json!(format!("{base}_{suffix}"));
                                arr.push(r);
                            });
                        };
                        view! {
                            <div class="rule-template">
                                <div class="rule-template__text">
                                    <span class="rule-template__name">{t.name}</span>
                                    <span class="rule-template__desc">{move || {
                                        let rule: serde_json::Value =
                                            serde_json::from_str(tpl.json).expect("template json");
                                        rule_summary(&rule, &serde_json::Value::Null, prefs.get())
                                    }}</span>
                                </div>
                                <Button variant="secondary" disabled=Signal::derive(move || busy.get() || loading.get() || config.get().is_null() || editing.get().is_some()) on_click=Callback::new(add)>"Add"</Button>
                            </div>
                        }
                    }).collect_view()}
                </div>
            </section>

            <Sheet
                open=open
                title=Signal::derive(move || {
                    let name = shown.get().and_then(|idx| {
                        config.with(|cfg| cfg.pointer(RULES)?.get(idx).map(|r| row_name(r).to_string()))
                    });
                    name.map_or("New rule".to_string(), |name| format!("Edit {name}"))
                })
                variant=SheetVariant::Drawer
            >
                {move || shown.get().map(|idx| {
                    let existing = config.get_untracked().pointer(RULES).and_then(|rules| rules.get(idx)).cloned();
                    view! {
                        <ConditionRuleEditor
                            snap=snap
                            config=config
                            idx=idx
                            existing=existing
                            on_done=Callback::new(move |()| open.set(false))
                        />
                    }
                })}
            </Sheet>
        </section>
    }
}

#[component]
fn ConditionRuleEditor(
    snap: ReadSignal<IrrigationSnapshot>,
    config: RwSignal<serde_json::Value>,
    idx: usize,
    existing: Option<serde_json::Value>,
    on_done: Callback<()>,
) -> impl IntoView {
    // Compare against the list the editor actually opened, not a later render.
    let original_rules = RwSignal::new(rule_list(&config.get_untracked()));
    // Seed from existing or sensible defaults.
    let seed_id = existing
        .as_ref()
        .and_then(|r| r.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let opened = StoredValue::new((idx != usize::MAX).then(|| seed_id.clone()));
    let seed_name = existing
        .as_ref()
        .and_then(|r| r.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let seed_enabled = existing
        .as_ref()
        .and_then(|r| r.get("enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    // Match mode + rows.
    let cond = existing.as_ref().and_then(|r| r.get("condition"));
    let (seed_mode, seed_rows) = simple_conditions(cond).unwrap_or(("all", Vec::new()));
    let mut rows_seed: Vec<Row> = seed_rows
        .iter()
        .enumerate()
        .filter_map(|(key, r)| {
            let c = r.get("compare")?;
            Some(Row::new(
                key,
                c.get("metric")?.as_str()?,
                c.get("op")?.as_str()?,
                c.get("value")?.as_f64(),
            ))
        })
        .collect();
    if rows_seed.is_empty() {
        rows_seed.push(Row::new(0, "rain_today_in", "gt", Some(0.5)));
    }

    // Action seed.
    let (seed_action, seed_factor) = match existing.as_ref().map(|r| r.get("action")) {
        Some(Some(serde_json::Value::String(s))) if s == "extend" => ("extend", 1.0),
        Some(Some(v)) if v.get("adjust_multiplier").is_some() => (
            "adjust",
            v.get("adjust_multiplier")
                .and_then(|a| a.get("factor"))
                .and_then(|x| x.as_f64())
                .unwrap_or(0.8),
        ),
        _ => ("skip", 1.0),
    };
    // Scope seed.
    let scope = existing.as_ref().and_then(|r| r.get("scope"));
    let (seed_scope, seed_zones) = match scope {
        Some(v) if v.get("zones").is_some() => (
            "zones",
            v.get("zones")
                .and_then(|z| z.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        ),
        _ => ("all_zones", Vec::new()),
    };

    let id = RwSignal::new(seed_id);
    let name = RwSignal::new(seed_name);
    let enabled = RwSignal::new(seed_enabled);
    let mode = RwSignal::new(seed_mode.to_string());
    let next_key = StoredValue::new(rows_seed.len());
    let rows = RwSignal::new(rows_seed);
    // A row added by a press belongs to the editor, like the first ones.
    let owner = Owner::current();
    let add_row = move |_| {
        let key = next_key.get_value();
        next_key.set_value(key + 1);
        let fresh = || Row::new(key, "rain_prob_tomorrow", "gt", Some(60.0));
        let row = match &owner {
            Some(owner) => owner.with(fresh),
            None => fresh(),
        };
        rows.update(|rows| rows.push(row));
    };
    let action = RwSignal::new(seed_action.to_string());
    let factor = RwSignal::new(seed_factor);
    let scope_mode = RwSignal::new(seed_scope.to_string());
    let scope_zones = RwSignal::new(seed_zones);
    let error = RwSignal::new(String::new());
    let saving = RwSignal::new(false);

    // The rule as the form holds it.
    let in_form = move |rid: String| {
        let compares: Vec<serde_json::Value> = rows
            .get_untracked()
            .iter()
            .map(|r| {
                serde_json::json!({"compare": {
                    "metric": r.metric.get_untracked(),
                    "op": r.op.get_untracked(),
                    "value": r.value.get_untracked(),
                }})
            })
            .collect();
        let condition = if mode.get_untracked() == "any" {
            serde_json::json!({ "any": compares })
        } else {
            serde_json::json!({ "all": compares })
        };
        let action_json = match action.get_untracked().as_str() {
            "extend" => serde_json::json!("extend"),
            "adjust" => {
                serde_json::json!({ "adjust_multiplier": { "factor": factor.get_untracked() } })
            }
            _ => serde_json::json!("skip"),
        };
        let scope_json = if scope_mode.get_untracked() == "zones" {
            serde_json::json!({ "zones": scope_zones.get_untracked() })
        } else {
            serde_json::json!("all_zones")
        };
        serde_json::json!({
            "id": rid,
            "name": name.get_untracked(),
            "enabled": enabled.get_untracked(),
            "scope": scope_json,
            "condition": condition,
            "action": action_json,
        })
    };
    let at_first = StoredValue::new(in_form(id.get_untracked()));
    // Somebody else changed the rules while this one was open.
    let behind = RwSignal::new(false);

    let on_save = move |_| {
        if saving.get_untracked() {
            return;
        }
        error.set(String::new());
        if rows.with_untracked(|rows| rows.iter().any(|r| r.value.get_untracked().is_none())) {
            error.set("Give every condition a number.".into());
            return;
        }
        if scope_mode.get_untracked() == "zones" && scope_zones.with_untracked(Vec::is_empty) {
            error.set("Choose at least one zone, or all of them.".into());
            return;
        }
        if action.get_untracked() == "adjust" && !(0.5..=1.5).contains(&factor.get_untracked()) {
            error.set("A run can be 50 to 150% of its usual length.".into());
            return;
        }
        let mut rid = id.get().trim().to_string();
        if rid.is_empty() {
            // Derive a slug from the name for new rules.
            rid = name
                .get()
                .trim()
                .to_lowercase()
                .replace(|c: char| !c.is_alphanumeric(), "_");
            if rid.is_empty() {
                error.set("Give the rule a name.".into());
                return;
            }
        }
        let entry = in_form(rid);
        let before = original_rules.get_untracked();
        // By its id: a changed list can have the rule in another place.
        let at = opened.get_value().and_then(|id| {
            let has_it = |r: &serde_json::Value| r.get("id").and_then(|v| v.as_str()) == Some(&*id);
            before.iter().position(has_it)
        });
        if before
            .iter()
            .enumerate()
            .any(|(i, r)| Some(i) != at && r.get("id") == entry.get("id"))
        {
            error.set("A rule with this name already exists. Choose another name.".into());
            return;
        }
        let mut next = before.clone();
        match at {
            Some(at) if behind.get_untracked() => {
                next[at] = at_first.with_value(|first| with_typed(&before[at], first, entry));
            }
            Some(at) => next[at] = entry,
            None => next.push(entry),
        }
        #[cfg(feature = "hydrate")]
        {
            saving.set(true);
            let toast = crate::components::ui::use_toast();
            leptos::task::spawn_local(async move {
                match persist_rules(before, next).await {
                    Ok((saved, outcome)) => {
                        config.set(saved);
                        toast.success(outcome.save_confirmation());
                        on_done.run(());
                    }
                    Err(mut e) => {
                        if e == RULES_CHANGED {
                            // Another Save puts this rule into the current ones.
                            if let Ok(now) = crate::components::config_client::get_config().await {
                                original_rules.set(rule_list(&now));
                                behind.set(true);
                                e.push_str(" What you typed is still here. Save again to use it.");
                            }
                        }
                        error.set(format!("Rule was not confirmed saved. {e}"));
                        saving.set(false);
                    }
                }
            });
        }
    };

    // Live "would fire now?", answered by the ENGINE's own evaluator.
    //
    // This used to resolve each metric and apply each operator here, a
    // second implementation of `engine::conditions` that had already lost
    // its three-valued logic: it returned a number for the 24-hour low
    // whether or not the forecast reported one, so a yard with no
    // overnight low previewed a freeze rule as firing while the live
    // evaluation held it Unknown. The evaluator is shared now, so the
    // preview runs the same code the morning check runs, retaining Unknown.
    // A missing soil term stays in the expression; a known true ANY term or
    // known false ALL term can still decide the result.
    let would_fire = move || {
        use crate::engine::conditions::{preview_expr, ConditionCtx, ConditionExpr};
        let s = snap.get();
        let rs = rows.get();
        let terms: Vec<ConditionExpr> = rs
            .iter()
            .filter_map(|r| {
                Some(ConditionExpr::Compare {
                    metric: serde_json::from_value(serde_json::json!(r.metric.get())).ok()?,
                    op: serde_json::from_value(serde_json::json!(r.op.get())).ok()?,
                    value: r.value.get()?,
                })
            })
            .collect();
        if terms.is_empty() || terms.len() != rs.len() {
            return None;
        }
        let inputs = crate::engine::skip_rules::inputs_from_skipcheck(&s.skip_check);
        // There is no yard-wide probe. Keep that evidence unknown.
        let zone = crate::engine::skip_rules::ZoneSoil {
            slug: String::new(),
            name: String::new(),
            pct: None,
            saturation_pct: 0.0,
            target_min_pct: 0.0,
            probe_configured: false,
            governed_by_soil_model: false,
            planning_forecast_unavailable: false,
            sprinkler_type: Default::default(),
        };
        let ctx = ConditionCtx {
            i: &inputs,
            zone: &zone,
        };
        let expr = if mode.get() == "any" {
            ConditionExpr::Any(terms)
        } else {
            ConditionExpr::All(terms)
        };
        preview_expr(&expr, &ctx)
    };

    let prefs = use_unit_prefs();
    let condition = move |row: Row| {
        let count = Signal::derive(move || row.metric.with(|m| metric_count(m)));
        view! {
            <div class="cond-rows__row">
                <Choice
                    value=row.metric
                    options=Signal::stored(METRICS.iter().map(|m| Opt::new(m.stored, m.name)).collect::<Vec<_>>())
                    name="Measurement"
                />
                <Choice value=row.op options=fixed(OPS) name="Comparison"/>
                <div class="cond-rows__limit">
                    // The field reads and writes in the unit of what is measured,
                    // so it is a new one when that changes.
                    {move || {
                        let on_input = Callback::new(move |v| row.value.set(v));
                        match count.get().dimension() {
                            Some(dim) => view! { <NumberInput value=row.value on_input=on_input dim=dim name="Limit"/> }.into_any(),
                            None => view! { <NumberInput value=row.value on_input=on_input name="Limit"/> }.into_any(),
                        }
                    }}
                    <span class="cond-rows__unit">{move || count.get().unit(prefs.get())}</span>
                </div>
                <Show when=move || rows.with(|rows| rows.len() > 1)>
                    <Button
                        variant="ghost"
                        size="sm"
                        aria_label="Remove this condition"
                        on_click=Callback::new(move |_| rows.update(|rows| rows.retain(|r| r.key != row.key)))
                    >
                        "Remove"
                    </Button>
                </Show>
            </div>
        }
    };

    view! {
        <div class="cond-editor">
            <fieldset class="cond-editor__fields" disabled=move || saving.get()>
                <legend class="sr-only">"The rule"</legend>
                <FormField label="Name">
                    <input
                        type="text"
                        class="ui-input"
                        placeholder="Skip the front yard when it is wet"
                        prop:value=move || name.get()
                        on:input=move |ev| name.set(event_target_value(&ev))
                    />
                </FormField>
                <Toggle checked=enabled id="rule-enabled" label="Switched on"/>

                <FormPart title="When">
                    <Show when=move || rows.with(|rows| rows.len() > 1)>
                        <FormField label="How the conditions count">
                            <Choice
                                value=mode
                                options=fixed(&[("all", "All of them must hold"), ("any", "One of them is enough")])
                            />
                        </FormField>
                    </Show>
                    <div class="cond-rows">
                        <For each=move || rows.get() key=|row| row.key children=condition/>
                    </div>
                    <div class="cond-rows__add">
                        <Button variant="secondary" size="sm" on_click=Callback::new(add_row)>"Add a condition"</Button>
                    </div>
                    <p class="form-effect cond-editor__preview" role="status">
                        {move || match would_fire() {
                            Some(true) => "True right now, so the rule would act.",
                            Some(false) => "Not true right now, so the rule would do nothing.",
                            None => "Not known right now: a reading is missing, or it depends on the zone's own soil.",
                        }}
                    </p>
                </FormPart>

                <FormPart title="Then">
                    <FormField label="What happens">
                        <Choice
                            value=action
                            options=fixed(&[
                                ("skip", "Skip the watering"),
                                ("adjust", "Water longer or shorter"),
                                ("extend", "Only mark the day as extended"),
                            ])
                        />
                    </FormField>
                    <Show when=move || action.with(|a| a == "adjust")>
                        <FormField label="Length of the run (% of usual)">
                            <NumberInput
                                value=Signal::derive(move || Some((factor.get() * 100.0).round()))
                                on_input=Callback::new(move |v: Option<f64>| if let Some(v) = v { factor.set(v / 100.0) })
                                min=50.0
                                max=150.0
                                step=5.0
                            />
                        </FormField>
                        <p class="form-effect">
                            {move || stretch(factor.get()).map_or("As long as usual.".to_string(), |by| format!("The run gets {by}."))}
                        </p>
                    </Show>
                    <FormField label="Zones">
                        <Choice value=scope_mode options=fixed(&[("all_zones", "All zones"), ("zones", "Only some zones")])/>
                    </FormField>
                    <Show when=move || scope_mode.with(|s| s == "zones")>
                        <Checks
                            value=scope_zones
                            options=Signal::derive(move || config.with(zone_options))
                            name="Zones of this rule"
                        />
                    </Show>
                </FormPart>
            </fieldset>
            <FormActions why=error>
                <Button variant="secondary" disabled=Signal::derive(move || saving.get()) on_click=Callback::new(move |_| on_done.run(()))>"Cancel"</Button>
                <Button variant="primary" loading=Signal::derive(move || saving.get()) on_click=Callback::new(on_save)>"Save rule"</Button>
            </FormActions>
        </div>
    }
}

#[cfg(test)]
mod template_tests {
    use super::{rule_summary, simple_conditions, with_typed, RULE_TEMPLATES};
    use crate::components::units_fmt::{IMPERIAL, METRIC};
    use crate::engine::conditions::ConditionRule;

    #[test]
    fn a_rule_reads_as_a_sentence_in_the_viewers_units() {
        let config = serde_json::json!({ "zones": {
            "front": { "display_name": "Front Lawn" }, "back_yard": {},
        } });
        let compare = |metric: &str, op: &str, value: f64| serde_json::json!({ "compare": { "metric": metric, "op": op, "value": value } });
        let wind = compare("wind_now_mph", "gt", 12.0);
        let mut rule = serde_json::json!({ "condition": wind, "action": "skip" });
        assert_eq!(
            rule_summary(&rule, &config, IMPERIAL),
            "Skip when the wind is above 12 mph."
        );
        assert_eq!(
            rule_summary(&rule, &config, METRIC),
            "Skip when the wind is above 19.3 km/h."
        );
        rule["condition"] = serde_json::json!({ "any": [
            compare("temp_max3day_f", "gte", 95.0), compare("zone_soil_pct", "lt", 40.0),
        ] });
        rule["action"] = serde_json::json!({ "adjust_multiplier": { "factor": 1.25 } });
        rule["scope"] = serde_json::json!({ "zones": ["front", "back_yard"] });
        assert_eq!(
            rule_summary(&rule, &config, IMPERIAL),
            "Water 25% longer when the highest temperature in the next 3 days is at least 95°F \
             or the zone's soil moisture is below 40%. Only Front Lawn, Back Yard."
        );
        rule["action"]["adjust_multiplier"]["factor"] = serde_json::json!(0.8);
        assert!(rule_summary(&rule, &config, IMPERIAL).starts_with("Water 20% shorter when"));
        rule["condition"] = serde_json::json!({ "not": compare("zone_soil_pct", "lt", 40.0) });
        assert!(rule_summary(&rule, &config, IMPERIAL).contains("configuration file"));
        rule["scope"] = serde_json::json!("all_zones");
        rule["action"] = serde_json::json!("skip");
        for (op, said) in [
            ("gt", "more than"),
            ("gte", "at least"),
            ("lt", "less than"),
            ("lte", "at most"),
        ] {
            rule["condition"] = compare("days_since_rain", op, 7.0);
            assert_eq!(
                rule_summary(&rule, &config, IMPERIAL),
                format!("Skip when it has not rained for {said} 7 days.")
            );
        }
    }

    /// A rule turned off and scoped by somebody else, with its condition
    /// changed here: saving it must not turn it on again.
    #[test]
    fn a_condition_typed_over_a_changed_rule_leaves_the_rest_as_it_is() {
        let rule = |enabled: bool, scope: serde_json::Value, condition: serde_json::Value| {
            serde_json::json!({ "id": "r", "name": "Wind", "enabled": enabled,
                "scope": scope, "condition": condition, "action": "skip" })
        };
        let (any, all) = (
            serde_json::json!({ "any": [1] }),
            serde_json::json!({ "all": [2] }),
        );
        let (everywhere, lawn) = (
            serde_json::json!("all_zones"),
            serde_json::json!({ "zones": ["lawn"] }),
        );
        let opened = rule(true, everywhere.clone(), all.clone());
        let typed = rule(true, everywhere, any.clone());
        let now = rule(false, lawn.clone(), all);
        assert_eq!(with_typed(&now, &opened, typed), rule(false, lawn, any));
    }

    #[test]
    fn every_template_deserializes_into_a_real_rule() {
        for t in RULE_TEMPLATES {
            let r: ConditionRule = serde_json::from_str(t.json)
                .unwrap_or_else(|e| panic!("template '{}' invalid: {e}", t.name));
            assert!(r.enabled, "{} should instantiate enabled", t.name);
        }
    }

    #[test]
    fn every_template_opens_with_its_actual_conditions() {
        for template in RULE_TEMPLATES {
            let original: serde_json::Value = serde_json::from_str(template.json).unwrap();
            let (mode, rows) = simple_conditions(original.get("condition")).unwrap();
            assert_eq!(mode, "all");
            assert_eq!(rows, vec![original["condition"].clone()]);
        }
    }

    #[test]
    fn nested_or_unsupported_conditions_cannot_be_silently_flattened() {
        let compare =
            serde_json::json!({"compare":{"metric":"wind_now_mph","op":"gt","value":12.0}});
        assert!(simple_conditions(Some(
            &serde_json::json!({"all":[compare.clone(),{"any":[compare.clone()]}]})
        ))
        .is_none());
        assert!(simple_conditions(Some(&serde_json::json!({"not":compare.clone()}))).is_none());
        assert!(simple_conditions(Some(&serde_json::json!({"any":[]}))).is_none());
        assert_eq!(
            simple_conditions(Some(&serde_json::json!({"any":[compare.clone()]}))),
            Some(("any", vec![compare]))
        );
    }
}

#[cfg(all(test, feature = "ssr"))]
mod editor_vocabulary_tests {
    use super::{METRICS, OPS};
    use crate::engine::conditions::{CmpOp, Metric};

    /// Every metric and operator this editor offers has to deserialize
    /// into the ENGINE's own enum, because the "would fire now" preview
    /// builds a real `ConditionExpr` and hands it to the engine's
    /// evaluator. A slug the engine does not know is dropped silently
    /// from the expression, which would preview a rule against fewer
    /// terms than it contains, and would save a rule the engine cannot
    /// evaluate at all.
    #[test]
    fn every_offered_metric_and_operator_is_one_the_engine_knows() {
        for super::Measurement {
            stored: slug,
            name: label,
            ..
        } in METRICS
        {
            let parsed: Result<Metric, _> = serde_json::from_value(serde_json::json!(slug));
            assert!(
                parsed.is_ok(),
                "the editor offers {slug} ({label}) but the engine has no such metric"
            );
        }
        for (slug, words) in OPS {
            let parsed: Result<CmpOp, _> = serde_json::from_value(serde_json::json!(slug));
            assert!(
                parsed.is_ok(),
                "the editor offers \"{words}\" as {slug} but the engine has no such operator"
            );
        }
    }

    /// The reverse direction: a metric the engine can evaluate but the
    /// editor never offers is a rule nobody can build in the UI. Kept as
    /// an explicit list so adding one to the engine surfaces here.
    #[test]
    fn the_editor_offers_every_metric_the_engine_evaluates() {
        for m in [
            Metric::RainProbTomorrow,
            Metric::RainNext4hIn,
            Metric::RainTodayIn,
            Metric::Rain3dayWeightedIn,
            Metric::WindNowMph,
            Metric::WindMaxTodayMph,
            Metric::TempNowF,
            Metric::TempMin24hF,
            Metric::TempMax3dayF,
            Metric::HumidityNowPct,
            Metric::DaysSinceRain,
            Metric::ZoneSoilPct,
        ] {
            let slug = serde_json::to_value(m).unwrap();
            let slug = slug.as_str().unwrap();
            assert!(
                METRICS.iter().any(|m| m.stored == slug),
                "the engine evaluates {slug} but the rule editor offers no way to pick it"
            );
        }
    }
}
