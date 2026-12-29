// SettingsZones. Per-zone editor with structured fields (not raw JSON):
// slug + display_name + species + soil_texture + area + sprinkler type
// + measured precip rate + max run time + weekly target + sessions per week
// + controller mapping. Save round-trips through the full Config PUT like
// the Sources/Controllers pages.
//
// List view uses the SettingsCard UI kit so each zone is an
// expandable card with status badges and a read-only details panel;
// the Edit button still opens the structured form.

use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;
use leptos_router::hooks::{use_location, use_navigate};

use crate::components::config_rows::{use_came_back, Removed, RestartNote};
use crate::components::controllers_form::can_scan_zones;
use crate::components::settings::{form_state_url, FormState, SettingsPage};
use crate::components::settings_ui::{
    BadgeTone, SettingsBadge, SettingsCard, SettingsKv, SettingsLoadError, SettingsResult,
};
use crate::components::ui::{
    fixed, row_style, text_number, use_toast, with_move, Button, Choice, ConfirmSheet, FormActions,
    FormField, FormPart, Move, NumberInput, Opt, Panel, PhotoField, Sheet, SheetVariant,
    SkeletonRows,
};
use crate::components::units_fmt::{
    fmt_area_sqft, fmt_rain_amount, fmt_rain_rate_mm, fmt_root_depth_mm, use_unit_prefs, Dimension,
    UnitPrefs,
};
use crate::config::put_back::Removable;
use crate::docs::doc_url;

/// Decode the zone form-state from a raw search string. Like the shared
/// [`parse_form_state`](crate::components::settings::parse_form_state) but also
/// honors the legacy `?zone=<slug>` deep link (zone-detail + sensor "edit zone"
/// links point at it) as an alias for `edit`. Priority: edit -> zone -> add ->
/// Closed. The slug is resolved to the real config key by the seeding Effect.
fn parse_zone_form_state(search: &str) -> FormState {
    let param = |key: &str| -> Option<String> {
        search
            .trim_start_matches('?')
            .split('&')
            .find_map(|kv| kv.strip_prefix(&format!("{key}=")).map(str::to_string))
            .filter(|v| !v.is_empty())
    };
    if let Some(slug) = param("edit").or_else(|| param("zone")) {
        FormState::Edit(slug)
    } else if param("add").is_some() {
        FormState::Add
    } else {
        FormState::Closed
    }
}

#[component]
pub fn SettingsZones() -> impl IntoView {
    view! { <ZoneEditorHost show_list=true/> }
}

/// The same editor on Settings and Zones. Mount once at page scope so live
/// zone updates cannot replace an open draft or its save notification.
#[component]
pub fn ZoneEditorHost(#[prop(default = false)] show_list: bool) -> impl IntoView {
    let config_json = RwSignal::new(serde_json::Value::Null);
    let accepted_config = RwSignal::new(serde_json::Value::Null);
    #[cfg(not(feature = "hydrate"))]
    let _ = accepted_config;
    let saving = RwSignal::new(false);
    let result_msg = RwSignal::new(String::new());
    let result_ok = RwSignal::new(false);
    let save_completed = RwSignal::new(0u64);
    // Persistent, dismissible restart-required banner (the controllers-page
    // pattern). Zone add/remove and station remaps are boot-wired, so their
    // saves return restart_reasons; scalar edits (including the run limit)
    // hot-reload and leave it empty.
    let restart_reasons: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    let restart_dismissed = RwSignal::new(false);
    // Somebody else changed the zone in the form, and the form says so: another
    // Save goes through.
    let over = RwSignal::new(false);
    // The settings are newer than this page's copy. An open form keeps the copy
    // it was filled from, so a save knows what was typed; the list reads again
    // when it closes.
    let stale = RwSignal::new(false);
    // Per-device display-unit prefs. Read in the (reactive) zones_view closure
    // and handed to each non-reactive ZoneCard as a plain prop, like VerdictCell.
    let prefs = use_unit_prefs();

    // Commit-immediately: every add and edit persists on its own via this
    // shared callback, so nothing is silently lost by navigating away (the old
    // "Add to list -> Save all changes" two-step did exactly that). Passed to
    // the form.
    let persist = Callback::new(move |()| {
        if saving.get() {
            return;
        }
        saving.set(true);
        result_msg.set(String::new());
        let candidate = config_json.get();
        #[cfg(feature = "hydrate")]
        {
            use crate::components::config_client::{adopt, or_save_again, save_change, save_over};
            let base = accepted_config.get_untracked();
            let mine_wins = over.get_untracked();
            wasm_bindgen_futures::spawn_local(async move {
                let answer = if mine_wins {
                    save_over(&base, &candidate, true).await
                } else {
                    save_change(&base, &candidate).await
                };
                match answer {
                    Ok((stored, outcome)) => {
                        over.set(false);
                        accepted_config.set(stored.clone());
                        adopt(config_json, &candidate, stored);
                        crate::components::settings_ui::toast_saved(
                            result_msg,
                            result_ok,
                            outcome.save_confirmation(),
                        );
                        // A zone-set or station-binding change is boot-wired:
                        // surface the server's restart reasons; an empty list
                        // (hot-reloaded change) clears the banner.
                        restart_dismissed.set(false);
                        restart_reasons.set(outcome.restart_reasons);
                        save_completed.update(|n| *n += 1);
                    }
                    Err(e) => {
                        if e == crate::voice::CHANGED_ELSEWHERE {
                            over.set(true);
                            stale.set(true);
                        }
                        config_json.set(accepted_config.get_untracked());
                        result_ok.set(false);
                        result_msg.set(or_save_again(e));
                    }
                }
                saving.set(false);
            });
        }
        #[cfg(not(feature = "hydrate"))]
        {
            saving.set(false);
            let _ = (candidate, over, stale);
        }
    });
    // A deleted zone goes at once, with an offer to put it back. A refused
    // save, such as for a zone a schedule waters, brings its card back.
    let toast = use_toast();
    let came_back = use_came_back();
    let restart_note = RestartNote {
        reasons: restart_reasons,
        dismissed: restart_dismissed,
    };
    let on_delete = Callback::new(move |(slug, name): (String, String)| {
        if saving.get_untracked() {
            return;
        }
        let removed = Removed {
            kind: Removable::Zone,
            id: slug,
            name,
        };
        let mut without = config_json.get_untracked();
        removed.take_out(&mut without);
        let shown = without.clone();
        with_move(Move::Rows, move || config_json.set(shown));
        result_msg.set(String::new());
        #[cfg(feature = "hydrate")]
        {
            saving.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                match removed.save(restart_note, toast, came_back).await {
                    Ok(cfg) => {
                        accepted_config.set(cfg.clone());
                        crate::components::config_client::adopt(config_json, &without, cfg);
                    }
                    Err(e) => {
                        if let Some(before) = accepted_config.try_get_untracked() {
                            with_move(Move::Rows, move || config_json.set(before));
                        }
                        result_ok.set(false);
                        result_msg.set(e);
                    }
                }
                saving.set(false);
            });
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = (without, restart_note, toast, came_back);
    });
    #[cfg(feature = "hydrate")]
    let read_again = move || {
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(cfg) = crate::components::config_client::get_config().await {
                accepted_config.set(cfg.clone());
                with_move(Move::Rows, move || config_json.set(cfg));
            }
        });
    };
    // Initial-load state: Some(err) when the config GET failed. The
    // editor body is replaced by a Retry banner in that case.
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);
    let load_retry = RwSignal::new(0u32);

    // Zone form open-state is URL state (?add=1 / ?edit=<slug>, plus the legacy
    // ?zone=<slug> deep link), so the phone back gesture closes the form instead
    // of leaving settings. The URL is the source of truth: the seeding Effect
    // below mirrors it into `add_open` / `editing_slug` (real RwSignals, because
    // ZoneForm is shared verbatim with the setup wizard, which drives them
    // directly with no URL). In settings nothing writes them except that Effect;
    // open/close go through `nav_form` (URL), so there is no feedback loop.
    let loc = use_location();
    // Consumed only by the hydrate-only seeding Effect below (the SSR frame
    // renders forms closed, then hydration opens them from the URL).
    let form_state = Signal::derive(move || parse_zone_form_state(&loc.search.get()));
    #[cfg(not(feature = "hydrate"))]
    let _ = form_state;
    let navigate = use_navigate();
    let nav_form: Callback<FormState> = Callback::new(move |next: FormState| {
        let url = form_state_url(
            &loc.pathname.get_untracked(),
            &loc.search.get_untracked(),
            &next,
        );
        navigate(&url, Default::default());
    });
    // Close callback handed to the shared form so its Cancel / post-save close
    // navigates (URL) instead of poking `add_open` directly. The wizard omits
    // it and keeps the direct-signal behavior.
    let close_form: Callback<()> = Callback::new(move |()| nav_form.run(FormState::Closed));
    Effect::new(move |_| {
        if save_completed.get() > 0 {
            close_form.run(());
        }
    });
    let add_open = RwSignal::new(false);
    // The real config key being edited (resolved from the URL slug by the
    // seeding Effect; hyphen/underscore-normalized). The form reads this for
    // edit-mode UI; the URL slug may differ before resolution.
    let editing_slug: RwSignal<Option<String>> = RwSignal::new(None);
    let new_slug = RwSignal::new(String::new());
    let new_display_name = RwSignal::new(String::new());
    // Seeded "warm" and re-seeded from the configured latitude once the
    // config loads (see the climate-default Effect below): |lat| < 35
    // keeps a warm-season default, elsewhere cool-season. A Berlin user
    // should not open the form to a Florida lawn.
    let new_species = RwSignal::new("st_augustine".to_string());
    let new_soil = RwSignal::new("sandy_loam".to_string());
    let new_area = RwSignal::new(1000.0f64);
    let new_sprinkler = RwSignal::new("rotor".to_string());
    let new_precip = RwSignal::new(String::new()); // empty = use catalog default
    let new_max_run = RwSignal::new(String::new()); // empty = 60 minute default
                                                    // Weekly target (inches) and sessions per week, the two numbers that size
                                                    // every run. Empty = the default inferred from the slug, which the form
                                                    // shows as the placeholder so the owner can see what the zone waters on.
    let new_weekly_budget = RwSignal::new(String::new());
    let new_sessions = RwSignal::new(String::new());
    // Per-day rain-credit cap (inches). Empty = derived from this zone's
    // soil texture and root depth; the form shows the derived value as
    // the placeholder so the owner can see what the zone clips at.
    let new_rain_cap = RwSignal::new(String::new());
    // Per-zone scheduling-model pin: "" = the engine default, else
    // "weekly" | "soil". Same blank-follows-the-default pattern as the
    // optional overrides above.
    let new_sched_model = RwSignal::new(String::new());
    let new_controller = RwSignal::new(String::new());
    let new_station = RwSignal::new(String::new());
    let new_photo_url = RwSignal::new(String::new()); // optional zone photo
                                                      // Soil-moisture sensor assignment (the flexible per-zone wiring).
                                                      // "" = none (no soil gate). Otherwise an `ha:<entity>` or
                                                      // `source:<id>:<key>` address. Thresholds drive the per-zone skip.
    let new_soil_probes = RwSignal::new(Vec::<crate::config::SoilProbeConfig>::new());
    let new_soil_aggregation = RwSignal::new(crate::config::SoilAggregation::default());
    let new_soil_min = RwSignal::new(30.0f64);
    let new_soil_sat = RwSignal::new(70.0f64);

    // Everything the form holds, in one shape, so "has this been edited"
    // is a comparison rather than eighteen separate checks.
    let draft_state = move || {
        vec![
            new_slug.get(),
            new_display_name.get(),
            new_species.get(),
            new_soil.get(),
            new_area.get().to_string(),
            new_sprinkler.get(),
            new_precip.get(),
            new_max_run.get(),
            new_weekly_budget.get(),
            new_sessions.get(),
            new_rain_cap.get(),
            new_sched_model.get(),
            new_controller.get(),
            new_station.get(),
            new_photo_url.get(),
            serde_json::to_string(&new_soil_probes.get()).unwrap_or_default(),
            format!("{:?}", new_soil_aggregation.get()),
            new_soil_min.get().to_string(),
            new_soil_sat.get().to_string(),
        ]
    };
    // The draft as the seeding left it. Empty means no open form to
    // compare against. Set one line after the reset that produces it, so
    // it can never be taken mid-seed.
    let baseline: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    let form_is_dirty = Signal::derive(move || {
        let base = baseline.get();
        !base.is_empty() && draft_state() != base
    });
    // Soil channels from /api/v1/sensors/soil: (id, label, current_pct, source).
    // current_pct + source let the zone show the assigned sensor's live reading
    // and whether it's native or HA-bridged.
    let soil_sensor_opts = RwSignal::new(Vec::<(String, String, Option<f64>, String)>::new());

    // Seed the draft from URL form-state, REACTIVELY (this is the old one-shot
    // ?zone= deep-link Effect, rebuilt to track the URL so back / popstate close
    // and re-open the form correctly). ?edit=<slug> / ?zone=<slug> seeds from
    // that zone's config entry; ?add=1 resets to a blank draft. A per-open guard
    // seeds each open once, but re-attempts an Edit whose entry isn't loaded yet
    // (config arrives after a deep link), without clobbering in-progress edits.
    #[cfg(feature = "hydrate")]
    {
        let seeded_key: RwSignal<Option<FormState>> = RwSignal::new(None);
        Effect::new(move |_| {
            let state = form_state.get();
            let cfg = config_json.get();
            match &state {
                FormState::Closed => {
                    add_open.set(false);
                    baseline.set(Vec::new());
                    over.set(false);
                    if stale.get_untracked() {
                        stale.set(false);
                        read_again();
                    }
                    if seeded_key.get_untracked().is_some() {
                        seeded_key.set(None);
                        editing_slug.set(None);
                    }
                }
                FormState::Add => {
                    add_open.set(true);
                    if seeded_key.get_untracked().as_ref() != Some(&state) {
                        reset_zone_draft(
                            editing_slug,
                            new_slug,
                            new_display_name,
                            new_area,
                            new_precip,
                            new_max_run,
                            new_weekly_budget,
                            new_sessions,
                            new_rain_cap,
                            new_sched_model,
                            new_station,
                            new_photo_url,
                            new_soil_probes,
                            new_soil_aggregation,
                            new_soil_min,
                            new_soil_sat,
                        );
                        seeded_key.set(Some(state));
                        baseline.set(draft_state());
                    }
                }
                FormState::Edit(url_slug) => {
                    if seeded_key.get_untracked().as_ref() == Some(&state) {
                        return;
                    }
                    // Snapshot slugs are underscore-normalized ("back_yard")
                    // while config keys may use hyphens ("back-yard"); match on
                    // the normalized form and keep the REAL config key.
                    let zones_obj = cfg.get("zones").and_then(|m| m.as_object());
                    let Some(slug) = zones_obj.and_then(|m| {
                        m.keys()
                            .find(|k| k.replace('-', "_") == url_slug.replace('-', "_"))
                            .cloned()
                    }) else {
                        // Config not loaded (or slug unknown) yet; re-attempt
                        // when it arrives. Don't mark seeded.
                        return;
                    };
                    let Some(z) = zones_obj.and_then(|m| m.get(&slug)).cloned() else {
                        return;
                    };
                    let gs = |k: &str| z.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let gf = |k: &str, d: f64| z.get(k).and_then(|v| v.as_f64()).unwrap_or(d);
                    new_slug.set(slug.clone());
                    new_display_name.set(gs("display_name"));
                    new_species.set(if gs("species").is_empty() {
                        "st_augustine".into()
                    } else {
                        gs("species")
                    });
                    new_soil.set(if gs("soil_texture").is_empty() {
                        "sandy_loam".into()
                    } else {
                        gs("soil_texture")
                    });
                    new_area.set(gf("area_sqft", 1000.0));
                    new_sprinkler.set(if gs("sprinkler_type").is_empty() {
                        "rotor".into()
                    } else {
                        gs("sprinkler_type")
                    });
                    new_precip.set(
                        z.get("precip_rate_mm_hr")
                            .and_then(|v| v.as_f64())
                            .map(|v| v.to_string())
                            .unwrap_or_default(),
                    );
                    new_max_run.set(
                        z.get("max_run_minutes")
                            .and_then(|v| v.as_u64())
                            .map(|v| v.to_string())
                            .unwrap_or_default(),
                    );
                    new_weekly_budget.set(
                        z.get("weekly_budget_in")
                            .and_then(|v| v.as_f64())
                            .map(|v| v.to_string())
                            .unwrap_or_default(),
                    );
                    new_sessions.set(
                        z.get("sessions_per_week")
                            .and_then(|v| v.as_u64())
                            .map(|v| v.to_string())
                            .unwrap_or_default(),
                    );
                    new_rain_cap.set(
                        z.get("rain_credit_cap_in")
                            .and_then(|v| v.as_f64())
                            .map(|v| v.to_string())
                            .unwrap_or_default(),
                    );
                    new_sched_model.set(gs("scheduling_model"));
                    new_controller.set(gs("controller_id"));
                    new_station.set(gs("controller_station"));
                    new_photo_url.set(gs("photo_url"));
                    new_soil_probes.set(crate::config::soil::json_bindings(&z));
                    new_soil_aggregation.set(
                        z.get("soil_aggregation")
                            .cloned()
                            .and_then(|v| serde_json::from_value(v).ok())
                            .unwrap_or_default(),
                    );
                    new_soil_min.set(gf("target_min_pct_soil", 30.0));
                    new_soil_sat.set(gf("saturation_pct_soil", 70.0));
                    editing_slug.set(Some(slug));
                    add_open.set(true);
                    seeded_key.set(Some(state));
                    // Same rule as the add path: the baseline is taken one
                    // line after the seeding that produces it.
                    baseline.set(draft_state());
                }
            }
        });
    }

    // Climate-aware Add-form default: re-seed the species once from the
    // configured latitude, only while the form is untouched (still on the
    // boot seed and the editor closed), so it never fights user input.
    #[cfg(feature = "hydrate")]
    {
        let seeded = RwSignal::new(false);
        Effect::new(move |_| {
            if seeded.get_untracked() || add_open.get_untracked() {
                return;
            }
            let lat = config_json
                .get()
                .pointer("/deployment/location/lat")
                .and_then(|v| v.as_f64());
            let Some(lat) = lat else { return };
            seeded.set(true);
            let current = new_species.get_untracked();
            let picked = crate::agronomy::climate_default_species(&current, lat);
            if picked != current {
                new_species.set(picked.to_string());
            }
        });
    }

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            if !show_list && form_state.get() == FormState::Closed {
                return;
            }
            wasm_bindgen_futures::spawn_local(async move {
                if let Ok(resp) = gloo_net::http::Request::get("/api/v1/sensors/soil")
                    .send()
                    .await
                {
                    if let Ok(arr) = resp.json::<Vec<serde_json::Value>>().await {
                        let opts = arr
                            .into_iter()
                            .filter_map(|s| {
                                Some((
                                    s.get("id")?.as_str()?.to_string(),
                                    s.get("label")?.as_str()?.to_string(),
                                    s.get("current_pct").and_then(|v| v.as_f64()),
                                    s.get("source")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                ))
                            })
                            .collect();
                        soil_sensor_opts.set(opts);
                    }
                }
            });
        });
        Effect::new(move |_| {
            let _ = load_retry.get();
            if !show_list && form_state.get() == FormState::Closed {
                return;
            }
            wasm_bindgen_futures::spawn_local(async move {
                match crate::components::config_client::get_config().await {
                    Ok(cfg) => {
                        // Pre-select first available controller for new zones.
                        // This lands AFTER the draft was seeded, so it moves
                        // a field out from under the dirty baseline. Carry
                        // the baseline with it, but only while the form
                        // still matches it: a default arriving late must
                        // not quietly absolve edits already typed.
                        if let Some(ctrl) = cfg
                            .get("controllers")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.first())
                        {
                            if let Some(id) = ctrl.get("id").and_then(|v| v.as_str()) {
                                let untouched = draft_state() == baseline.get_untracked();
                                new_controller.set(id.to_string());
                                if untouched {
                                    baseline.set(draft_state());
                                }
                            }
                        }
                        accepted_config.set(cfg.clone());
                        config_json.set(cfg);
                        load_error.set(None);
                    }
                    Err(e) => load_error.set(Some(e)),
                }
            });
        });
        // A zone came back through the server. Only the list loads again: an
        // open form keeps what was typed.
        Effect::new(move |before: Option<u32>| {
            let count = came_back.count();
            if before.is_some() && config_json.with_untracked(|cfg| !cfg.is_null()) {
                if add_open.get_untracked() {
                    stale.set(true);
                } else {
                    read_again();
                }
            }
            count
        });
    }

    // The ADD form is an overlay, not a panel at the end of the list.
    // Appending it meant clicking "+ Add zone" scrolled nothing and opened
    // the form below the fold: on a four-zone yard it landed 69px past the
    // viewport, and on a fourteen-zone yard it is nowhere near the screen.
    // An overlay is unmissable and costs nothing at any zone count.
    //
    // Two effects keep it in step with the URL state that owns form
    // open-ness. In: the sheet opens when the form is open and no zone is
    // being edited. Out: dismissing the sheet (its X, the backdrop, Escape)
    // routes back through `close_form`, so the URL and the draft reset the
    // same way Cancel does.
    // One drawer for both jobs. Editing used to render the same form
    // inline under its zone card, which is what the deleted
    // `.zone-edit-inline` rule and the form's own second Cancel existed
    // for.
    let editor_open = RwSignal::new(false);
    Effect::new(move |_| {
        editor_open.set(add_open.get() || editing_slug.get().is_some());
    });
    Effect::new(move |_| {
        if !editor_open.get()
            && (add_open.get_untracked() || editing_slug.get_untracked().is_some())
        {
            close_form.run(());
        }
    });
    // The drawer names what is being edited, so the title is reactive.
    let editor_title = Signal::derive(move || match editing_slug.get() {
        Some(slug) => {
            let label = config_json
                .get()
                .get("zones")
                .and_then(|z| z.get(&slug))
                .and_then(|z| z.get("display_name"))
                .and_then(|v| v.as_str())
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .unwrap_or(slug);
            format!("Editing {label}")
        }
        None => "Add a zone".to_string(),
    });

    let discard_open = RwSignal::new(false);
    let ask_discard = Callback::new(move |()| discard_open.set(true));
    let do_discard = Callback::new(move |()| {
        editor_open.set(false);
        close_form.run(());
    });
    let cancel_form = Callback::new(move |()| {
        if form_is_dirty.get_untracked() {
            ask_discard.run(());
        } else {
            do_discard.run(());
        }
    });

    let zones_view = move || {
        let cfg = config_json.get();
        if cfg.is_null() {
            return view! { <li><SkeletonRows count=4/></li> }.into_any();
        }
        let zones_obj = cfg
            .get("zones")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        let mut keys: Vec<String> = zones_obj.keys().cloned().collect();
        keys.sort();
        let p = prefs.get();
        keys.into_iter()
            .map(|slug| {
                let zone = zones_obj
                    .get(&slug)
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                view! {
                    <ZoneCard
                        slug=slug
                        zone=zone
                        config_json=config_json
                        nav_form=nav_form
                        on_delete=on_delete
                        prefs=p
                    />
                }
            })
            .collect_view()
            .into_any()
    };

    let body = view! {
            <crate::components::settings::RestartBanner reasons=restart_reasons dismissed=restart_dismissed/>

            <Show
                when=move || load_error.get().is_none()
                fallback=move || view! { <SettingsLoadError error=load_error retry=load_retry/> }
            >
            <Show when=move || show_list>
            <Panel title="Your zones" badge=view! {
                <Button
                    variant=Signal::derive(move || if add_open.get() { "secondary" } else { "primary" }.to_string())
                    size="sm"
                    on_click=Callback::new(move |_| {
                        // The seeding Effect blanks the draft on ?add=1, so the
                        // form is fresh even after an edit that was given up.
                        nav_form.run(FormState::Add);
                    })
                >
                    "+ Add zone"
                </Button>
            }.into_any()>
                <ul class="settings-card-list">{zones_view}</ul>
            </Panel>
            </Show>

            // Add and edit share a viewport-sized drawer in either page.
            // Route roots animate with transforms, which establish a containing
            // block even for fixed descendants. Mount the editor at the viewport
            // so neither the page's width nor its scroll height can trap it.
            <leptos::portal::Portal>
            <div class="zone-editor-host">
            <Sheet
                open=editor_open
                title=editor_title
                variant=SheetVariant::Drawer
                dirty=form_is_dirty
                on_dismiss_request=ask_discard
            >
                <ZoneForm
                    config_json=config_json
                    new_slug=new_slug
                    new_display_name=new_display_name
                    new_species=new_species
                    new_soil=new_soil
                    new_area=new_area
                    new_sprinkler=new_sprinkler
                    new_precip=new_precip
                    new_max_run=new_max_run
                    new_weekly_budget=new_weekly_budget
                    new_sessions=new_sessions
                    new_rain_cap=new_rain_cap
                    new_sched_model=new_sched_model
                    new_controller=new_controller
                    new_station=new_station
                    new_photo_url=new_photo_url
                    new_soil_probes=new_soil_probes
                    new_soil_aggregation=new_soil_aggregation
                    new_soil_min=new_soil_min
                    new_soil_sat=new_soil_sat
                    soil_sensor_opts=soil_sensor_opts
                    editing_slug=editing_slug
                    add_open=add_open
                    on_close=close_form
                    on_cancel=cancel_form
                    defer_close=true
                    saving=Signal::derive(move || saving.get())
                    result_msg=result_msg
                    result_ok=result_ok
                    persist=persist
                />
            </Sheet>
            <ConfirmSheet
                visible=discard_open
                title="Discard this zone?"
                body=Signal::derive(|| {
                    "You have typed something that has not been saved.".to_string()
                })
                confirm_label=Signal::derive(|| "Discard".to_string())
                danger=true
                on_confirm=do_discard
            />
            </div>
            </leptos::portal::Portal>
            </Show>

            <SettingsResult result_msg=result_msg result_ok=result_ok/>
    }
    .into_any();
    if show_list {
        view! {
            <SettingsPage
                title="Zones"
                help="zones"
                intro="The parts of your yard, each on a valve of its own."
            >
                {body}
            </SettingsPage>
        }
        .into_any()
    } else {
        view! { <div class="zone-editor-host">{body}</div> }.into_any()
    }
}

/// Add/edit form for a single zone, extracted out of the page component
/// so the page is a thin shell (header + list + save bar) and this whole
/// view tree compiles inside its own monomorphization boundary
/// instead of nesting into the page. Owns the "add to in-memory config"
/// handler; the page still owns the load (Effect) and the persist (Save
/// all changes -> PUT).
/// Shared by the settings page and the first-run wizard. The wizard
/// passes its draft `config` object as `config_json` and a draft-saving
/// `persist`, so the same form creates a zone in onboarding as in settings.
#[component]
pub fn ZoneForm(
    config_json: RwSignal<serde_json::Value>,
    new_slug: RwSignal<String>,
    new_display_name: RwSignal<String>,
    new_species: RwSignal<String>,
    new_soil: RwSignal<String>,
    new_area: RwSignal<f64>,
    new_sprinkler: RwSignal<String>,
    new_precip: RwSignal<String>,
    new_max_run: RwSignal<String>,
    new_weekly_budget: RwSignal<String>,
    new_sessions: RwSignal<String>,
    new_rain_cap: RwSignal<String>,
    new_sched_model: RwSignal<String>,
    new_controller: RwSignal<String>,
    new_station: RwSignal<String>,
    new_photo_url: RwSignal<String>,
    new_soil_probes: RwSignal<Vec<crate::config::SoilProbeConfig>>,
    new_soil_aggregation: RwSignal<crate::config::SoilAggregation>,
    new_soil_min: RwSignal<f64>,
    new_soil_sat: RwSignal<f64>,
    soil_sensor_opts: RwSignal<Vec<(String, String, Option<f64>, String)>>,
    editing_slug: RwSignal<Option<String>>,
    add_open: RwSignal<bool>,
    /// Optional close handler. The settings page passes one that navigates
    /// (URL form-state), so the form's Cancel / post-save close updates the URL
    /// and the back gesture works. The wizard omits it and the form falls back
    /// to setting `add_open` directly (its old behavior).
    #[prop(optional)]
    on_close: Option<Callback<()>>,
    /// Explicit Cancel uses the host's same dirty-draft check as X / Escape.
    #[prop(optional)]
    on_cancel: Option<Callback<()>>,
    #[prop(default = false)] defer_close: bool,
    #[prop(optional, into)] saving: Signal<bool>,
    result_msg: RwSignal<String>,
    result_ok: RwSignal<bool>,
    persist: Callback<()>,
) -> impl IntoView {
    // Per-device display-unit prefs for the live "facts" helper text
    // (root depth + estimated precip rate). Read inside the reactive
    // facts closures so a units toggle re-renders them.
    let prefs = use_unit_prefs();
    // Close the form: navigate if the caller gave us a handler (settings),
    // else just flip the local open signal (wizard).
    let close = move || match on_close {
        Some(cb) => cb.run(()),
        None => add_open.set(false),
    };
    // The station picker's zone list for the CURRENTLY SELECTED controller.
    // Local to the form on purpose: it is ephemeral UI state, not part of
    // the zone draft the page seeds, and scoping it to one open of the form
    // is exactly the "cache for the editing session" the vendor request
    // budget wants.
    let station_scan: RwSignal<StationScan> = RwSignal::new(StationScan::default());
    // Track the selected controller's kind independently of the asynchronously
    // loaded option list, so switching controllers invalidates its zone scan.
    let selected_kind = Signal::derive(move || {
        let id = new_controller.get();
        config_json.with(|cfg| {
            cfg.get("controllers")
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
                })
                .and_then(|c| c.get("kind"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        })
    });
    // True when a real zone list is in hand for the selected controller.
    // Gates the select, and (via station_to_persist) whether a blank draft
    // is allowed to clear an existing binding.
    let enumerated =
        Signal::derive(move || station_scan.with(|s| s.enumerated(&new_controller.get())));

    // Run-limit confirmation state: on_add stashes the fully built entry
    // here and opens the sheet when the save raises the limit past 60;
    // Confirm commits the pending entry, Cancel just closes.
    let confirm_open = RwSignal::new(false);
    let pending_cap_min: RwSignal<u32> = RwSignal::new(60);
    let pending_zone_name: RwSignal<String> = RwSignal::new(String::new());
    let pending_commit: RwSignal<Option<(String, serde_json::Value)>> = RwSignal::new(None);
    // Insert the finished entry, reset the draft, close, persist. Shared
    // by the direct path and the sheet's Confirm.
    let commit_zone = move |slug: String, entry: serde_json::Value| {
        config_json.update(|cfg| {
            let zones = cfg.as_object_mut().and_then(|o| {
                o.entry("zones")
                    .or_insert(serde_json::json!({}))
                    .as_object_mut()
            });
            if let Some(zones) = zones {
                zones.insert(slug, entry);
            }
        });
        if !defer_close {
            reset_zone_draft(
                editing_slug,
                new_slug,
                new_display_name,
                new_area,
                new_precip,
                new_max_run,
                new_weekly_budget,
                new_sessions,
                new_rain_cap,
                new_sched_model,
                new_station,
                new_photo_url,
                new_soil_probes,
                new_soil_aggregation,
                new_soil_min,
                new_soil_sat,
            );
            close();
        }
        // Commit immediately -- persist this change now instead of staging it
        // for a separate "Save" the user might never click.
        persist.run(());
    };
    let on_add = move |_| {
        let slug = crate::text::slugify(&new_slug.get());
        if slug.is_empty() {
            result_ok.set(false);
            result_msg.set("Give the zone a name.".into());
            return;
        }
        // An add is a CREATE, and `commit_zone` inserts by key, which
        // REPLACES. Without this a name that slugifies onto an existing zone
        // silently overwrites that zone's binding, its vendor label, and
        // every agronomic field this form does not carry, and the zone-key
        // rename guard on the server never fires because the key SET did not
        // change. The station-preserving rule in `station_to_persist` cannot
        // help either: it keys off the zone being edited, and this path is
        // not editing anything.
        if editing_slug.get().is_none() {
            let existing = config_json.with_untracked(|cfg| zone_key_taken(cfg, &slug));
            if let Some(taken) = existing {
                result_ok.set(false);
                result_msg.set(format!(
                    "There is a zone \"{taken}\" already. Give this one another name, or edit \
                     the one you have."
                ));
                return;
            }
        }
        if new_controller.get().is_empty() {
            result_ok.set(false);
            result_msg.set(
                "Choose a controller. With none in the list, add one under Settings, Devices."
                    .into(),
            );
            return;
        }
        let area = new_area.get();
        if area <= 0.0 {
            result_ok.set(false);
            result_msg.set("Enter the area of the zone.".into());
            return;
        }
        let precip_value = new_precip.get();
        let precip = if precip_value.trim().is_empty() {
            serde_json::Value::Null
        } else {
            match precip_value.parse::<f64>() {
                Ok(v) if v > 0.0 && v < 200.0 => serde_json::json!(v),
                _ => {
                    result_ok.set(false);
                    let p = prefs.get_untracked();
                    result_msg.set(format!(
                        "The measured rate must be above 0 and below {}. Leave it empty for the \
                         usual rate.",
                        Dimension::SprinklerRate.shown(200.0, p)
                    ));
                    return;
                }
            }
        };
        let max_run_value = new_max_run.get();
        let max_run: Option<u32> = if max_run_value.trim().is_empty() {
            None
        } else {
            match max_run_value.trim().parse::<u32>() {
                Ok(v) if (5..=360).contains(&v) => Some(v),
                _ => {
                    result_ok.set(false);
                    result_msg.set(
                        "The max run time must be whole minutes from 5 to 360, or empty for the \
                         automatic 60."
                            .into(),
                    );
                    return;
                }
            }
        };
        let max_run_json = max_run
            .map(|v| serde_json::json!(v))
            .unwrap_or(serde_json::Value::Null);
        // Weekly target and sessions per week. Blank means the default
        // inferred from the slug, which is what the zone watered on before
        // this form carried the fields. The server holds sessions_per_week
        // to 1..=7 (zone_sessions_per_week_range), so the same bound is
        // enforced here rather than discovered as a 422 at save.
        let weekly_budget_value = new_weekly_budget.get();
        let weekly_budget_json = if weekly_budget_value.trim().is_empty() {
            serde_json::Value::Null
        } else {
            match weekly_budget_value.trim().parse::<f64>() {
                Ok(v) if v > 0.0 && v <= 10.0 => serde_json::json!(v),
                _ => {
                    result_ok.set(false);
                    let p = prefs.get_untracked();
                    result_msg.set(format!(
                        "The weekly amount must be above 0 and at most {}, or empty.",
                        Dimension::Depth.shown(10.0, p)
                    ));
                    return;
                }
            }
        };
        let sessions_value = new_sessions.get();
        let sessions_json = if sessions_value.trim().is_empty() {
            serde_json::Value::Null
        } else {
            match sessions_value.trim().parse::<u32>() {
                Ok(v) if (1..=7).contains(&v) => serde_json::json!(v),
                _ => {
                    result_ok.set(false);
                    result_msg.set(
                        "Sessions per week must be a whole number from 1 to 7, or empty.".into(),
                    );
                    return;
                }
            }
        };
        // Per-day rain-credit cap. Blank round-trips to null (the cap
        // derived from soil texture and root depth), like the weekly
        // target above. The server holds the value to 0.05..=5.0
        // (zone_rain_credit_cap_range), so the same bound is enforced
        // here rather than discovered as a 422 at save.
        let rain_cap_value = new_rain_cap.get();
        let rain_cap_json = if rain_cap_value.trim().is_empty() {
            serde_json::Value::Null
        } else {
            match rain_cap_value.trim().parse::<f64>() {
                Ok(v) if (0.05..=5.0).contains(&v) => serde_json::json!(v),
                _ => {
                    result_ok.set(false);
                    let p = prefs.get_untracked();
                    result_msg.set(format!(
                        "The rain the soil can bank per day must be from {} to {}, or empty for \
                         the amount that follows from the soil.",
                        Dimension::Depth.shown(0.05, p),
                        Dimension::Depth.shown(5.0, p)
                    ));
                    return;
                }
            }
        };
        // Per-zone scheduling-model pin. Blank round-trips to null (the
        // engine default governs); the segmented control only offers the
        // two enum variants, so no free-text validation is needed here
        // and the server's enum parse still gates a raw PUT.
        let sched_model_json = {
            let s = new_sched_model.get();
            if s.trim().is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::Value::String(s.trim().to_string())
            }
        };
        let precip_source = if precip.is_null() {
            "catalog"
        } else {
            "measured"
        };
        let display_name = if new_display_name.get().is_empty() {
            slug.replace('_', " ")
        } else {
            new_display_name.get()
        };
        // For the run-limit confirmation copy, which names the zone.
        let confirm_name = display_name.clone();
        let photo_url_json = {
            let s = new_photo_url.get();
            if s.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::Value::String(s)
            }
        };
        // Soil-sensor assignment: "" -> null (no soil gate), else the
        // chosen ha:/source: address. Thresholds drive the per-zone skip.
        let soil_sensor_json = serde_json::Value::Null;
        let soil_probes_json = serde_json::json!(new_soil_probes.get());
        let soil_aggregation_json = serde_json::json!(new_soil_aggregation.get());
        let soil_min = new_soil_min.get();
        let soil_sat = new_soil_sat.get();
        if soil_min >= soil_sat {
            result_ok.set(false);
            result_msg.set(
                "\u{201c}Dry below\u{201d} must be lower than \u{201c}Wet enough at\u{201d}."
                    .into(),
            );
            return;
        }

        // If editing an existing zone, start from its current JSON so
        // fields not present in this form (root_depth_mm, mad_pct_override,
        // slope_pct, sun_exposure) are preserved. For a new zone, build the
        // full struct with sensible defaults like before.
        let editing_now = editing_slug.get();
        // THE BINDING, and the one field on this form that can take a
        // working zone dark. Every save writes it, including a save that
        // only changed the area, so a blank draft is only allowed to clear
        // an existing station when the picker actually enumerated the
        // controller's zones and the user chose "(not bound)". See
        // station_to_persist.
        let (stored_station, stored_name, stored_ctrl) = editing_now
            .as_ref()
            .map(|existing_slug| {
                config_json.with_untracked(|cfg| {
                    let z = cfg.get("zones").and_then(|z| z.get(existing_slug));
                    let gs = |k: &str| {
                        z.and_then(|z| z.get(k))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string()
                    };
                    (
                        gs("controller_station"),
                        z.and_then(|z| z.get("controller_zone_name"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        gs("controller_id"),
                    )
                })
            })
            .unwrap_or_default();
        let station = station_to_persist(&new_station.get(), &stored_station, enumerated.get());
        // The label describes ONE controller's zone. Read the scan cache only
        // when it belongs to the controller now selected (the same
        // `enumerated` guard every other consumer uses), and drop a stored
        // label the moment the controller changes, or a station id that
        // happens to exist on both (station "1" on two OpenSprinklers) would
        // carry the old controller's zone name onto the new binding.
        let discovered = if enumerated.get() {
            station_scan.with(|s| s.zones.clone())
        } else {
            Vec::new()
        };
        let stored_name = stored_name.filter(|_| stored_ctrl == new_controller.get());
        let vendor_name = vendor_name_to_persist(
            &station,
            &stored_station,
            stored_name.as_deref(),
            &discovered,
        );
        let entry = match editing_now.as_ref() {
            Some(existing_slug) => {
                let mut existing = config_json.with_untracked(|cfg| {
                    cfg.get("zones")
                        .and_then(|z| z.get(existing_slug))
                        .cloned()
                        .unwrap_or(serde_json::json!({}))
                });
                if let Some(obj) = existing.as_object_mut() {
                    obj.insert("display_name".into(), serde_json::json!(display_name));
                    obj.insert("area_sqft".into(), serde_json::json!(area));
                    obj.insert("species".into(), serde_json::json!(new_species.get()));
                    obj.insert("soil_texture".into(), serde_json::json!(new_soil.get()));
                    obj.insert(
                        "sprinkler_type".into(),
                        serde_json::json!(new_sprinkler.get()),
                    );
                    obj.insert("precip_rate_mm_hr".into(), precip);
                    obj.insert(
                        "precip_rate_source".into(),
                        serde_json::json!(precip_source),
                    );
                    obj.insert("max_run_minutes".into(), max_run_json.clone());
                    obj.insert("weekly_budget_in".into(), weekly_budget_json.clone());
                    obj.insert("sessions_per_week".into(), sessions_json.clone());
                    obj.insert("rain_credit_cap_in".into(), rain_cap_json.clone());
                    obj.insert("scheduling_model".into(), sched_model_json.clone());
                    obj.insert(
                        "controller_id".into(),
                        serde_json::json!(new_controller.get()),
                    );
                    obj.insert("controller_station".into(), serde_json::json!(station));
                    obj.insert(
                        "controller_zone_name".into(),
                        match vendor_name.clone() {
                            Some(n) => serde_json::Value::String(n),
                            None => serde_json::Value::Null,
                        },
                    );
                    obj.insert("photo_url".into(), photo_url_json);
                    obj.insert("soil_sensor_id".into(), soil_sensor_json);
                    obj.insert("soil_probes".into(), soil_probes_json);
                    obj.insert("soil_aggregation".into(), soil_aggregation_json);
                    obj.insert("target_min_pct_soil".into(), serde_json::json!(soil_min));
                    obj.insert("saturation_pct_soil".into(), serde_json::json!(soil_sat));
                }
                existing
            }
            None => serde_json::json!({
                "display_name": display_name,
                "area_sqft": area,
                "species": new_species.get(),
                "soil_texture": new_soil.get(),
                "slope_pct": 0.0,
                "sun_exposure": "full",
                "sprinkler_type": new_sprinkler.get(),
                "precip_rate_mm_hr": precip,
                "precip_rate_source": precip_source,
                "root_depth_mm": serde_json::Value::Null,
                "mad_pct_override": serde_json::Value::Null,
                "max_run_minutes": max_run_json,
                "weekly_budget_in": weekly_budget_json,
                "sessions_per_week": sessions_json,
                "rain_credit_cap_in": rain_cap_json,
                "scheduling_model": sched_model_json,
                "controller_id": new_controller.get(),
                "controller_station": station,
                "controller_zone_name": match vendor_name.clone() {
                    Some(n) => serde_json::Value::String(n),
                    None => serde_json::Value::Null,
                },
                "soil_sensor_id": soil_sensor_json,
                "soil_probes": soil_probes_json,
                "soil_aggregation": soil_aggregation_json,
                "target_min_pct_soil": soil_min,
                "saturation_pct_soil": soil_sat,
                "photo_url": photo_url_json,
            }),
        };
        // The run limit the zone had BEFORE this save (unset = 60). The
        // confirmation fires only when this save raises the limit past 60,
        // so re-saving an already-raised zone stays quiet.
        let prior_max_run: Option<u32> = editing_now.as_ref().and_then(|existing_slug| {
            config_json.with_untracked(|cfg| {
                cfg.get("zones")
                    .and_then(|z| z.get(existing_slug))
                    .and_then(|z| z.get("max_run_minutes"))
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
            })
        });
        if cap_raise_needs_confirm(max_run, prior_max_run) {
            pending_cap_min.set(max_run.unwrap_or(crate::config::schema::DEFAULT_MAX_RUN_MINUTES));
            pending_zone_name.set(confirm_name);
            pending_commit.set(Some((slug, entry)));
            confirm_open.set(true);
            return;
        }
        commit_zone(slug, entry);
    };

    // The configured controllers, by name.
    let controller_options = move || {
        let cfg = config_json.get();
        let arr = cfg
            .get("controllers")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        arr.into_iter()
            .filter_map(|c| controller_option(&c))
            .collect::<Vec<_>>()
    };
    let scanning = move || station_scan.with(|sc| sc.state == StationScanState::Scanning);

    // Ask the selected controller for its own zone list.
    //
    // No new endpoint: POST /api/v1/wizard/scan_zones takes a whole
    // controller entry and restores its redacted secrets server-side BY ENTRY
    // ID, so the entry is posted exactly as GET /api/config served it,
    // sentinel and all, and no token ever passes through the zone editor.
    // Transport fields (base_url/host/port) must go over untouched or the
    // probe is refused: the server pins them to the stored entry.
    //
    // `force` distinguishes the explicit Rescan control from the lazy first
    // touch, which is a no-op once results are cached for this controller.
    let run_station_scan = move |force: bool| {
        let ctrl_id = new_controller.get_untracked();
        if ctrl_id.is_empty() {
            return;
        }
        let kind = selected_kind.get_untracked();
        if !can_scan_zones(&kind) {
            return;
        }
        // A FAILED scan counts as cached too. The lazy trigger is focus on
        // the station field, so without this a rate-limited or offline
        // controller is probed again every time the user tabs back to copy
        // an id, which is the one state that most needs backoff: the whole
        // reason the scan is lazy is that a Rachio account has roughly 1700
        // requests a day and live polling already spends most of them. The
        // explicit Rescan button passes force and stays a one-click retry,
        // and selecting a different controller rescans on its own.
        let already = station_scan.with_untracked(|sc| {
            sc.controller_id == ctrl_id
                && matches!(
                    sc.state,
                    StationScanState::Scanning
                        | StationScanState::Ready
                        | StationScanState::Unavailable(_)
                )
        });
        if already && !force {
            return;
        }
        let Some(entry) = config_json.with_untracked(|cfg| {
            cfg.get("controllers")
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(ctrl_id.as_str()))
                })
                .cloned()
        }) else {
            return;
        };
        station_scan.set(StationScan {
            controller_id: ctrl_id.clone(),
            zones: Vec::new(),
            state: StationScanState::Scanning,
        });
        #[cfg(feature = "hydrate")]
        wasm_bindgen_futures::spawn_local(async move {
            let body = serde_json::json!({ "controller": entry });
            let result = async {
                let req = gloo_net::http::Request::post("/api/v1/wizard/scan_zones")
                    .json(&body)
                    .map_err(|e| e.to_string())?;
                let resp = req.send().await.map_err(|e| e.to_string())?;
                let v = resp
                    .json::<serde_json::Value>()
                    .await
                    .unwrap_or(serde_json::Value::Null);
                match v.get("zones").and_then(|z| z.as_array()) {
                    Some(arr) => Ok(arr
                        .iter()
                        .filter_map(|z| {
                            Some((
                                z.get("station_id")?.as_str()?.to_string(),
                                z.get("name")?.as_str()?.to_string(),
                            ))
                        })
                        .collect::<Vec<_>>()),
                    // Every failure mode lands here with the server's own
                    // trimmed category: offline, auth failed, rate limited,
                    // unsupported, demo instance, sentinel unresolvable.
                    None => Err(v
                        .get("detail")
                        .or_else(|| v.get("error"))
                        .and_then(|d| d.as_str())
                        .unwrap_or("the controller did not answer")
                        .to_string()),
                }
            }
            .await;
            // Detached continuation: the panel can be disposed mid-scan and a
            // bare set then panics (wasm release is panic=abort).
            let next = match result {
                Ok(zones) if !zones.is_empty() => StationScan {
                    controller_id: ctrl_id,
                    zones,
                    state: StationScanState::Ready,
                },
                Ok(_) => StationScan {
                    controller_id: ctrl_id,
                    zones: Vec::new(),
                    state: StationScanState::Unavailable(
                        "This controller reported no zones. Enter the id by hand below.".into(),
                    ),
                },
                Err(detail) => StationScan {
                    controller_id: ctrl_id,
                    zones: Vec::new(),
                    state: StationScanState::Unavailable(format!(
                        "Could not list this controller's zones ({detail}). Enter the id by \
                         hand below."
                    )),
                },
            };
            // A Some() back means the signal was disposed: the form went away
            // while the scan was in flight, and there is nothing to update.
            let _ = station_scan.try_set(next);
        });
        #[cfg(not(feature = "hydrate"))]
        {
            let _ = entry;
            station_scan.set(StationScan {
                controller_id: ctrl_id,
                zones: Vec::new(),
                state: StationScanState::Idle,
            });
        }
    };

    // What the choice of plants stands for, in words, and the numbers behind it
    // for who has them switched on. Both read the slug-keyed catalog the engine
    // waters by, so nothing is asked of the server.
    let species_facts = move || plant_facts(&new_species.get(), prefs.get());
    let species_numbers = move || {
        let p = crate::agronomy::species_profile_by_slug(&new_species.get());
        let (kc_min, kc_max) = crate::agronomy::kc_range(&p);
        format!("Crop coefficient {kc_min:.2} to {kc_max:.2} over the year.")
    };

    // The target the zone waters on while the two budget fields are
    // blank, resolved from the species picker exactly as the engine
    // resolves it, so the placeholder shows the number in effect and
    // follows the picker live.
    let inferred_target = move || inferred_weekly_target(&new_species.get());

    // The per-day rain cap in effect while the cap field is blank,
    // derived exactly as the engine derives it (the texture's FC-WP
    // spread times the root depth): the stored root override when this
    // zone carries one, else the species default from the shared
    // agronomy profile. Tracks the form's live texture and species picks
    // so the placeholder moves with them.
    let derived_rain_cap = move || {
        let root_override = editing_slug.get().and_then(|slug| {
            config_json.with(|cfg| {
                cfg.get("zones")
                    .and_then(|z| z.get(&slug))
                    .and_then(|z| z.get("root_depth_mm"))
                    .and_then(|v| v.as_f64())
            })
        });
        let root = root_override.unwrap_or_else(|| {
            crate::agronomy::species_profile_by_slug(&new_species.get()).root_depth_mm
        });
        derived_rain_cap_in(&new_soil.get(), root)
    };

    // The depth fields: inches in the configuration, the viewer's unit on the
    // page.
    let depth = Dimension::Depth;
    let depth_label = move |name: &str| format!("{name} ({})", depth.unit(prefs.get()));
    let automatic = move |stored: f64, dim: Dimension| {
        let p = prefs.get();
        format!(
            "Automatic: {:.*}",
            dim.precision(p),
            dim.to_display(stored, p)
        )
    };

    // Which method governs THIS zone once its own choice and the setting for
    // the yard are resolved. The two weekly-only knobs follow it: by soil
    // moisture the target is a ceiling and sessions do not exist.
    let yard_method = move || {
        config_json.with(|cfg| {
            cfg.pointer("/engine/scheduling_model")
                .and_then(|v| v.as_str())
                .unwrap_or("soil")
                .to_string()
        })
    };
    let soil_governed = Memo::new(move |_| {
        let own = new_sched_model.get();
        (if own.is_empty() { yard_method() } else { own }) == "soil"
    });
    let method_options = Signal::derive(move || {
        let yard = match yard_method().as_str() {
            "weekly" => "Like the rest of the yard (weekly amount)",
            _ => "Like the rest of the yard (soil moisture)",
        };
        vec![
            Opt::new("", yard),
            Opt::new("soil", "Soil moisture"),
            Opt::new("weekly", "Weekly amount"),
        ]
    });

    let (rate, set_rate) = text_number(new_precip);
    let (weekly, set_weekly) = text_number(new_weekly_budget);
    let (sessions, set_sessions) = text_number(new_sessions);
    let (rain_cap, set_rain_cap) = text_number(new_rain_cap);
    let (max_run, set_max_run) = text_number(new_max_run);

    view! {
        <div>
            // The name leads, and the id is made from it, so nobody has to
            // think of one. (When editing, the id stays; the name changes.)
            <FormField label="Name">
                <input
                    type="text"
                    class="ui-input"
                    placeholder="Back Yard"
                    prop:value=move || new_display_name.get()
                    on:input=move |ev| {
                        let v = event_target_value(&ev);
                        new_display_name.set(v.clone());
                        if editing_slug.get().is_none() {
                            new_slug.set(crate::text::slugify(&v));
                        }
                    }
                />
            </FormField>

            <FormPart title="What grows here">
                <FormField label="Plants">
                    <Choice value=new_species options=plant_options()/>
                    <p class="form-effect">
                        {move || species_facts()} " "
                        <span class="nerd-only">{move || species_numbers()} " "</span>
                        <a href=doc_url("grass-species") target="_blank" rel="noopener noreferrer">
                            "About the plants"
                        </a>
                    </p>
                </FormField>

                <FormField label="Soil">
                    <Choice value=new_soil options=fixed(SOILS)/>
                    <p class="form-effect">
                        "It decides how much water the ground holds and how fast it takes it in. "
                        <a href=doc_url("soil-textures") target="_blank" rel="noopener noreferrer">
                            "How to tell which one you have"
                        </a>
                    </p>
                </FormField>

                {move || view! {
                    <FormField
                        label=format!("Area ({})", Dimension::Area.unit(prefs.get()))
                        helptext="A rough figure will do."
                    >
                        <NumberInput
                            dim=Dimension::Area
                            value=Signal::derive(move || Some(new_area.get()).filter(|v| *v > 0.0))
                            on_input=Callback::new(move |v: Option<f64>| new_area.set(v.unwrap_or(0.0)))
                            min=1.0
                        />
                    </FormField>
                }}
            </FormPart>

            <FormPart title="Sprinklers">
                <FormField label="Controller">
                    <Choice
                        value=new_controller
                        options=Signal::derive(controller_options)
                        // A station id only means anything to the controller it
                        // came from. Carried across a switch it persists an id
                        // the new controller has never heard of, and because the
                        // string is non-empty both the Unbound badge and the
                        // zone_unbound warning read it as bound, so the zone goes
                        // dark with nothing reporting it (or, between two
                        // numeric-station kinds, fires the wrong valve). Fires
                        // only on real interaction, so seeding the form and
                        // reopening it for another zone are unaffected. Dropping
                        // the cached scan with it keeps `enumerated` from briefly
                        // gating the picker on the previous controller's list.
                        on_change=Callback::new(move |_| {
                            new_station.set(String::new());
                            station_scan.set(StationScan::default());
                        })
                    />
                </FormField>

                <FormField label="Controller station">
                    // The list, only once a real one is in hand. It shows the
                    // controller's NAME for each zone and stores the id, so the
                    // names on either side are free to differ. A stored id the
                    // controller did not report (a zone that was removed on the
                    // vendor's side, or a value typed before the list existed)
                    // keeps its own line, so opening the form can never silently
                    // blank a working binding.
                    <Show when=move || enumerated.get()>
                        <Choice
                            value=new_station
                            options=Signal::derive(move || station_scan.with(|sc| {
                                std::iter::once(Opt::new("", "None yet"))
                                    .chain(sc.zones.iter().map(|(id, name)| {
                                        Opt::new(id.trim(), format!("{name} ({})", id.trim()))
                                    }))
                                    .collect()
                            }))
                        />
                    </Show>
                    // The free-text field, always present. It is the escape hatch
                    // for the kinds that cannot enumerate, for a controller that
                    // is offline right now, and for an id the scan did not
                    // report. Nothing about the list gates the save.
                    <div class="station-by-hand">
                        <input
                            type="text"
                            class="ui-input"
                            placeholder=move || station_placeholder(&selected_kind.get()).to_string()
                            prop:value=move || new_station.get()
                            on:input=move |ev| new_station.set(event_target_value(&ev))
                            // Lazy first touch: a scan is a live vendor request, so it
                            // waits for the user to actually reach for this field
                            // instead of firing on every editor open.
                            on:focus=move |_| run_station_scan(false)
                        />
                        <Show when=move || can_scan_zones(&selected_kind.get())>
                            <Button
                                variant="secondary"
                                loading=Signal::derive(scanning)
                                aria_label="List this controller's zones and their ids".to_string()
                                on_click=Callback::new(move |_| run_station_scan(true))
                            >
                                {move || if enumerated.get() { "List again" } else { "List zones" }}
                            </Button>
                        </Show>
                    </div>
                    <p class="form-effect">{move || station_help(&selected_kind.get())}</p>
                    // Why there is no list, in plain words. Never blocks anything.
                    {move || {
                        station_scan.with(|sc| match &sc.state {
                            StationScanState::Unavailable(why) if sc.controller_id == new_controller.get() => {
                                Some(view! { <p class="form-effect">{why.clone()}</p> })
                            }
                            _ => None,
                        })
                    }}
                    // The unbound warning: no station here AND no entry under this
                    // zone's slug in the controller's own zone map, which means
                    // every run answers zone_unknown and the zone never waters.
                    {move || {
                        let ctrl = new_controller.get();
                        if ctrl.is_empty() {
                            return None;
                        }
                        let slug = new_slug.get();
                        let controllers = config_json.with(|cfg| {
                            cfg.get("controllers")
                                .and_then(|v| v.as_array())
                                .cloned()
                                .unwrap_or_default()
                        });
                        let probe = serde_json::json!({
                            "controller_id": ctrl,
                            "controller_station": new_station.get(),
                        });
                        (!slug.is_empty() && !zone_is_bound(&probe, &slug, &controllers)).then(|| {
                            // Two reasons a zone reads unbound, and they need
                            // different words: nothing entered, or something
                            // entered that this controller cannot use.
                            let station = new_station.get();
                            let kind = selected_kind.get();
                            let bad_shape = !station.trim().is_empty()
                                && crate::station_id::station_is_dispatchable(&kind, station.trim())
                                    == Some(false);
                            let text = if bad_shape {
                                let expects = crate::station_id::station_expectation(&kind)
                                    .unwrap_or("an id of its own");
                                format!(
                                    "This controller cannot use \"{}\". It expects {expects}, so \
                                     nothing will water this zone until you change it.",
                                    station.trim()
                                )
                            } else {
                                "Nothing will water this zone until it has a station.".to_string()
                            };
                            view! { <p class="form-effect form-effect--warn">{text}</p> }
                        })
                    }}
                </FormField>

                <FormField label="Sprinkler type">
                    <Choice value=new_sprinkler options=fixed(SPRINKLERS)/>
                </FormField>

                {move || view! {
                    <FormField
                        label=format!("Measured rate ({})", Dimension::SprinklerRate.unit(prefs.get()))
                        helptext="From a test with cups on the lawn. Empty uses the usual rate of the type."
                    >
                        <NumberInput
                            dim=Dimension::SprinklerRate
                            value=rate
                            on_input=set_rate
                            min=0.0
                            placeholder=Signal::derive(move || automatic(
                                crate::agronomy::sprinkler_precip_mm_hr(&new_sprinkler.get()),
                                Dimension::SprinklerRate,
                            ))
                        />
                    </FormField>
                }}

                <FormField
                    label="Max run time (minutes)"
                    helptext="The longest single run. It is still split so the water can soak in."
                >
                    <NumberInput
                        value=max_run
                        on_input=set_max_run
                        min=5.0
                        max=360.0
                        step=5.0
                        placeholder=format!("Automatic: {}", crate::config::schema::DEFAULT_MAX_RUN_MINUTES)
                    />
                </FormField>
            </FormPart>

            <FormPart title="How much water">
                // The method leads the fields whose meaning it changes. Its
                // first line says what the yard's setting is today, so the
                // choice reads as a fact and not as a pointer to another page.
                <FormField label="Watering method">
                    <Choice value=new_sched_model options=method_options/>
                    <p class="form-effect">
                        {move || if soil_governed.get() {
                            "Waters when the soil has dried enough."
                        } else {
                            "Waters toward an amount a week, rain included."
                        }}
                    </p>
                </FormField>

                {move || {
                    let (name, help) = if soil_governed.get() {
                        (
                            "Weekly delivery ceiling",
                            "The most the sprinklers may put down in any 7 days. Rain does not count.",
                        )
                    } else {
                        ("Weekly target", "Water from the sprinklers and the rain together.")
                    };
                    view! {
                        <FormField label=depth_label(name) helptext=help>
                            <NumberInput
                                dim=depth
                                value=weekly
                                on_input=set_weekly
                                min=0.05
                                max=10.0
                                step=0.05
                                placeholder=Signal::derive(move || if soil_governed.get() {
                                    "No ceiling".to_string()
                                } else {
                                    automatic(inferred_target().0, depth)
                                })
                            />
                        </FormField>
                    }
                }}

                <Show when=move || !soil_governed.get()>
                    <FormField
                        label="Sessions per week"
                        helptext="How many mornings share the target."
                    >
                        <NumberInput
                            value=sessions
                            on_input=set_sessions
                            min=1.0
                            max=7.0
                            step=1.0
                            placeholder=Signal::derive(move || format!("Automatic: {}", inferred_target().1))
                        />
                    </FormField>
                </Show>

                {move || view! {
                    <FormField
                        label=depth_label("Rain the soil can bank per day")
                        helptext="The most rain one day can count. The rest drains past the roots."
                    >
                        <NumberInput
                            dim=depth
                            value=rain_cap
                            on_input=set_rain_cap
                            min=0.05
                            max=5.0
                            step=0.05
                            placeholder=Signal::derive(move || automatic(derived_rain_cap(), depth))
                        />
                    </FormField>
                }}
            </FormPart>

            <FormPart title="Soil probes">
                <super::soil_probes::SoilProbeEditor probes=new_soil_probes aggregation=new_soil_aggregation options=soil_sensor_opts/>
                // The two readings the probes are held against. Without a probe
                // they decide nothing.
                <Show when=move || !new_soil_probes.with(Vec::is_empty)>
                    <div class="u-grid-two">
                        <FormField label="Dry below (%)" helptext="Under it the zone reads dry.">
                            <NumberInput
                                value=Signal::derive(move || Some(new_soil_min.get()))
                                on_input=Callback::new(move |v: Option<f64>| if let Some(v) = v { new_soil_min.set(v) })
                                min=0.0
                                max=100.0
                                step=1.0
                            />
                        </FormField>
                        <FormField label="Wet enough at (%)" helptext="From here up it is not watered.">
                            <NumberInput
                                value=Signal::derive(move || Some(new_soil_sat.get()))
                                on_input=Callback::new(move |v: Option<f64>| if let Some(v) = v { new_soil_sat.set(v) })
                                min=0.0
                                max=100.0
                                step=1.0
                            />
                        </FormField>
                    </div>
                </Show>
            </FormPart>

            <FormPart title="Photo">
                <PhotoField value=new_photo_url/>
            </FormPart>

            // Its history, its probes and its entities are stored under the id,
            // so it is shown and never changes.
            <Show when=move || !new_slug.with(String::is_empty)>
                <p class="form-effect">
                    "Stored as " <code>{move || new_slug.get()}</code>
                    ". Its history and Home Assistant use this name, so it stays when you rename the zone."
                </p>
            </Show>

            <FormActions why=Signal::derive(move || {
                if result_ok.get() { String::new() } else { result_msg.get() }
            })>
                <Button variant="secondary" disabled=saving on_click=Callback::new(move |_| {
                    match on_cancel {
                        Some(cancel) => cancel.run(()),
                        None => close(),
                    }
                })>"Cancel"</Button>
                <Button
                    variant="primary"
                    disabled=saving
                    on_click=Callback::new(on_add)
                >
                    {move || if editing_slug.get().is_some() {
                        "Save zone changes"
                    } else {
                        "Add zone"
                    }}
                </Button>
            </FormActions>

            // Override-style confirmation for a run limit raised past 60:
            // the save is staged in pending_commit and lands only on
            // Confirm. Never a hard block; Cancel returns to the form
            // with the draft intact.
            <ConfirmSheet
                visible=confirm_open
                title="Raise run limit?"
                body=Signal::derive(move || {
                    format!(
                        "This allows {} to run up to {} minutes in a single watering. \
                         Cycle and soak still splits long runs to limit runoff.",
                        pending_zone_name.get(),
                        pending_cap_min.get()
                    )
                })
                confirm_label=Signal::derive(move || format!("Allow {} min", pending_cap_min.get()))
                on_confirm=Callback::new(move |()| {
                    if let Some((slug, entry)) = pending_commit.get_untracked() {
                        pending_commit.set(None);
                        commit_zone(slug, entry);
                    }
                })
            />
        </div>
    }
}

/// The one line under the station field, per controller kind: what the kind's
/// id looks like and, where it matters, that this field is not the binding.
pub(crate) fn station_help(kind: &str) -> &'static str {
    match kind {
        "opensprinkler_direct" => "The number of the station on OpenSprinkler, counting from 1.",
        "http_generic" => "The id your board gives the zone.",
        "rachio" => {
            "Rachio knows a zone by a long id, never by its number. List the zones and pick one."
        }
        "hydrawise" => {
            "The relay id of the zone, a number the Hydrawise app shows. This controller cannot \
             list its zones here."
        }
        "bhyve" | "rainbird" => {
            "The number of the station, counting from 1. This controller cannot list its zones \
             here."
        }
        "ha_service_call" => {
            "The switch or valve in Home Assistant, for example switch.back_yard_zone."
        }
        "mqtt_command" => {
            "An MQTT zone gets its topic and commands on the controller: Settings, Devices, Edit."
        }
        "esphome_native" => "The switch or valve on the device, for example switch.front_lawn.",
        "dry_run" => "A simulated controller takes any zone.",
        _ => "The id the controller uses for this zone.",
    }
}

/// Placeholder for the free-text station input, shaped like the kind's own
/// ids so an empty field still teaches the format.
pub(crate) fn station_placeholder(kind: &str) -> &'static str {
    match kind {
        "rachio" => "zone UUID",
        "http_generic" => "board zone id",
        "ha_service_call" => "switch.back_yard_zone",
        "esphome_native" => "switch.back_yard",
        "mqtt_command" => "Set on the controller",
        _ => "1",
    }
}

/// Where the station picker's zone list stands for the controller currently
/// selected in the form. Cached per controller id for the editing session:
/// a scan is a LIVE vendor request (Rachio's daily budget is roughly 1700
/// and live polling already spends most of it), so it fires lazily on first
/// interaction with the field and on an explicit rescan, never on open.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct StationScan {
    /// The controller id these results belong to. A different selection in
    /// the Controller picker invalidates them.
    pub controller_id: String,
    /// (station id, vendor zone name) in the order the controller reported.
    pub zones: Vec<(String, String)>,
    pub state: StationScanState,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) enum StationScanState {
    /// Not asked yet.
    #[default]
    Idle,
    /// A request is in flight.
    Scanning,
    /// The controller listed its zones. `zones` is non-empty.
    Ready,
    /// No list is available and the plain reason why. The free-text field
    /// stays exactly as it was; this never blocks the form. Only the
    /// hydrate build ever runs a scan, so ssr sees this variant read but
    /// never constructed.
    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    Unavailable(String),
}

impl StationScan {
    /// True only when a real list is in hand for THIS controller. Every
    /// "may the picker touch the binding" decision hangs off this.
    pub(crate) fn enumerated(&self, controller_id: &str) -> bool {
        self.controller_id == controller_id
            && self.state == StationScanState::Ready
            && !self.zones.is_empty()
    }
}

/// The existing zone key an ADD would replace, or `None` when the slug is
/// free.
///
/// Hyphens normalize to underscores because that is how dispatch resolves a
/// slug: "back-yard" and "back_yard" water the same valve, so letting the
/// two coexist would be its own defect. Returns the REAL stored key so the
/// refusal can name what the user already has.
pub(crate) fn zone_key_taken(cfg: &serde_json::Value, slug: &str) -> Option<String> {
    let want = slug.replace('-', "_");
    cfg.get("zones")
        .and_then(|z| z.as_object())
        .and_then(|m| m.keys().find(|k| k.replace('-', "_") == want).cloned())
}

/// The `controller_station` value a zone save should persist.
///
/// The form writes this field on EVERY save, including a save that only
/// changed the zone's area. So a blank draft must not be allowed to clear a
/// working binding just because the picker could not enumerate the
/// controller's zones (scan failed, rate limited, demo instance, or a kind
/// that cannot scan at all). When the picker DID enumerate, a blank is a
/// deliberate "None yet" choice and is honored.
///
/// A non-empty draft always wins: that is the user typing or picking.
pub(crate) fn station_to_persist(draft: &str, stored: &str, enumerated: bool) -> String {
    if !draft.trim().is_empty() {
        return draft.to_string();
    }
    if !enumerated && !stored.trim().is_empty() {
        return stored.to_string();
    }
    String::new()
}

/// The `controller_zone_name` label a zone save should persist: the
/// controller's own name for the bound zone, or `None`.
///
/// A pure label. Nothing dispatches on it and nothing keys on it, so the
/// only risk it carries is showing a stale name, which this rules out:
/// - the station matches something the scan just reported -> that name,
///   which also refreshes a name the vendor changed since the last bind;
/// - the station is unchanged from what was stored -> keep the stored label;
/// - anything else (a hand-typed station, a cleared binding) -> `None`,
///   because a label that no longer describes the bound zone is worse than
///   no label.
pub(crate) fn vendor_name_to_persist(
    station: &str,
    stored_station: &str,
    stored_name: Option<&str>,
    discovered: &[(String, String)],
) -> Option<String> {
    let s = station.trim();
    if s.is_empty() {
        return None;
    }
    if let Some((_, name)) = discovered.iter().find(|(id, _)| id.trim() == s) {
        let name = name.trim();
        return (!name.is_empty()).then(|| name.to_string());
    }
    if s == stored_station.trim() {
        return stored_name.map(str::to_string).filter(|n| !n.is_empty());
    }
    None
}

/// The controller-config key holding a kind's per-zone map, mirroring
/// `config::validate::controller_zone_map_covers` on the server. `None` for
/// the kinds that bind by the zone's station field alone.
pub(crate) fn controller_zone_map_key(kind: &str) -> Option<&'static str> {
    match kind {
        "rachio" => Some("zone_uuid_map"),
        "hydrawise" => Some("zone_relay_map"),
        "bhyve" | "rainbird" => Some("zone_station_map"),
        "ha_service_call" | "esphome_native" => Some("zone_entity_map"),
        "mqtt_command" => Some("zone_command_map"),
        _ => None,
    }
}

/// Whether a zone is bound to anything that will actually fire it: a
/// non-empty station on the zone entry, or an entry under this zone's slug
/// in the controller's own zone map (the fallback that keeps pre-picker
/// configs watering). Hyphens normalize to underscores on both sides, the
/// way dispatch resolves them.
///
/// The station only counts when the kind can dispatch its SHAPE, judged by
/// the shared `crate::station_id` helpers that dispatch itself binds with, so
/// a value the controller will never accept does not read as a binding.
///
/// Two kinds do not follow that rule and are answered before it, matching
/// `config::validate` on the server: `dry_run` is always bound (it accepts
/// any slug), and `mqtt_command` ignores the station field entirely (its per-zone value is
/// a command struct), so only its map counts.
///
/// An unbound zone looks completely healthy today and only reveals itself
/// when a run answers zone_unknown. This is what the card badge and the
/// editor line read.
pub(crate) fn zone_is_bound(
    zone: &serde_json::Value,
    slug: &str,
    controllers: &[serde_json::Value],
) -> bool {
    let ctrl_id = zone
        .get("controller_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if ctrl_id.is_empty() {
        // No controller at all already has its own badge; do not double up.
        return true;
    }
    let Some(entry) = controllers
        .iter()
        .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(ctrl_id))
    else {
        // References a controller that does not exist: a validation error in
        // its own right, not an unbound zone.
        return true;
    };
    let kind = entry.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    // Simulated hardware accepts any zone, bound or not, so there is nothing
    // to be unbound from. Matches station_help("dry_run") and the server's
    // controller_zone_map_covers.
    if kind == "dry_run" {
        return true;
    }
    let station = zone
        .get("controller_station")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    // A non-empty station is evidence of a binding only when the kind can
    // dispatch that SHAPE. This is the same `station_id` code the server's
    // config check and `runtime::build_controllers` use, so the badge, the
    // warning and the valve can never disagree. It answers None for the
    // kinds that ignore the field (MQTT, whose per-zone value is a command
    // struct), which leaves the controller's own map as the only test.
    //
    // A value the kind's parser rejects is the issue #8 shape one step on: a
    // Rachio UUID left on a zone moved to Hydrawise reads as bound, dispatch
    // ignores it, and the zone silently never waters.
    if !station.is_empty()
        && crate::station_id::station_is_dispatchable(kind, station) == Some(true)
    {
        return true;
    }
    let Some(map_key) = controller_zone_map_key(kind) else {
        return false;
    };
    let want = slug.replace('-', "_");
    entry
        .get("config")
        .and_then(|c| c.get(map_key))
        .and_then(|m| m.as_object())
        .is_some_and(|m| m.keys().any(|k| k.replace('-', "_") == want))
}

/// How a zone's controller binding reads on a card or in the editor: an
/// identity fact, never a status. The controller id always leads; the
/// controller's own name for the zone follows when a bind captured it,
/// falling back to the raw station id and then to the controller alone.
pub(crate) fn binding_display(ctrl_id: &str, station: &str, vendor_name: Option<&str>) -> String {
    let station = station.trim();
    match vendor_name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => format!("{ctrl_id} \u{00b7} {name}"),
        None if !station.is_empty() => format!("{ctrl_id} \u{00b7} station {station}"),
        None => ctrl_id.to_string(),
    }
}

/// Reset the zone draft signals back to a blank "new zone" state.
/// Shared by the page's Cancel toggle and the form's post-add cleanup
/// so the two stay in sync. Mirrors the original inline reset: clears
/// edit-mode plus the free-text fields, and restores the default area;
/// the species/soil/sprinkler/controller pickers retain their prior
/// selection exactly as before.
/// The weekly target a zone waters on when neither budget field is set,
/// from the SPECIES it is planted with. The engine's own resolution,
/// called directly, so the placeholder cannot promise a target the
/// engine does not water on.
pub fn inferred_weekly_target(species_slug: &str) -> (f64, u32) {
    crate::agronomy::default_weekly_target_in(species_slug)
}

/// The per-day rain-credit cap (inches) the engine derives while the
/// zone's `rain_credit_cap_in` is blank: TAW = (field capacity - wilting
/// point) x root depth, converted to inches. Reads the same shared
/// `agronomy` catalog `engine::soil_catalog::taw_mm` reads, so the
/// placeholder and the cap in effect come from one set of numbers rather
/// than two that can drift. An unknown slug takes the sandy_loam spread,
/// matching this form's own load default for an unset texture.
pub fn derived_rain_cap_in(soil_slug: &str, root_depth_mm: f64) -> f64 {
    // The engine's own function, called directly. Not a mirror of it.
    let texture = crate::config::schema::SoilTexture::from_slug(soil_slug);
    crate::units::mm_to_in(crate::engine::taw_mm(texture, root_depth_mm))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn reset_zone_draft(
    editing_slug: RwSignal<Option<String>>,
    new_slug: RwSignal<String>,
    new_display_name: RwSignal<String>,
    new_area: RwSignal<f64>,
    new_precip: RwSignal<String>,
    new_max_run: RwSignal<String>,
    new_weekly_budget: RwSignal<String>,
    new_sessions: RwSignal<String>,
    new_rain_cap: RwSignal<String>,
    new_sched_model: RwSignal<String>,
    new_station: RwSignal<String>,
    new_photo_url: RwSignal<String>,
    new_soil_probes: RwSignal<Vec<crate::config::SoilProbeConfig>>,
    new_soil_aggregation: RwSignal<crate::config::SoilAggregation>,
    new_soil_min: RwSignal<f64>,
    new_soil_sat: RwSignal<f64>,
) {
    editing_slug.set(None);
    new_slug.set(String::new());
    new_display_name.set(String::new());
    new_area.set(1000.0);
    new_precip.set(String::new());
    new_max_run.set(String::new());
    new_weekly_budget.set(String::new());
    new_sessions.set(String::new());
    new_rain_cap.set(String::new());
    new_sched_model.set(String::new());
    new_station.set(String::new());
    new_photo_url.set(String::new());
    new_soil_probes.set(Vec::new());
    new_soil_aggregation.set(Default::default());
    new_soil_min.set(30.0);
    new_soil_sat.set(70.0);
}

/// The run-limit confirmation predicate: a save needs the override-style
/// confirm exactly when the NEW effective limit crosses 60 minutes AND is
/// an increase over the prior effective limit (unset reads as the 60
/// default on both sides). Lowering, keeping, or re-saving an
/// already-raised value stays quiet; only crossing (or raising further
/// past) the line asks.
pub(crate) fn cap_raise_needs_confirm(
    new_minutes: Option<u32>,
    prior_minutes: Option<u32>,
) -> bool {
    let new_eff = new_minutes.unwrap_or(crate::config::schema::DEFAULT_MAX_RUN_MINUTES);
    let prior_eff = prior_minutes.unwrap_or(crate::config::schema::DEFAULT_MAX_RUN_MINUTES);
    new_eff > 60 && new_eff > prior_eff
}

/// One line of the Controller list: its name and what it is. A turned-off
/// controller keeps its place but says so, because a zone bound to it does not
/// water until it is switched back on under Devices.
fn controller_option(c: &serde_json::Value) -> Option<Opt> {
    let text = |key: &str| c.get(key).and_then(|v| v.as_str());
    let id = text("id")?;
    let name = controller_name(id);
    let kind = text("kind").map(crate::components::controllers_form::controller_kind_pretty);
    let label = match kind.filter(|kind| !kind.is_empty() && *kind != name) {
        Some(kind) => format!("{name} ({kind})"),
        None => name,
    };
    let off = c.get("enabled").and_then(|v| v.as_bool()) == Some(false);
    Some(Opt::new(
        id,
        if off {
            format!("{label}, turned off")
        } else {
            label
        },
    ))
}

/// A controller as the Devices page calls it.
pub(crate) fn controller_name(id: &str) -> String {
    crate::config::kind_labels::friendly_source_name(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A controller is offered by its name and what it is, never by its id. A
    /// turned-off one is still offered but says so, since its zones do not
    /// water until it is switched back on.
    #[test]
    fn a_controller_is_offered_by_name_and_a_turned_off_one_says_so() {
        let line = |c: serde_json::Value| {
            let option = controller_option(&c).unwrap();
            (option.value, option.label)
        };
        let of = |id: &str, label: &str| (id.to_string(), label.to_string());
        assert_eq!(
            line(
                serde_json::json!({"id": "back_shed", "kind": "opensprinkler_direct", "enabled": true})
            ),
            of("back_shed", "Back Shed (OpenSprinkler)")
        );
        assert_eq!(
            line(serde_json::json!({"id": "back_shed", "kind": "rachio", "enabled": false})),
            of("back_shed", "Back Shed (Rachio), turned off")
        );
        // A name that already says what it is stands alone, and an entry
        // without a kind still has its name.
        assert_eq!(
            line(serde_json::json!({"id": "opensprinkler", "kind": "opensprinkler_direct"})),
            of("opensprinkler", "OpenSprinkler")
        );
        assert_eq!(line(serde_json::json!({"id": "dry"})), of("dry", "Dry"));
        assert!(controller_option(&serde_json::json!({"kind": "rachio"})).is_none());
    }

    /// The form and the cards read one table, and the catalog the engine waters
    /// by knows every plant, soil and sprinkler that is offered.
    #[test]
    fn every_offered_plant_soil_and_sprinkler_is_known_to_the_engine() {
        for (_, slug, name) in PLANTS {
            assert_eq!(pretty_species(slug), *name);
            let as_species: Result<crate::config::schema::GrassSpecies, _> =
                serde_json::from_value(serde_json::json!(slug));
            assert!(as_species.is_ok(), "{slug}");
        }
        for (slug, name) in SOILS {
            assert_eq!(pretty_soil(slug), *name);
            let as_soil: Result<crate::config::schema::SoilTexture, _> =
                serde_json::from_value(serde_json::json!(slug));
            assert!(as_soil.is_ok(), "{slug}");
        }
        for (slug, name) in SPRINKLERS {
            assert_eq!(sprinkler_label(slug), *name);
            let as_head: Result<crate::config::schema::SprinklerType, _> =
                serde_json::from_value(serde_json::json!(slug));
            assert!(as_head.is_ok(), "{slug}");
        }
        assert_eq!(pretty_species(""), "Not set");
        assert_eq!(pretty_species("moss"), "Unknown");
    }

    // ---- the picker must never clear a binding it could not enumerate ----

    /// THE UPGRADE-SAFETY TEST for the form. The zone editor writes
    /// controller_station on EVERY save, so a picker that came up empty
    /// (scan failed, rate limited, demo instance, or one of the six kinds
    /// that cannot enumerate) would silently unbind a working zone the
    /// moment its owner edited its area.
    #[test]
    fn a_picker_that_could_not_enumerate_never_clears_a_binding() {
        // The reporter's zone after the load-time backfill: a uuid on the
        // entry. He opens it to change the sprinkler type; the scan fails.
        assert_eq!(
            station_to_persist("", "1f00aa00-0000-4000-8000-0000000000a1", false),
            "1f00aa00-0000-4000-8000-0000000000a1"
        );
        // Same for a plain station number on a kind that cannot scan.
        assert_eq!(station_to_persist("", "3", false), "3");
        assert_eq!(station_to_persist("   ", "3", false), "3");
    }

    #[test]
    fn an_enumerated_picker_honors_an_explicit_unbind_and_a_typed_value_always_wins() {
        // The picker listed the controller's zones and the user chose
        // "(not bound)". That is a deliberate choice, so it is honored.
        assert_eq!(station_to_persist("", "3", true), "");
        // A non-empty draft always wins, enumerated or not: it is the user
        // typing or picking.
        assert_eq!(station_to_persist("7", "3", true), "7");
        assert_eq!(station_to_persist("7", "3", false), "7");
        // Nothing stored and nothing drafted stays empty either way.
        assert_eq!(station_to_persist("", "", true), "");
        assert_eq!(station_to_persist("", "", false), "");
    }

    // ---- the vendor label ----

    #[test]
    fn the_vendor_name_follows_the_binding_and_never_goes_stale() {
        let scan = vec![
            ("uuid-a".to_string(), "Front Lawn".to_string()),
            ("uuid-b".to_string(), "Back Lawn".to_string()),
        ];
        // Bound to something the scan reported: that name, which also
        // refreshes a label the vendor renamed since the last bind.
        assert_eq!(
            vendor_name_to_persist("uuid-a", "uuid-a", Some("Front Yard"), &scan),
            Some("Front Lawn".to_string())
        );
        // Station unchanged and not in the scan (or no scan at all): keep
        // the stored label rather than dropping it.
        assert_eq!(
            vendor_name_to_persist("uuid-z", "uuid-z", Some("Orchard"), &[]),
            Some("Orchard".to_string())
        );
        // Station hand-typed to something new: the old label no longer
        // describes it, so it goes rather than misleading.
        assert_eq!(
            vendor_name_to_persist("uuid-c", "uuid-a", Some("Front Lawn"), &scan),
            None
        );
        // Unbound carries no label.
        assert_eq!(
            vendor_name_to_persist("", "uuid-a", Some("Front Lawn"), &scan),
            None
        );
    }

    #[test]
    fn the_binding_reads_as_an_identity_fact() {
        assert_eq!(
            binding_display("rachio_main", "uuid-a", Some("Front Lawn")),
            "rachio_main \u{00b7} Front Lawn"
        );
        assert_eq!(
            binding_display("os_main", "3", None),
            "os_main \u{00b7} station 3"
        );
        assert_eq!(binding_display("os_main", "", None), "os_main");
        // A blank stored label does not produce a trailing separator.
        assert_eq!(
            binding_display("os_main", "3", Some("  ")),
            "os_main \u{00b7} station 3"
        );
    }

    // ---- unbound detection ----

    fn rachio(map: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "id": "rachio_main",
            "kind": "rachio",
            "config": { "api_token": "t", "device_id": "d", "zone_uuid_map": map },
        })
    }

    #[test]
    fn a_zone_with_a_station_or_a_map_entry_is_bound() {
        const UUID_A: &str = "1f00aa00-0000-4000-8000-0000000000a1";
        const UUID_B: &str = "1f00aa00-0000-4000-8000-0000000000a2";
        let controllers = vec![rachio(serde_json::json!({ "back-yard": UUID_B }))];
        // Station on the entry. It has to be a shape Rachio can dispatch:
        // the station only counts when the kind can actually use it.
        let z = serde_json::json!({ "controller_id": "rachio_main", "controller_station": UUID_A });
        assert!(zone_is_bound(&z, "front_yard", &controllers));
        // No station, but the controller's own map covers the slug. This is
        // the issue #8 reporter's shape and it must NOT read as unbound.
        let z = serde_json::json!({ "controller_id": "rachio_main", "controller_station": "" });
        assert!(
            zone_is_bound(&z, "back_yard", &controllers),
            "hyphens normalize on both sides, exactly like dispatch"
        );
    }

    #[test]
    fn a_zone_bound_by_neither_path_reads_as_unbound() {
        let controllers = vec![rachio(serde_json::json!({}))];
        let z = serde_json::json!({ "controller_id": "rachio_main", "controller_station": "  " });
        assert!(!zone_is_bound(&z, "front_yard", &controllers));
        // A map-less kind has only the station field, so an empty one is
        // unbound with no fallback to check.
        let os = vec![serde_json::json!({
            "id": "os_main", "kind": "opensprinkler_direct", "config": { "host": "192.0.2.10" }
        })];
        let z = serde_json::json!({ "controller_id": "os_main", "controller_station": "" });
        assert!(!zone_is_bound(&z, "front_yard", &os));
    }

    #[test]
    fn no_controller_and_a_missing_controller_are_not_reported_as_unbound() {
        let controllers = vec![rachio(serde_json::json!({}))];
        // No controller at all already has its own badge and its own save
        // gate; a second warning on top would be noise.
        let z = serde_json::json!({ "controller_id": "", "controller_station": "" });
        assert!(zone_is_bound(&z, "front_yard", &controllers));
        // A controller that does not exist is a validation error in its own
        // right, not an unbound zone.
        let z = serde_json::json!({ "controller_id": "gone", "controller_station": "" });
        assert!(zone_is_bound(&z, "front_yard", &controllers));
    }

    // ---- adding must never replace ----

    /// `commit_zone` inserts by key, which REPLACES. Without the collision
    /// check an add whose name slugifies onto an existing zone silently
    /// wipes that zone's binding, its vendor label, and every agronomic
    /// field this form does not carry, and the server's zone-key rename
    /// guard never fires because the key SET did not change.
    #[test]
    fn an_add_whose_name_collides_with_an_existing_zone_is_caught() {
        let cfg = serde_json::json!({
            "zones": {
                "back_yard": { "display_name": "Back Yard", "controller_station": "uuid-b" },
                "side-yard": { "display_name": "Side Yard", "controller_station": "2" }
            }
        });
        // "Back Yard" slugifies to back_yard, which is taken.
        assert_eq!(
            zone_key_taken(&cfg, "back_yard"),
            Some("back_yard".to_string())
        );
        // Hyphens normalize the way dispatch resolves them, so a hyphenated
        // stored key and an underscored new one are the same zone.
        assert_eq!(
            zone_key_taken(&cfg, "side_yard"),
            Some("side-yard".to_string()),
            "the REAL stored key comes back so the refusal can name it"
        );
        // A genuinely new zone is free.
        assert_eq!(zone_key_taken(&cfg, "orchard"), None);
        // No zones at all, and a config that never loaded.
        assert_eq!(zone_key_taken(&serde_json::json!({}), "orchard"), None);
        assert_eq!(zone_key_taken(&serde_json::Value::Null, "orchard"), None);
    }

    // ---- per-kind honesty ----

    fn ctrl(id: &str, kind: &str, config: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "id": id, "kind": kind, "config": config })
    }

    /// MQTT never reads the station field, so whatever is typed there is not
    /// evidence of a binding. Certifying it hid the exact silent-never-
    /// waters state the badge exists to surface.
    #[test]
    fn an_mqtt_zone_is_bound_only_by_its_command_map() {
        let empty = vec![ctrl(
            "mqtt_main",
            "mqtt_command",
            serde_json::json!({ "broker_host": "b", "zone_command_map": {} }),
        )];
        let z = serde_json::json!({ "controller_id": "mqtt_main", "controller_station": "1" });
        assert!(
            !zone_is_bound(&z, "front_yard", &empty),
            "a station on an MQTT zone binds nothing"
        );
        let mapped = vec![ctrl(
            "mqtt_main",
            "mqtt_command",
            serde_json::json!({
                "broker_host": "b",
                "zone_command_map": { "front-yard": { "topic": "t" } }
            }),
        )];
        let z = serde_json::json!({ "controller_id": "mqtt_main", "controller_station": "" });
        assert!(
            zone_is_bound(&z, "front_yard", &mapped),
            "the map is the binding, with hyphens normalized"
        );
    }

    #[test]
    fn a_dry_run_zone_is_always_bound() {
        let dry = vec![ctrl(
            "demo_controller",
            "dry_run",
            serde_json::json!({ "simulate_runs": false }),
        )];
        let z = serde_json::json!({ "controller_id": "demo_controller", "controller_station": "" });
        assert!(
            zone_is_bound(&z, "front_yard", &dry),
            "simulated hardware accepts any zone, matching station_help(\"dry_run\")"
        );
    }

    #[test]
    fn an_esphome_zone_is_bound_by_a_switch_or_a_valve() {
        let bound = |station: &str, map: serde_json::Value| {
            let config = serde_json::json!({ "host": "192.0.2.60", "zone_entity_map": map });
            let controllers = vec![ctrl("esphome_main", "esphome_native", config)];
            let zone = serde_json::json!({
                "controller_id": "esphome_main",
                "controller_station": station
            });
            zone_is_bound(&zone, "front_yard", &controllers)
        };
        let none = serde_json::json!({});
        assert!(bound("switch.front_lawn", none.clone()));
        assert!(!bound("", none.clone()));
        assert!(!bound("3", none));
        assert!(bound(
            "",
            serde_json::json!({ "front-yard": "valve.front_lawn" })
        ));
    }

    // ---- the vendor label follows the controller, not just the station ----

    /// Station ids collide across controllers of the same kind (station "1"
    /// on two OpenSprinklers), so a label kept on the station string alone
    /// would state a binding that does not exist.
    #[test]
    fn the_vendor_label_is_dropped_when_the_controller_changes() {
        // The save path filters `stored_name` on the stored controller id
        // before calling this, so a changed controller arrives as None.
        assert_eq!(
            vendor_name_to_persist("1", "1", None, &[]),
            None,
            "no label survives a controller change with no scan to re-resolve it"
        );
        // And with the controller unchanged the label is kept.
        assert_eq!(
            vendor_name_to_persist("1", "1", Some("Front Lawn"), &[]),
            Some("Front Lawn".to_string())
        );
    }

    /// The same guard on the scan cache: `enumerated` is false once the
    /// selected controller differs from the one that was scanned, and the
    /// save path passes an empty list in that case rather than matching a
    /// station id against another controller's zones.
    #[test]
    fn a_cached_scan_from_another_controller_cannot_name_this_zone() {
        let other = StationScan {
            controller_id: "os_main".into(),
            zones: vec![("1".into(), "Front Lawn".into())],
            state: StationScanState::Ready,
        };
        assert!(!other.enumerated("os_shed"));
        // What the save path hands the resolver once the guard says no.
        assert_eq!(vendor_name_to_persist("1", "1", None, &[]), None);
        // With the matching controller the same station does resolve.
        assert!(other.enumerated("os_main"));
        assert_eq!(
            vendor_name_to_persist("1", "", None, &other.zones),
            Some("Front Lawn".to_string())
        );
    }

    /// The client twin of `zone_station_unparseable`: the card badge and the
    /// server's config check must agree, or a user is told two different
    /// things about the same zone. Both call `station_id`, which is what
    /// dispatch binds with.
    #[test]
    fn a_station_the_kind_cannot_use_does_not_read_as_bound() {
        const UUID: &str = "1f00aa00-0000-4000-8000-0000000000a1";
        let hydrawise = vec![ctrl(
            "hydrawise_main",
            "hydrawise",
            serde_json::json!({ "api_key": "k", "controller_id": 7, "zone_relay_map": {} }),
        )];
        // A Rachio UUID left behind on a zone moved to Hydrawise.
        let z = serde_json::json!({
            "controller_id": "hydrawise_main",
            "controller_station": UUID
        });
        assert!(!zone_is_bound(&z, "front_yard", &hydrawise));
        // The relay id it should have been.
        let z = serde_json::json!({
            "controller_id": "hydrawise_main",
            "controller_station": "42"
        });
        assert!(zone_is_bound(&z, "front_yard", &hydrawise));
        // A station number on a Rachio zone: the original defect.
        let rachio_ctrl = vec![ctrl(
            "rachio_main",
            "rachio",
            serde_json::json!({ "api_token": "t", "device_id": "d", "zone_uuid_map": {} }),
        )];
        let z = serde_json::json!({
            "controller_id": "rachio_main",
            "controller_station": "3"
        });
        assert!(!zone_is_bound(&z, "front_yard", &rachio_ctrl));
    }

    /// The fallback rule is unchanged: whatever is in the station field, a
    /// zone the controller's own map covers still waters, so it is bound.
    #[test]
    fn an_unusable_station_still_reads_as_bound_when_the_map_covers_the_zone() {
        let mapped = vec![ctrl(
            "rachio_main",
            "rachio",
            serde_json::json!({
                "api_token": "t", "device_id": "d",
                "zone_uuid_map": { "front-yard": "1f00aa00-0000-4000-8000-0000000000a1" }
            }),
        )];
        let z = serde_json::json!({
            "controller_id": "rachio_main",
            "controller_station": "3"
        });
        assert!(zone_is_bound(&z, "front_yard", &mapped));
    }

    #[test]
    fn every_map_bearing_kind_has_a_map_key_and_the_rest_have_none() {
        for kind in [
            "rachio",
            "hydrawise",
            "bhyve",
            "rainbird",
            "ha_service_call",
            "esphome_native",
            "mqtt_command",
        ] {
            assert!(
                controller_zone_map_key(kind).is_some(),
                "{kind} holds a per-zone map that dispatch reads"
            );
        }
        for kind in ["opensprinkler_direct", "http_generic", "dry_run", ""] {
            assert_eq!(
                controller_zone_map_key(kind),
                None,
                "{kind} binds by the zone's station field alone"
            );
        }
    }

    #[test]
    fn every_controller_kind_has_its_own_station_help_and_placeholder() {
        use crate::components::controllers_form::controller_kind_options;
        let generic = station_help("");
        for (kind, _) in controller_kind_options() {
            assert_ne!(
                station_help(&kind),
                generic,
                "{kind} needs its own line; the generic fallback is for an \
                 unselected controller"
            );
            assert!(!station_placeholder(&kind).is_empty());
        }
    }

    #[test]
    fn a_scan_only_counts_as_enumerated_for_the_controller_it_came_from() {
        let ready = StationScan {
            controller_id: "rachio_main".into(),
            zones: vec![("uuid-a".into(), "Front Lawn".into())],
            state: StationScanState::Ready,
        };
        assert!(ready.enumerated("rachio_main"));
        // Switching the Controller picker invalidates the list, so a stale
        // one can never authorize clearing the new controller's binding.
        assert!(!ready.enumerated("os_main"));
        // In flight, failed, or empty is never enumerated.
        assert!(!StationScan {
            controller_id: "rachio_main".into(),
            zones: Vec::new(),
            state: StationScanState::Ready,
        }
        .enumerated("rachio_main"));
        assert!(!StationScan {
            controller_id: "rachio_main".into(),
            zones: vec![("uuid-a".into(), "Front Lawn".into())],
            state: StationScanState::Scanning,
        }
        .enumerated("rachio_main"));
        assert!(!StationScan::default().enumerated(""));
    }

    #[test]
    fn cap_raise_confirm_predicate_matrix() {
        // Crossing the 60 minute line asks.
        assert!(cap_raise_needs_confirm(Some(90), None));
        assert!(cap_raise_needs_confirm(Some(61), Some(60)));
        // Raising an already-raised limit further asks again.
        assert!(cap_raise_needs_confirm(Some(120), Some(90)));
        // At or under 60 never asks.
        assert!(!cap_raise_needs_confirm(None, None));
        assert!(!cap_raise_needs_confirm(Some(60), None));
        assert!(!cap_raise_needs_confirm(Some(45), Some(90)));
        // Unchanged or lowered stays quiet, even while still above 60.
        assert!(!cap_raise_needs_confirm(Some(90), Some(90)));
        assert!(!cap_raise_needs_confirm(Some(90), Some(120)));
        // Clearing back to the default stays quiet.
        assert!(!cap_raise_needs_confirm(None, Some(120)));
    }
}

/// What can grow in a zone: the lawns by the season they grow in, then the
/// beds, by name within each group so no region's lawn leads the list.
const PLANTS: &[(&str, &str, &str)] = &[
    (WARM, "bahia", "Bahia"),
    (WARM, "bermuda", "Bermuda"),
    (WARM, "centipede", "Centipede"),
    (WARM, "kikuyu", "Kikuyu"),
    (WARM, "st_augustine", "St. Augustine"),
    (WARM, "zoysia", "Zoysia"),
    (COOL, "kentucky_bluegrass", "Kentucky bluegrass"),
    (COOL, "perennial_ryegrass", "Perennial ryegrass"),
    (COOL, "tall_fescue", "Tall fescue"),
    (BEDS, "ornamental_shrubs", "Shrubs"),
    (BEDS, "vegetable_garden", "Vegetables"),
    (BEDS, "drip_xeriscape", "Dry garden"),
    (BEDS, "other", "Something else"),
];
const WARM: &str = "Lawn for warm summers";
const COOL: &str = "Lawn for cool summers";
const BEDS: &str = "Beds and gardens";

const SOILS: &[(&str, &str)] = &[
    ("sand", "Sand"),
    ("loamy_sand", "Loamy sand"),
    ("sandy_loam", "Sandy loam"),
    ("loam", "Loam"),
    ("silt_loam", "Silt loam"),
    ("clay_loam", "Clay loam"),
    ("clay", "Clay"),
];

pub(crate) const SPRINKLERS: &[(&str, &str)] = &[
    ("rotor", "Rotor"),
    ("spray", "Spray"),
    ("mp_rotator", "MP rotator"),
    ("drip", "Drip"),
    ("bubbler", "Bubbler"),
    ("other", "Something else"),
];

fn plant_options() -> Signal<Vec<Opt>> {
    Signal::stored(
        PLANTS
            .iter()
            .map(|(group, slug, name)| Opt::of(group, *slug, *name))
            .collect(),
    )
}

/// The zones of a configuration by the name people gave them, for a form that
/// asks for one.
pub(crate) fn zone_options(cfg: &serde_json::Value) -> Vec<Opt> {
    let zones = cfg.get("zones").and_then(|z| z.as_object());
    zones
        .into_iter()
        .flatten()
        .map(|(slug, zone)| {
            let name = zone
                .get("display_name")
                .and_then(|v| v.as_str())
                .filter(|name| !name.is_empty());
            Opt::new(
                slug,
                name.map_or_else(
                    || crate::config::kind_labels::humanize_id(slug),
                    str::to_string,
                ),
            )
        })
        .collect()
}

/// What people call the zone with this slug.
pub(crate) fn zone_name(cfg: &serde_json::Value, slug: &str) -> String {
    zone_options(cfg)
        .into_iter()
        .find(|zone| zone.value == slug)
        .map_or_else(
            || crate::config::kind_labels::humanize_id(slug),
            |zone| zone.label,
        )
}

/// The name a table gives a stored word, for the cards and the setup guide.
fn name_in(table: impl Iterator<Item = (&'static str, &'static str)>, slug: &str) -> &'static str {
    if slug.is_empty() {
        return "Not set";
    }
    table
        .into_iter()
        .find(|(known, _)| *known == slug)
        .map_or("Unknown", |(_, name)| name)
}

/// What a plant needs, in the viewer's units.
pub(crate) fn plant_facts(slug: &str, prefs: UnitPrefs) -> String {
    let p = crate::agronomy::species_profile_by_slug(slug);
    let depth = fmt_root_depth_mm(p.root_depth_mm, prefs);
    format!(
        "Roots about {depth} deep, and does well until {:.0}% of the water down there is used.",
        p.mad_pct * 100.0
    )
}

pub(crate) fn pretty_species(slug: &str) -> &'static str {
    name_in(PLANTS.iter().map(|(_, slug, name)| (*slug, *name)), slug)
}

fn pretty_soil(slug: &str) -> &'static str {
    name_in(SOILS.iter().copied(), slug)
}

pub(crate) fn sprinkler_label(slug: &str) -> &'static str {
    name_in(SPRINKLERS.iter().copied(), slug)
}

/// Single zone row. Extracted into its own component so the
/// monomorphized type of the badges + 7 KV rows + edit/delete
/// closures stays inside one boundary instead of compounding
/// through the page's outer view.
#[component]
fn ZoneCard(
    slug: String,
    zone: serde_json::Value,
    config_json: RwSignal<serde_json::Value>,
    nav_form: Callback<FormState>,
    /// Delete the zone with this slug; its name goes into the notice.
    on_delete: Callback<(String, String)>,
    /// Display-unit prefs, passed by value (this card is built from a static
    /// serde_json zone, not reactive); mirrors VerdictCell's `prefs` prop.
    prefs: UnitPrefs,
) -> impl IntoView {
    let display = zone
        .get("display_name")
        .and_then(|v| v.as_str())
        .unwrap_or(&slug)
        .to_string();
    let species_slug = zone
        .get("species")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let soil_slug = zone
        .get("soil_texture")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let area = zone
        .get("area_sqft")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let ctrl_id = zone
        .get("controller_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let station = zone
        .get("controller_station")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // The controller's own name for the bound zone, captured when the
    // binding was made. A label only; nothing dispatches on it.
    let vendor_name = zone
        .get("controller_zone_name")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|n| !n.is_empty());
    // Bound by neither the zone's station nor the controller's own zone map
    // means every run answers zone_unknown and the zone silently never
    // waters. Computed against the config the page already holds, so it
    // costs no extra request.
    let bound = zone_is_bound(
        &zone,
        &slug,
        &config_json.with_untracked(|cfg| {
            cfg.get("controllers")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
        }),
    );
    let sprinkler = zone
        .get("sprinkler_type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let precip = zone.get("precip_rate_mm_hr").and_then(|v| v.as_f64());
    // The weekly target the allocator sizes this zone's week from, and
    // whether the operator set it or it was inferred from the name. This is
    // the row that lets the list answer "which zones still run on a guess".
    let weekly_target_display = {
        let set_budget = zone.get("weekly_budget_in").and_then(|v| v.as_f64());
        let set_sessions = zone
            .get("sessions_per_week")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok());
        let (def_budget, def_sessions) = inferred_weekly_target(&species_slug);
        let budget = set_budget.unwrap_or(def_budget);
        let sessions = set_sessions.unwrap_or(def_sessions);
        let sessions_word = if sessions == 1 { "session" } else { "sessions" };
        let origin = if set_budget.is_some() && set_sessions.is_some() {
            ""
        } else {
            " (automatic, from the plants)"
        };
        format!(
            "{} a week over {sessions} {sessions_word}{origin}",
            fmt_rain_amount(budget, prefs)
        )
    };
    // The 0.8.0 knobs, on the page whose job is scanning zone config: a
    // zone pinned to a model was indistinguishable from its neighbors
    // without opening Edit, and the rain cap had no read-only surface at
    // all.
    let sched_model_display = match zone.get("scheduling_model").and_then(|v| v.as_str()) {
        Some("soil") => "Soil moisture, for this zone".to_string(),
        Some("weekly") => "Weekly amount, for this zone".to_string(),
        _ => "Like the rest of the yard".to_string(),
    };
    let rain_cap_display = match zone.get("rain_credit_cap_in").and_then(|v| v.as_f64()) {
        Some(v) => format!("{} a day", fmt_rain_amount(v, prefs)),
        None => "Automatic, from the soil and the roots".to_string(),
    };
    let subtitle = format!(
        "{} \u{00b7} {} \u{00b7} {}",
        pretty_species(&species_slug),
        pretty_soil(&soil_slug),
        fmt_area_sqft(area, prefs)
    );
    let ctrl_name = controller_name(&ctrl_id);
    let ctrl_display = if ctrl_id.is_empty() {
        "None yet".to_string()
    } else if bound {
        binding_display(&ctrl_name, &station, vendor_name.as_deref())
    } else {
        format!("{ctrl_name} \u{00b7} no station yet")
    };
    let precip_display = match precip {
        // Stored mm/hr; render in the viewer's rate unit at the display boundary.
        Some(v) => format!("{} (measured)", fmt_rain_rate_mm(v, prefs)),
        None => format!(
            "{} (usual for the type)",
            fmt_rain_rate_mm(crate::agronomy::sprinkler_precip_mm_hr(&sprinkler), prefs)
        ),
    };
    let sprinkler_display = sprinkler_label(&sprinkler).to_string();
    let species_display = pretty_species(&species_slug).to_string();
    let soil_display = pretty_soil(&soil_slug).to_string();
    let area_display = fmt_area_sqft(area, prefs);
    let probes = crate::config::soil::json_bindings(&zone);
    let included = probes.iter().filter(|p| !p.excluded_from_decisions).count();
    let soil_sensor_display = if probes.is_empty() {
        "None".to_string()
    } else {
        format!(
            "{included} of {} decide, by the {} reading",
            probes.len(),
            match zone.get("soil_aggregation").and_then(|v| v.as_str()) {
                Some("average") => "average",
                Some("minimum") => "lowest",
                _ => "middle",
            }
        )
    };
    let ctrl_id_for_badges = ctrl_id.clone();
    let slug_kv = slug.clone();
    let slug_for_edit = slug.clone();
    let row = row_style("zone", &slug);
    let slug_for_delete_label = slug.clone();
    let slug_for_edit_label = slug.clone();
    let slug_for_test = slug.clone();

    // Test-run: fire this zone's valve for 30s so the user can confirm water
    // actually comes out before trusting the overnight engine. Reuses the
    // dashboard's action endpoint (POST /api/irrigation/action).
    let testing = RwSignal::new(false);
    let test_msg = RwSignal::new(String::new());
    let on_test = move |_| {
        if testing.get() {
            return;
        }
        testing.set(true);
        test_msg.set("Starting…".to_string());
        // The action endpoint keys zones by the underscore-normalized slug
        // (what the engine/snapshot uses), while config keys are hyphenated --
        // normalize so "front-yard" dispatches as "front_yard".
        let s = slug_for_test.replace('-', "_");
        let done = Callback::new(
            move |res: Result<(), crate::components::request_error::RequestError>| {
                testing.set(false);
                match res {
                    Ok(()) => {
                        test_msg.set("Running for 30 seconds. Look at the sprinklers.".to_string())
                    }
                    Err(e) => test_msg.set(format!("It did not start: {e}")),
                }
            },
        );
        crate::components::irrigation::controls::post_action_then(
            serde_json::json!({ "kind": "run", "zone": s, "seconds": 30 }),
            done,
        );
    };

    // Open the editor via URL state; the page's seeding Effect resolves this
    // slug to its config entry and populates the draft (so back / deep-links
    // seed it too). The config key is used directly as the edit slug.
    let on_edit = move |_| {
        nav_form.run(FormState::Edit(slug_for_edit.clone()));
    };
    let name = if display.is_empty() { &slug } else { &display };
    let for_delete = (slug.clone(), name.clone());

    view! {
        <li class="settings-card-list__item" style=row>
            <SettingsCard
                icon="zones".into()
                title=display
                subtitle=subtitle
                badges=Box::new(move || view! {
                    {ctrl_id_for_badges.is_empty().then(|| view! {
                        <SettingsBadge label="No controller".into() tone=BadgeTone::Warm/>
                    })}
                    // A zone with a controller but no binding to any of its
                    // zones. Warm, not Danger: nothing is broken, the wiring
                    // is simply not finished. Danger stays reserved for
                    // auth-failed and offline.
                    {(!bound).then(|| view! {
                        <SettingsBadge label="No station".into() tone=BadgeTone::Warm/>
                    })}
                    {precip.map(|_| view! {
                        <SettingsBadge label="Measured rate".into() tone=BadgeTone::Good/>
                    })}
                }.into_any())
                details=Box::new(move || view! {
                    <SettingsKv label="Plants" value=species_display/>
                    <SettingsKv label="Soil" value=soil_display/>
                    <SettingsKv label="Area" value=area_display/>
                    <SettingsKv label="Sprinkler" value=sprinkler_display/>
                    <SettingsKv label="Sprinkler rate" value=precip_display/>
                    <SettingsKv label="Weekly target" value=weekly_target_display/>
                    <SettingsKv label="Watering method" value=sched_model_display/>
                    <SettingsKv label="Rain counted per day" value=rain_cap_display/>
                    <SettingsKv label="Controller" value=ctrl_display/>
                    <SettingsKv label="Soil probes" value=soil_sensor_display/>
                    <SettingsKv label="Stored as" value=slug_kv/>
                }.into_any())
                actions=Box::new(move || view! {
                    <Button
                        variant="secondary"
                        aria_label="Run this zone for 30 seconds to confirm water comes out".to_string()
                        disabled=Signal::derive(move || testing.get())
                        on_click=Callback::new(on_test)
                    >
                        {move || if testing.get() { "Starting…" } else { "Test run" }}
                    </Button>
                    <Button
                        variant="ghost"
                        aria_label=format!("Edit zone {slug_for_edit_label}")
                        on_click=Callback::new(on_edit)
                    >
                        "Edit"
                    </Button>
                    <Button
                        variant="ghost"
                        aria_label=format!("Delete zone {slug_for_delete_label}")
                        on_click=Callback::new(move |_| on_delete.run(for_delete.clone()))
                    >
                        "Delete"
                    </Button>
                    {move || {
                        let m = test_msg.get();
                        (!m.is_empty()).then(|| view! { <span class="zone-test-msg">{m}</span> })
                    }}
                }.into_any())
            />
        </li>
    }
}
