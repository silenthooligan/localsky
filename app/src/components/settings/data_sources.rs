// SettingsDataSources. Per-field PRIORITY + BACKUP-CHAIN editor: each headline
// reading (temperature, humidity, wind, rain, pressure, solar/UV) has an ORDERED
// chain of sources; the top source that is reporting now wins, and if it goes
// quiet the next takes over, so a reading is never lost.
//
// Reads two things:
//   * GET /api/config/field_sources -> the user-facing fields, every enabled
//     source (with its region_priority + honest nature), the saved custom chains,
//     and the deployment region label.
//   * GET /api/v1/irrigation/snapshot -> `field_sources`, the LIVE owner of
//     each field right now (so exactly one chain row reads "reporting now").
//
// Each field renders an ordered list of its candidate sources. A field with no
// saved chain shows the region-DEFAULT order ("Automatic", candidates by
// region_priority DESC); a reordered field shows its saved order ("Custom"). The
// user reorders by DRAG-AND-DROP (HTML5 drag carrying the source index) or the
// up/down arrows (keyboard a11y). On any reorder / reset the new order is written
// into `field_source_chains` and PUT back, exactly like settings/location.rs
// (GET -> splice -> PUT). The PUT handler RE-APPLIES the chain map to the live
// merge (runtime::apply_runtime_config), so it takes effect on the LIVE running
// engine on the next reading with no restart. A one-element chain is the old
// single pin; the legacy `field_source_overrides` map is folded in on load and
// cleared on save so the chain editor is the ONE home for per-field ownership.
// A whole-chain-stale field falls through to the priority merge, so a chain never
// blanks a reading.
//
// The forecast provider at the top is stored the same way, as soon as it is
// chosen, and its notice has an Undo.

use leptos::prelude::*;

use crate::components::settings_ui::SettingsLoadError;
use crate::components::ui::{
    use_toast, Button, ConfirmSheet, Disclosure, EmptyState, Fact, Icon, Panel, SkeletonRows,
};

/// One configured source the chain editor can rank for a field.
#[derive(Clone, Debug, Default)]
pub(crate) struct SourceCandidate {
    pub(crate) id: String,
    label: String,
    /// Source-tier id from the candidate API: "device" (a local physical sensor
    /// on the network), "cloud" (a cloud weather service supplying a CURRENT
    /// value for the field), or "forecast" (forecast-only for the field). Drives
    /// the tier chip + the plain-language descriptor.
    tier: String,
    /// Canonical source kind string (open_meteo / nws / ...), so the picker can
    /// look up the shared cloud-service descriptor at the point of choice.
    pub(crate) kind: String,
    /// Canonical WeatherField names this source provides.
    fields: Vec<String>,
    /// The region-default merge priority this source's kind seeds at the
    /// deployment location (higher wins). Used to sort a field's candidates into
    /// the region-DEFAULT chain order ("Automatic") before the user reorders it.
    region_priority: i32,
    /// The SOURCE-LEVEL honest data nature (a single headline value for the whole
    /// source), one of "device" / "observation" / "radar_qpe" / "nowcast" /
    /// "forecast". A FALLBACK: the badge is PER FIELD (`field_natures`), so Pirate
    /// reads "real-time" under Temperature but "model forecast" under Rain. This
    /// flat value is used only when a per-field entry is absent for the row's field.
    nature: String,
    /// The honest PER-FIELD data nature, `field_name -> nature`, one entry per field
    /// this source can own. Each nature is the same wire string as `nature`
    /// (device / observation / radar_qpe / nowcast / forecast). The chain row badges
    /// itself by looking up ITS field here (so a cloud source is badged measured-vs-
    /// model per reading), falling back to the source-level `nature` when its field
    /// is absent. Empty for an old endpoint that predates this field, in which case
    /// every row falls back to `nature` exactly as before.
    field_natures: std::collections::BTreeMap<String, String>,
}

/// One forecast-capable source the "Forecast source" picker can pin.
#[derive(Clone, Debug, Default)]
struct ForecastCandidate {
    id: String,
}

/// Everything the page renders against, loaded from /api/config/field_sources.
#[derive(Clone, Debug, Default)]
struct FieldSourcesData {
    /// (field_name, display label) in display order.
    user_fields: Vec<(String, String)>,
    sources: Vec<SourceCandidate>,
    /// field_name -> source id (the saved single pin). A pin is the special case
    /// of a one-element chain; when a field has no saved `field_source_chains`
    /// entry but has a pin here, the editor seeds its chain from the pin. Read in
    /// the hydrate build to seed the initial chains; ssr constructs but never
    /// reads it.
    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    overrides: std::collections::BTreeMap<String, String>,
    /// field_name -> ORDERED list of source ids (the saved custom chain). A field
    /// present here renders exactly this order ("Custom"); a field absent here (and
    /// absent from `overrides`) has no user chain and renders the region-default
    /// order ("Automatic"). Read in hydrate to seed the editable chains; ssr
    /// constructs but never reads it.
    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    field_source_chains: std::collections::BTreeMap<String, Vec<String>>,
    /// Enabled forecast-capable sources (the forecast-source picker options).
    forecast_candidates: Vec<ForecastCandidate>,
    /// Saved `forecast_provider` pin (a source id) or None for Auto (priority).
    /// Read in hydrate to seed the picker; ssr constructs but never reads it.
    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    forecast_provider: Option<String>,
    /// Short region label ("US" / "Europe" / "Global") for the deployment, used
    /// to tag an un-edited field "Automatic (<region> default)".
    region_label: String,
}

#[cfg(feature = "hydrate")]
const PROVIDER_UNDONE: &str = "Undone. The previous forecast provider is saved again.";

/// The Reading priority view of the Devices page, which owns the page chrome.
#[component]
pub fn SettingsDataSources() -> impl IntoView {
    // Loaded dataset (fields + candidate sources + saved chains).
    let data = RwSignal::new(FieldSourcesData::default());
    // field_name -> the currently-AUTHORED ordered chain of source ids. A field
    // ABSENT from this map has no user chain and renders the region-default order
    // ("Automatic"); a field PRESENT here (even a one-element chain) renders this
    // exact order ("Custom order"). Reordering / reset mutate this map, then PUT.
    let chains: RwSignal<std::collections::BTreeMap<String, Vec<String>>> =
        RwSignal::new(std::collections::BTreeMap::new());
    // field_name -> live owner label (from the irrigation snapshot).
    let live_owners: RwSignal<std::collections::BTreeMap<String, String>> =
        RwSignal::new(std::collections::BTreeMap::new());
    let current_weather: RwSignal<
        std::collections::BTreeMap<String, crate::weather::CurrentWeatherSample>,
    > = RwSignal::new(Default::default());
    // The currently-PICKED forecast provider id ("" = Auto/priority).
    let forecast_pick: RwSignal<String> = RwSignal::new(String::new());
    // The live forecast-source label (from the irrigation snapshot's
    // forecast.forecast_source_label), so the page shows what supplies it now.
    let live_forecast: RwSignal<String> = RwSignal::new(String::new());
    // Snapshot freshness, used to qualify the empty "no source reporting yet"
    // captions: a field with a configured source but no live owner is "warming
    // up" with the last-refresh time, vs a field with no configured source
    // ("not assigned"). `live_refresh_epoch` is the snapshot's
    // last_refresh_epoch (0 = never); `live_tz` its IANA timezone (for timefmt).
    let live_refresh_epoch: RwSignal<i64> = RwSignal::new(0);
    let live_tz: RwSignal<String> = RwSignal::new(String::new());

    let loaded = RwSignal::new(false);
    // Initial-load state: Some(err) when the field-sources GET failed. The editor
    // body is replaced by a Retry banner in that case; `load_retry` bumps to
    // re-run the load effect.
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);
    let load_retry = RwSignal::new(0u32);
    let saving = RwSignal::new(false);
    // Set when a reorder/reset arrives WHILE a save is in flight; the in-flight
    // save's loop picks it up and re-PUTs the latest order, so a rapid reorder is
    // never silently lost (the mutation already landed in `chains`).
    let dirty = RwSignal::new(false);
    // Keyboard reorder re-renders the whole chain list, dropping focus. A move via
    // the up/down buttons records "field|new_index" + WHICH arrow was pressed + a
    // bump counter here; the effect below re-focuses that same arrow button on the
    // moved row once the DOM settles, so a keyboard user can press it repeatedly to
    // walk a source through the chain (focusing the row itself made every step cost
    // two extra Tabs back to the button). The counter makes two moves to the same
    // index distinct (so the effect re-runs) and, since the effect never writes
    // this signal, there is no reactive cycle.
    let focus_row: RwSignal<(String, &'static str, u32)> = RwSignal::new((String::new(), "", 0));
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let (sel, btn, n) = focus_row.get();
        if n == 0 || sel.is_empty() {
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            // Defer past the list re-render, then restore focus to the SAME
            // up/down button on the row now at that index.
            gloo_timers::future::TimeoutFuture::new(0).await;
            if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
                use wasm_bindgen::JsCast;
                let btn_q = format!("[data-frow=\"{sel}\"] .data-source-chain__move--{btn}");
                if let Ok(Some(el)) = doc.query_selector(&btn_q) {
                    // A row moved to an end disables the pressed arrow, and a
                    // disabled button cannot take focus; fall through to the
                    // row in that case.
                    if !el.has_attribute("disabled") {
                        if let Some(h) = el.dyn_ref::<web_sys::HtmlElement>() {
                            let _ = h.focus();
                            return;
                        }
                    }
                }
                if let Ok(Some(el)) = doc.query_selector(&format!("[data-frow=\"{sel}\"]")) {
                    if let Some(h) = el.dyn_ref::<web_sys::HtmlElement>() {
                        let _ = h.focus();
                    }
                }
            }
        });
    });
    // Every choice here is stored as it is made, and the answer comes as a
    // toast: the control can be anywhere on this long view.
    let toast = use_toast();
    // What the server holds, as far as this view knows. A refused save goes
    // back to it, and Undo of the provider starts from it.
    let stored: RwSignal<Choices> = RwSignal::new(Default::default());
    // The provider an Undo asks for.
    let undo_to: RwSignal<Option<String>> = RwSignal::new(None);
    // Persistent, dismissible restart-required banner. Populated only when a
    // save returns restart_required=true (e.g. the spliced config also wired a
    // new source connection); per-field/forecast picks hot-reload and leave it
    // empty so a routine tunable save never raises it. `restart_dismissed`
    // hides it after the user acknowledges.
    let restart_reasons: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    let restart_dismissed = RwSignal::new(false);

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            let _ = load_retry.get();
            wasm_bindgen_futures::spawn_local(async move {
                match fetch_field_sources().await {
                    Ok(d) => {
                        // Seed the editable chains from what is saved: a field with a
                        // saved custom chain uses it verbatim; a field with only a
                        // single pin (the legacy override) seeds a one-element chain
                        // (a pin IS a one-item chain); a field with neither stays
                        // ABSENT so it renders the region-default "Automatic" order.
                        let mut seed: std::collections::BTreeMap<String, Vec<String>> =
                            d.field_source_chains.clone();
                        for (field, id) in &d.overrides {
                            if !id.is_empty() {
                                seed.entry(field.clone())
                                    .or_insert_with(|| vec![id.clone()]);
                            }
                        }
                        let pick = d.forecast_provider.clone().unwrap_or_default();
                        stored.set((seed.clone(), pick.clone()));
                        chains.set(seed);
                        forecast_pick.set(pick);
                        data.set(d);
                        loaded.set(true);
                        load_error.set(None);
                    }
                    Err(e) => load_error.set(Some(e)),
                }
                let live = fetch_live_owners().await;
                live_owners.set(live.owners);
                current_weather.set(live.current_weather);
                live_forecast.set(live.forecast_label);
                live_refresh_epoch.set(live.refresh_epoch);
                live_tz.set(live.tz);
            });
        });
    }

    // Sources that PROVIDE a given field (for that field's dropdown).
    let sources_for = move |field: &str| -> Vec<SourceCandidate> {
        let field = field.to_string();
        data.with(|d| {
            d.sources
                .iter()
                .filter(|s| s.fields.contains(&field))
                .cloned()
                .collect()
        })
    };

    // Persist the CURRENT authored chains + forecast pin to the live config. A
    // reorder / reset / forecast change all funnel through here (GET -> splice
    // `field_source_chains` + `forecast_provider` -> PUT), so the write path is
    // one thing. A `Copy` closure (it captures only `Copy` RwSignals), so the
    // per-row drag/arrow/reset handlers can each call it directly. Returns early
    // while a save is already in flight so a rapid re-drop never double-PUTs.
    let persist = move || {
        // A reorder/reset while a save is in flight cannot double-PUT; instead it
        // marks the state dirty and the running save's loop re-PUTs the latest
        // order, so the mutation (already applied to `chains`) is never lost.
        if saving.get_untracked() {
            dirty.set(true);
            return;
        }
        saving.set(true);
        #[cfg(feature = "hydrate")]
        {
            wasm_bindgen_futures::spawn_local(async move {
                // Coalesce loop: each pass re-reads the LATEST authored chains, so a
                // reorder that arrived during the previous PUT is included. Break
                // when a PUT completes with no new reorder pending (or on error).
                // Assigned on every loop pass before the break (the loop always
                // runs at least once), so there is no unread initializer.
                // DISPOSE SAFETY: everything past the first await can outlive
                // this component (the user can swap settings sections or leave
                // the page while a PUT is in flight, disposing these signals).
                // A bare .get() on a disposed signal panics, and wasm-release
                // is panic=abort, which would poison the whole app. Every READ
                // in this task is therefore a try_* with a clean bail; writes
                // (.set/.update) are already dispose-safe no-ops.
                let mut last: Result<Vec<String>, String>;
                let Some(mut shown) = stored.try_get_untracked() else {
                    return;
                };
                let before = shown.1.clone();
                let mut now = before.clone();
                loop {
                    dirty.set(false);
                    // Snapshot the chains; drop empty vecs so an emptied chain
                    // reverts the field to Automatic rather than persisting blank.
                    let Some(snapshot) = chains.try_get_untracked() else {
                        return;
                    };
                    let chosen: std::collections::BTreeMap<String, Vec<String>> = snapshot
                        .into_iter()
                        .filter(|(_, v)| !v.is_empty())
                        .collect();
                    // "" (Auto by priority) -> None so we clear any saved pin.
                    let Some(pick) = forecast_pick.try_get_untracked() else {
                        return;
                    };
                    let sent = (chosen, pick);
                    let answer = patch_config(&shown, &sent).await;
                    // The view may have been disposed during the PUT round trip.
                    // The answer is still told: a choice that was not stored
                    // must not be lost without a word.
                    let still_dirty = dirty.try_get_untracked().unwrap_or(false);
                    last = match answer {
                        Ok((saved, reasons)) => {
                            now.clone_from(&sent.1);
                            // A newer choice was made on top of what was sent.
                            // Without one the view takes over what somebody
                            // else changed meanwhile.
                            if !still_dirty && saved != sent {
                                chains.set(saved.0.clone());
                                forecast_pick.set(saved.1.clone());
                            }
                            shown = if still_dirty { sent } else { saved };
                            stored.set(shown.clone());
                            Ok(reasons)
                        }
                        Err(why) => Err(why),
                    };
                    if last.is_err() || !still_dirty {
                        break;
                    }
                }
                // Before the notice and the reads below: a choice made from here
                // on, Undo included, starts a save of its own.
                saving.set(false);
                let undone = undo_to.try_update(Option::take).flatten().is_some();
                match last {
                    Ok(reasons) => {
                        // Keep the toast consistent with the banner: only claim
                        // "(no restart)" when the change actually hot-reloaded.
                        // When the spliced config also touched something a boot
                        // must wire (non-empty reasons), defer to the banner
                        // below instead of contradicting it.
                        let msg = if reasons.is_empty() {
                            crate::voice::SAVED_LIVE
                        } else {
                            crate::voice::SAVED_NEEDS_RESTART
                        };
                        if undone {
                            toast.success(PROVIDER_UNDONE);
                        } else if now == before {
                            toast.success(msg);
                        } else {
                            // The notice outlives this view. It asks the view,
                            // which writes the provider like any other choice,
                            // or writes it by itself when the view is gone.
                            let undo = move || {
                                if undo_to.try_set(Some(before.clone())).is_none() {
                                    return;
                                }
                                let shown = (Default::default(), now.clone());
                                let back = (Default::default(), before.clone());
                                wasm_bindgen_futures::spawn_local(async move {
                                    match patch_config(&shown, &back).await {
                                        Ok(_) => toast.success(PROVIDER_UNDONE),
                                        Err(e) => toast.error(e),
                                    }
                                });
                            };
                            toast.undo(msg, undo);
                        }
                        // A restart is needed only when the saved config also
                        // touched something a boot must wire (rare here). Raise
                        // the dismissible banner with the server's reasons; an
                        // empty list (the tunable-only path) clears it.
                        restart_dismissed.set(false);
                        restart_reasons.set(reasons);
                        // Refresh the live-owner + forecast labels so the page
                        // reflects the new ownership as it takes effect.
                        let live = fetch_live_owners().await;
                        live_owners.set(live.owners);
                        current_weather.set(live.current_weather);
                        live_forecast.set(live.forecast_label);
                        live_refresh_epoch.set(live.refresh_epoch);
                        live_tz.set(live.tz);
                    }
                    Err(e) => {
                        // What is shown is what is stored.
                        if let Some((orders, pick)) = stored.try_get_untracked() {
                            chains.set(orders);
                            forecast_pick.set(pick);
                        }
                        if e == crate::voice::CHANGED_ELSEWHERE {
                            load_retry.update(|n| *n += 1);
                            toast.error(format!(
                                "{e} The page shows the current ones, so you can choose again."
                            ));
                        } else {
                            toast.error(e);
                        }
                    }
                }
            });
        }
        #[cfg(not(feature = "hydrate"))]
        {
            saving.set(false);
            let _ = (chains, forecast_pick, stored, toast);
        }
    };
    Effect::new(move |_| {
        if let Some(provider) = undo_to.get() {
            forecast_pick.set(provider);
            persist();
        }
    });

    // Forecast-source picker: which forecast provider drives the whole
    // forecast (daily/hourly, ET0, rain-tomorrow). Empty when no forecast
    // source is configured (rare: the default synthesizes Open-Meteo).
    let has_forecast = move || data.with(|d| !d.forecast_candidates.is_empty());
    let forecast_caption = move || {
        let live = live_forecast.get();
        if !live.is_empty() {
            return format!("Currently: {live}");
        }
        // No forecast label yet: warming up (with the last-refresh time when we
        // have one) rather than a bare "nothing here".
        let epoch = live_refresh_epoch.get();
        if epoch > 0 {
            let tz = live_tz.get();
            format!(
                "Warming up (no forecast yet, as of {})",
                crate::timefmt::format_hm(epoch, &tz)
            )
        } else {
            "Warming up (no forecast yet)".to_string()
        }
    };
    let forecast_options = move || {
        let cands = data.with(|d| d.forecast_candidates.clone());
        cands
            .into_iter()
            .map(|c| {
                let id = c.id.clone();
                let id_for_sel = c.id.clone();
                // The property, not the attribute: a refused save and Undo
                // move the choice after the user has made one.
                let sel = move || forecast_pick.get() == id_for_sel;
                let label = crate::components::sources_form::friendly_source_name(&c.id);
                view! {
                    <option value=id.clone() prop:selected=sel>{label}</option>
                }
            })
            .collect_view()
    };

    // Resolve a raw owner id / writer label to a friendly display name at this
    // The ORDERED chain of source ids to render for a field. A field PRESENT in
    // `chains` renders that saved order verbatim ("Custom"); a field ABSENT
    // renders the region-DEFAULT order ("Automatic") = its candidates sorted by
    // region_priority DESC (higher wins), stable on ties, so an un-edited field
    // shows exactly the order the merge would arbitrate by (never blank).
    // The region-DEFAULT order: every candidate for the field, region_priority
    // DESC (higher wins), stable on ties. This is what an un-edited field shows.
    let default_order = move |field: &str| -> Vec<String> {
        let mut cands = sources_for(field);
        cands.sort_by_key(|c| std::cmp::Reverse(c.region_priority));
        cands.into_iter().map(|c| c.id).collect()
    };
    // The order to RENDER for a field. CRITICAL: this ALWAYS returns EVERY
    // candidate source, so the full backup chain is visible + orderable (the bug
    // was returning only the saved chain, hiding NOAA/NWS/etc. behind the one
    // pinned source). A saved chain sets the order for the sources it names; any
    // remaining candidate is appended in region-priority order.
    let effective_order = move |field: &str| -> Vec<String> {
        let by_priority = default_order(field);
        match chains.get().get(field) {
            Some(saved) => {
                // Keep EVERY saved id, including one not in the enabled-candidate
                // set: a DISABLED source pinned in the chain must still render
                // (struck-through "off, re-enable to use"), not silently vanish.
                // Then append any remaining candidate in region-priority order.
                let mut out: Vec<String> = saved.clone();
                for id in by_priority {
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
                out
            }
            None => by_priority,
        }
    };

    // Move a chain entry from `from` to `to` and persist. Materializes the
    // region-default order into `chains` first (so a first reorder of an
    // Automatic field turns it Custom), then splices + PUTs via `persist`.
    let move_to = move |field: String, from: usize, to: usize| {
        if from == to {
            return;
        }
        let order = effective_order(&field);
        if from >= order.len() || to >= order.len() {
            return;
        }
        let mut order = order;
        let moved = order.remove(from);
        order.insert(to, moved);
        chains.update(|m| {
            m.insert(field.clone(), order);
        });
        persist();
    };

    // Reset a field to its region-default order: drop its `chains` entry so it
    // renders "Automatic" again, then persist (clears the saved chain).
    let reset_field = move |field: String| {
        chains.update(|m| {
            m.remove(&field);
        });
        persist();
    };

    // Render one field row: the reading name + Automatic/Custom tag, then its
    // ordered chain of candidate sources (drag handle, ordinal, name, nature
    // badge, live-now marker, up/down keyboard controls).
    let field_rows = move || {
        let fields = data.with(|d| d.user_fields.clone());
        if fields.is_empty() {
            return ().into_any();
        }
        fields
            .into_iter()
            .map(|(field, label)| {
                let candidates = sources_for(&field);
                let has_device = candidates.iter().any(|c| c.tier == "device");
                let has_cloud = candidates.iter().any(|c| c.tier == "cloud");
                let label_lower = label.to_lowercase();
                // Is this field on a user-authored order ("Custom") or the
                // region default ("Automatic")? A field absent from `chains` is
                // Automatic; present (even a one-item chain) is Custom.
                let field_for_tag_cls = field.clone();
                let field_for_reset_show = field.clone();
                let region = data.with(|d| d.region_label.clone());
                let field_for_tag2 = field.clone();
                // ONE predicate for "the user actually customized this field's
                // order": present in `chains` AND the effective order differs from
                // the region default (so a legacy pin that matches the top source
                // is NOT mislabeled Custom). Param-based so it stays Copy and the
                // tag TEXT, the tag CSS class, and the Reset control all agree.
                let is_custom = move |f: &str| -> bool {
                    chains.get().contains_key(f) && effective_order(f) != default_order(f)
                };
                let order_tag = move || {
                    if is_custom(&field_for_tag2) {
                        "Custom order".to_string()
                    } else if region.is_empty() {
                        "Automatic (region default)".to_string()
                    } else {
                        format!("Automatic ({region} default)")
                    }
                };
                // The live owner as its RAW writer label (the snapshot field_sources
                // value: the CONFIG ID of whichever source wrote the field, station
                // and cloud alike). chain_row matches this against each row's OWN
                // source id, so exactly the right row marks "reporting now" even for
                // a station (whose display name differs from its id) or two
                // same-kind cloud sources (whose display names collide).
                let field_for_owner = field.clone();
                let live_owner_raw = move || live_owners.get().get(&field_for_owner).cloned();
                // No local device for this field but a cloud service can cover
                // it: an inviting affordance, not a dead end.
                let cloud_invite = (!has_device && has_cloud).then(|| {
                    let lbl = label_lower.clone();
                    view! {
                        <p class="data-source-row__cloud-invite">
                            {format!(
                                "No {lbl} sensor? A cloud weather service can be your \
                                 {lbl} source, no {lbl} hardware needed. Add one under \
                                 Weather services and it joins this chain."
                            )}
                        </p>
                    }
                });
                // The ordered chain rows for this field.
                let field_for_chain = field.clone();
                let label_for_chain = label.clone();
                let chain_rows = move || {
                    let order = effective_order(&field_for_chain);
                    if order.is_empty() {
                        return view! {
                            <p class="empty-note">
                                "No source reports this reading yet. Add one under Devices \
                                 and it joins this chain."
                            </p>
                        }
                        .into_any();
                    }
                    let owner = live_owner_raw();
                    let len = order.len();
                    let rows: Vec<_> = order
                        .iter()
                        .cloned()
                        .enumerate()
                        .map(|(idx, id)| {
                            let cand = candidates.iter().find(|c| c.id == id).cloned();
                            chain_row(
                                field_for_chain.clone(),
                                label_for_chain.clone(),
                                id,
                                cand,
                                idx,
                                len,
                                owner.clone(),
                                move_to,
                                focus_row,
                            )
                        })
                        .collect();
                    view! { <ol class="data-source-chain">{rows}</ol> }.into_any()
                };
                let field_for_evidence = field.clone();
                let evidence = move || current_weather.get().get(&field_for_evidence).map(|sample| {
                    format!("{} · {}", sample.summary_at(live_refresh_epoch.get()), sample.selection_reason)
                });
                let field_for_reset = field.clone();
                view! {
                    <div class="data-source-row data-source-row--chain">
                        <div class="data-source-chain-head">
                            <div class="data-source-chain-head__title">
                                <span class="data-source-row__field">{label.clone()}</span>
                                <span
                                    class=move || if is_custom(&field_for_tag_cls) {
                                        "data-source-chain__tag data-source-chain__tag--custom"
                                    } else {
                                        "data-source-chain__tag"
                                    }
                                >
                                    {order_tag}
                                </span>
                            </div>
                            <Show when=move || is_custom(&field_for_reset_show)>
                                <crate::components::ui::Button
    variant="secondary"
    size="sm"
    on_click=Callback::new({
                                        let field = field_for_reset.clone();
                                        move |_| reset_field(field.clone())
                                    })
    class="data-source-chain__reset">
                                    "Reset to automatic"
                                </crate::components::ui::Button>
                            </Show>
                        </div>
                        {chain_rows}
                        {move || evidence().map(|text| view! { <p class="data-source-chain__caption">{text}</p> })}
                        <div class="data-source-row__explain">
                            {cloud_invite}
                        </div>
                    </div>
                }
            })
            .collect_view()
            .into_any()
    };

    view! {
        <div class="data-sources">

            <RestartBanner reasons=restart_reasons dismissed=restart_dismissed/>

            // A failed initial GET replaces the whole editor with a Retry banner:
            // an empty form here reads as data loss, and a choice made in it would PUT
            // a hollow config over the real one.
            <Show
                when=move || load_error.get().is_none()
                fallback=move || view! { <SettingsLoadError error=load_error retry=load_retry/> }
            >
            <Show when=move || loaded.get() fallback=|| view! { <SkeletonRows count=6/> }>
            <Panel title="Forecast source".to_string() help_topic="sources">
                <p class="settings-page__subtitle">
                    "The daily and hourly outlook, tomorrow's rain and the evapotranspiration "
                    "estimate that sizes watering come from here."
                </p>
                <Show
                    when=move || has_forecast()
                    fallback=move || view! {
                        <EmptyState
                            title="No forecast source yet"
                            body="Open-Meteo is free and needs no key. It is one of the weather services."
                            cta_label="Choose a weather service"
                            cta_href="/settings?section=devices&view=services"
                        />
                    }
                >
                    <div class="data-source-row">
                        <div class="data-source-row__label">
                            // A real <label for=..> so the select has an accessible
                            // name (a screen reader otherwise announces only the
                            // picked option). Only one instance of this editor
                            // mounts at a time, so the fixed id cannot collide.
                            <label class="data-source-row__field" for="ls-forecast-provider">
                                "Forecast provider"
                            </label>
                            <span class="data-source-row__owner">{forecast_caption}</span>
                        </div>
                        <select
                            id="ls-forecast-provider"
                            class="ui-input data-source-row__picker"
                            on:change=move |ev| {
                                forecast_pick.set(event_target_value(&ev));
                                persist();
                            }
                        >
                            <option
                                value=""
                                prop:selected=move || forecast_pick.get().is_empty()
                            >
                                "Auto (follow the chain)"
                            </option>
                            {forecast_options}
                        </select>
                    </div>
                </Show>
            </Panel>

            <Panel title="Current readings".to_string() help_topic="sources">
                <p class="settings-page__subtitle">
                    "For each reading, the top source that is reporting wins; if it goes quiet "
                    "the next takes over. Drag a source, or use its arrows, to change the order."
                </p>
                // The full per-field chains ALWAYS render, even with no local
                // station: a cloud-only config is exactly where the order matters
                // most (which service backs up which). A field with no configured
                // source says so where its chain would be, rather than
                // suppressing the whole section.
                <div class="data-source-list">{field_rows}</div>
                // Soil is governed on a DIFFERENT axis (per zone, not a per-reading
                // chain), so it is out of scope here: cross-link to where it lives.
                <p class="data-source-chain__soil-note">
                    "Soil moisture is bound per zone in the "
                    <a href="/settings/zones" class="data-source-chain__soil-link">
                        "zone editor"
                    </a>
                    ", not as a per-reading chain here."
                </p>
            </Panel>

            // Advanced disclosure: the raw mechanics behind the friendly pickers
            // above (the per-field override map + the forecast-provider pin, both
            // as source ids, and a note that per-source priority lives on each
            // source's editor). Demoted out of the main flow so a customer never
            // has to read a priority number or an override map to use this page;
            // the per-field cloud override stays first-class above. Read-only,
            // for the curious + for support.
            <Disclosure label="Advanced: the raw chain" meta="read-only">
                    <p class="settings-page__subtitle">
                        "The region default order (\"Automatic\") comes from each source's "
                        "per-region priority. The chains below are the explicit custom "
                        "orders this page writes; a field not listed follows the default."
                    </p>
                    <dl class="facts">
                        <Fact label="field_source_chains" value=Signal::derive(move || {
                            let m = chains.get();
                            let pairs: Vec<String> = m
                                .iter()
                                .filter(|(_, v)| !v.is_empty())
                                .map(|(k, v)| format!("{k} = [{}]", v.join(", ")))
                                .collect();
                            if pairs.is_empty() {
                                "(none, every field follows the region default)".to_string()
                            } else {
                                pairs.join("; ")
                            }
                        })/>
                        <Fact label="forecast_provider" value=Signal::derive(move || {
                            let f = forecast_pick.get();
                            if f.is_empty() {
                                "(auto, follow the chain)".to_string()
                            } else {
                                f
                            }
                        })/>
                    </dl>
            </Disclosure>
            </Show>
            </Show>
        </div>
    }
}

/// Humanize a raw source id/label for display when no friendly mapping exists:
/// underscores + hyphens to spaces, each word title-cased ("backyard_ow" ->
/// "Backyard Ow"). NEVER returns the raw slug, so an unmapped custom id never
/// leaks into a caption or chain row.
fn humanize_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (i, word) in raw
        .split(['_', '-', ' '])
        .filter(|w| !w.is_empty())
        .enumerate()
    {
        if i > 0 {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(&chars.as_str().to_lowercase());
        }
    }
    if out.is_empty() {
        raw.to_string()
    } else {
        out
    }
}

/// The measured-vs-model nature badge for a chain row, from the candidate's
/// `nature`: device / observation / radar_qpe are MEASURED (real readings),
/// forecast is a MODEL, nowcast is a real-time analysis. Colored + labeled so the
/// honest distinction reads at the point of ordering.
fn nature_badge(nature: &str) -> impl IntoView {
    let (cls, text) = match nature {
        "device" => ("data-source-chain__nature--measured", "Your device"),
        "observation" => ("data-source-chain__nature--measured", "Measured"),
        "radar_qpe" => ("data-source-chain__nature--measured", "Measured by radar"),
        "nowcast" => ("data-source-chain__nature--nowcast", "Nowcast"),
        "forecast" => ("data-source-chain__nature--model", "Forecast"),
        _ => ("data-source-chain__nature--measured", "Measured"),
    };
    view! {
        <span class=format!("data-source-chain__nature {cls}")>{text}</span>
    }
}

/// Does THIS chain row's source own its field in the live merge right now?
///
/// The snapshot's `field_sources` value is the merge's raw WRITER LABEL, and the
/// merge stamps every source's CONFIG ID as that label (`runtime::writer_label`
/// returns `entry.id`) -- a LAN station no differently from a cloud service. So a
/// row matches on its own id and on nothing else: two same-kind cloud rows (whose
/// display names collide) and a station (whose display name, "Tempest UDP (LAN)",
/// is not its id) each resolve to exactly one "reporting now" row.
///
/// This page used to special-case the `tempest_udp` / `tempest_ws` kinds to a
/// hardcoded "Tempest" vendor literal, left from when the UDP path wrote a
/// constant instead of its id. That constant is gone, so the literal could never
/// equal the owner: the live station row read "standby" (or "backstop") on the
/// one page an owner opens to ask which source their temperature comes from.
/// There is no kind arm here now, so the two cannot drift apart again.
///
/// `None` for `cand` is a DISABLED or removed source (the row renders "off"): it
/// owns nothing, and must not fall into matching a `None` owner.
pub(crate) fn row_owns_live(cand: Option<&SourceCandidate>, owner: Option<&str>) -> bool {
    cand.is_some_and(|c| owner == Some(c.id.as_str()))
}

/// Render ONE ordered-chain row: drag handle, ordinal, friendly source name,
/// nature badge, live-now marker, and up/down keyboard controls. `cand` is `None`
/// when the id names a source that is DISABLED or removed (the endpoint only lists
/// enabled sources): the row renders STRUCK-THROUGH "off, re-enable to use" rather
/// than silently dropping it, with an extra warning when it is the chain PRIMARY.
/// `owner` is the live owner's RAW writer label (the config id of whichever source
/// wrote the field), matched against each row's own source id so exactly one row
/// reads "reporting now" (a station and same-kind clouds all resolve correctly).
/// `move_to(field, from, to)` reorders + persists; the drag/drop + arrow handlers
/// all call it. `focus_row` re-focuses the pressed arrow button on a
/// keyboard-moved row after the re-render (row key, "up"/"down", bump counter).
#[allow(clippy::too_many_arguments)]
fn chain_row<F>(
    field: String,
    label: String,
    id: String,
    cand: Option<SourceCandidate>,
    idx: usize,
    len: usize,
    owner: Option<String>,
    move_to: F,
    focus_row: RwSignal<(String, &'static str, u32)>,
) -> impl IntoView
where
    F: Fn(String, usize, usize) + Copy + Send + Sync + 'static,
{
    let ordinal = idx + 1;
    let is_first = idx == 0;
    let is_last = idx + 1 == len;

    // Friendly name + nature + whether the source is currently enabled/present.
    let (name, nature, present, descriptor) = match &cand {
        Some(c) => {
            let name = if c.tier == "cloud" {
                crate::components::sources_form::cloud_service_name(&c.kind).to_string()
            } else {
                // A device / station: prefer the friendly kind name, fall back to
                // a humanized id so a custom id never leaks raw.
                let friendly = crate::components::sources_form::friendly_source_name(&c.kind);
                if friendly == c.kind || friendly.is_empty() {
                    humanize_id(&c.label)
                } else {
                    friendly
                }
            };
            let desc =
                crate::components::sources_form::candidate_descriptor(&c.tier, &c.kind, &label);
            // PER-FIELD nature (deferred #10): badge THIS row by the nature for the
            // field it renders, so Pirate under Rain reads "model forecast" while
            // Pirate under Temperature reads "real-time". Fall back to the source-
            // level headline `nature` when no per-field entry exists (an old
            // endpoint, or a field the source has no specific nature for).
            let field_nature = c
                .field_natures
                .get(&field)
                .cloned()
                .unwrap_or_else(|| c.nature.clone());
            (name, field_nature, true, desc)
        }
        // Disabled / removed: humanize the saved id so it still reads as a name.
        None => (
            humanize_id(&id),
            String::new(),
            false,
            "This source is turned off. Re-enable it under Devices to use it.".to_string(),
        ),
    };

    // The live-now marker: the row whose WRITER LABEL matches the live owner is
    // "reporting now". Match by label (not display name), and the label is the
    // source's config id for every kind (see `row_owns_live`), so a station row
    // (display name "Tempest UDP (LAN)") and two same-kind cloud rows (colliding
    // display names) all resolve correctly. A disabled row is "off"; the terminal
    // link of a multi-link chain is the "backstop"; everything else is "standby".
    let is_owner = row_owns_live(cand.as_ref(), owner.as_deref());
    let (marker_cls, marker_text) = if !present {
        ("data-source-chain__live--off", "Off")
    } else if is_owner {
        ("data-source-chain__live--now", "Reporting now")
    } else if is_last && len > 1 {
        ("data-source-chain__live--standby", "Backstop")
    } else {
        ("data-source-chain__live--standby", "Standby")
    };

    // Row classes: struck-through when off; owner-highlighted when reporting.
    let mut row_cls = String::from("data-source-chain__row");
    if !present {
        row_cls.push_str(" data-source-chain__row--off");
    }
    if is_owner {
        row_cls.push_str(" data-source-chain__row--owner");
    }

    // Handlers: drag carries the source index; drop reorders to this row's index.
    let field_ds = field.clone();
    let field_drop = field.clone();
    let field_up = field.clone();
    let field_down = field.clone();

    // A primary (index 0) that is OFF is the loudest problem: the reading it is
    // supposed to lead has silently fallen to the next link.
    let primary_off = (!present && is_first).then(|| {
        view! {
            <span class="data-source-chain__warn">
                "Primary is off, this reading is falling through to the next source"
            </span>
        }
    });

    view! {
        <li
            class=row_cls
            tabindex="-1"
            data-frow=format!("{field}\u{7c}{idx}")
            draggable="true"
            on:dragstart=move |ev| {
                let _ = &field_ds;
                #[cfg(feature = "hydrate")]
                {
                    if let Some(dt) = ev.data_transfer() {
                        let _ = dt.set_data("text/plain", &idx.to_string());
                        dt.set_effect_allowed("move");
                    }
                }
                #[cfg(not(feature = "hydrate"))]
                let _ = &ev;
            }
            on:dragover=move |ev| {
                // Required so the row is a valid drop target.
                ev.prevent_default();
            }
            on:drop=move |ev| {
                ev.prevent_default();
                let _ = &field_drop;
                #[cfg(feature = "hydrate")]
                {
                    if let Some(dt) = ev.data_transfer() {
                        if let Ok(from_s) = dt.get_data("text/plain") {
                            if let Ok(from) = from_s.parse::<usize>() {
                                // Drop-on-row means "take that row's index".
                                // move_to removes the dragged row FIRST, so with
                                // to = idx a downward drag lands directly after
                                // the dragged-over row (the target shifts up to
                                // idx-1 after the remove) and an upward drag
                                // lands directly before it. Crucially the common
                                // one-step-down drop is a SWAP now, not the old
                                // to = idx-1 == from silent no-op ("lands before
                                // the target" made moving down one slot require
                                // dropping on the row TWO below). Dropping a row
                                // on itself is from == to, which move_to ignores.
                                let to = idx;
                                move_to(field_drop.clone(), from, to);
                            }
                        }
                    }
                }
            }
        >
            <span class="data-source-chain__handle" aria-hidden="true" title="Drag to reorder">
                "\u{283f}"
            </span>
            <span class="data-source-chain__ordinal">{ordinal}</span>
            <span class="data-source-chain__name" title=descriptor>{name.clone()}</span>
            {(!nature.is_empty()).then(|| nature_badge(&nature))}
            <span class=format!("data-source-chain__live {marker_cls}")>{marker_text}</span>
            {(!present).then(|| view! {
                <span class="data-source-chain__off-note">"Turn it on to use it"</span>
            })}
            {primary_off}
            <span class="data-source-chain__moves">
                // The aria-labels carry "position N of M": after a move, focus
                // returns to this button on the re-rendered row, so the fresh
                // label doubles as the screen-reader confirmation of the new
                // order. The direction class is the focus-restore hook the effect above
                // queries; it carries no styling.
                <crate::components::ui::Button variant="secondary" size="sm"

                    class="data-source-chain__move data-source-chain__move--up"
                    aria_label=format!("Move {name} up, position {ordinal} of {len}")
                    disabled=is_first
                    on_click=Callback::new(move |_| {
                        if !is_first {
                            move_to(field_up.clone(), idx, idx - 1);
                            // Re-focus this same arrow on the row at its new
                            // index after the re-render.
                            focus_row.update(|(s, b, n)| {
                                *s = format!("{}\u{7c}{}", field_up, idx - 1);
                                *b = "up";
                                *n += 1;
                            });
                        }
                    })>
                    "\u{25b2}"
                </crate::components::ui::Button>
                <crate::components::ui::Button variant="secondary" size="sm"

                    class="data-source-chain__move data-source-chain__move--down"
                    aria_label=format!("Move {name} down, position {ordinal} of {len}")
                    disabled=is_last
                    on_click=Callback::new(move |_| {
                        if !is_last {
                            move_to(field_down.clone(), idx, idx + 1);
                            // Re-focus this same arrow on the row at its new
                            // index after the re-render.
                            focus_row.update(|(s, b, n)| {
                                *s = format!("{}\u{7c}{}", field_down, idx + 1);
                                *b = "down";
                                *n += 1;
                            });
                        }
                    })>
                    "\u{25bc}"
                </crate::components::ui::Button>
            </span>
        </li>
    }
}

/// Persistent, dismissible "Restart required to apply" banner. Shown after a
/// config save whose response carried restart_required=true; the `reasons` list
/// is the server's restart_reasons (each a human-readable line). Tunable changes
/// hot-reload and report restart_required=false, so callers pass an empty
/// `reasons` for those and the banner stays hidden.
///
/// Built entirely on shared primitives so it tracks the design system on every
/// page that mounts it: the `.health-banner` classes (the warn-tinted banner
/// surface used across the app) and the Button component for Dismiss. No inline
/// styles.
///
/// Cross-component contract: any settings page that PUTs config can render this
/// by owning a `reasons: RwSignal<Vec<String>>` (empty = hidden) plus a
/// `dismissed: RwSignal<bool>` (reset to false on each save so a fresh
/// restart-required save re-shows it).
/// POST the in-app restart. Ok(()) = accepted (the server is going down);
/// Err((status, body)) for the 409 watering guard and real failures.
#[cfg(feature = "hydrate")]
async fn post_restart(force: bool) -> Result<(), (u16, String)> {
    use gloo_net::http::Request;
    let resp = Request::post("/api/system/restart")
        .json(&serde_json::json!({ "force": force }))
        .map_err(|e| (0u16, e.to_string()))?
        .send()
        .await
        .map_err(|e| (0u16, e.to_string()))?;
    if resp.ok() {
        Ok(())
    } else {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        Err((status, body))
    }
}

/// The start that answers now, or `None` while nothing does. LocalSky names
/// each start in `/api/v1/info`.
#[cfg(feature = "hydrate")]
async fn current_start() -> Option<i64> {
    let answer = gloo_net::http::Request::get("/api/v1/info")
        .send()
        .await
        .ok()?;
    if !answer.ok() {
        return None;
    }
    let info: serde_json::Value = answer.json().await.ok()?;
    info.get("started_ms")?.as_i64()
}

/// Where a restart asked for on this page stands.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    No,
    Away,
    /// Away for longer than a restart takes.
    Late,
}

/// Restart LocalSky and wait for the new start. That takes about a second, so
/// the page does not wait to see it go: it asks which start answers, and goes
/// on with the first one that is not the start from before.
#[cfg(feature = "hydrate")]
pub async fn restart(force: bool, state: RwSignal<Restart>) -> Result<(), (u16, String)> {
    let Some(before) = current_start().await else {
        return Err((0, "LocalSky does not answer".into()));
    };
    post_restart(force).await?;
    let _ = state.try_set(Restart::Away);
    for asked in 1u32.. {
        gloo_timers::future::TimeoutFuture::new(300).await;
        if current_start().await.is_some_and(|start| start != before) {
            break;
        }
        // About a minute.
        if asked == 200 {
            let _ = state.try_set(Restart::Late);
        }
    }
    Ok(())
}

#[cfg(feature = "hydrate")]
async fn restart_and_reload(force: bool, state: RwSignal<Restart>) -> Result<(), (u16, String)> {
    restart(force, state).await?;
    if let Some(win) = web_sys::window() {
        let location = win.location();
        let path = location.pathname().unwrap_or_default();
        // The wizard is over with what it saved; loaded again, its last step
        // would ask how to begin a new one.
        let _ = if path.ends_with("/setup/review") {
            location.replace(&crate::base::url("/"))
        } else {
            location.reload()
        };
    }
    Ok(())
}

/// Over the whole page while LocalSky is away.
#[component]
pub fn RestartOverlay(title: &'static str, #[prop(into)] state: Signal<Restart>) -> impl IntoView {
    view! {
        <Show when=move || state.get() != Restart::No>
            <div class="restart-overlay" role="alert" aria-busy="true">
                <div class="restart-overlay__card">
                    <strong>{title}</strong>
                    <span>{move || if state.get() == Restart::Late {
                        "LocalSky is not back yet. Check that it is running. This page goes on by itself."
                    } else {
                        "This page goes on by itself."
                    }}</span>
                </div>
            </div>
        </Show>
    }
}

/// App-level pending state suppresses duplicate notices on individual pages.
#[derive(Clone, Copy)]
pub struct RuntimeRestartPending(pub Signal<bool>);

#[component]
pub fn RuntimeRestartBanner(snap: ReadSignal<crate::model::IrrigationSnapshot>) -> impl IntoView {
    let reasons = RwSignal::new(Vec::<String>::new());
    let dismissed = RwSignal::new(false);
    Effect::new(move |_| {
        let next = snap.with(|state| state.restart_reasons.clone());
        if reasons.get_untracked() != next {
            reasons.set(next);
            dismissed.set(false);
        }
    });
    view! {
        <RestartBanner reasons dismissed persistent=true/>
        <ChangesWaitingBanner snap/>
    }
}

/// Saved settings that LocalSky puts to use by itself, and what they wait for.
/// There is nothing to press.
#[component]
fn ChangesWaitingBanner(snap: ReadSignal<crate::model::IrrigationSnapshot>) -> impl IntoView {
    let waiting = Memo::new(move |_| snap.with(|state| state.changes_waiting.clone()));
    view! {
        <Show when=move || !waiting.get().is_empty()>
            <div class="health-banner" role="status">
                <span class="health-banner__icon" aria-hidden="true">
                    <Icon name="clock" size=16/>
                </span>
                <div class="health-banner__text">
                    <strong>"Settings saved, and not in use yet."</strong>
                    {move || waiting.get()
                        .into_iter()
                        .map(|text| view! { <div>{text}</div> })
                        .collect_view()}
                </div>
            </div>
        </Show>
    }
}

#[component]
pub fn RestartBanner(
    /// The server's restart_reasons. Empty keeps the banner hidden.
    reasons: RwSignal<Vec<String>>,
    /// Set true when the user dismisses; keeps the banner hidden until the next
    /// restart-required save resets it.
    dismissed: RwSignal<bool>,
    /// The app's runtime hold survives route changes and cannot be dismissed.
    #[prop(default = false)]
    persistent: bool,
) -> impl IntoView {
    let runtime_pending = use_context::<RuntimeRestartPending>();
    let show = move || {
        !reasons.get().is_empty()
            && (persistent || !dismissed.get())
            && (persistent || !runtime_pending.is_some_and(|pending| pending.0.get()))
    };
    // Restart lifecycle: idle -> confirm/POST -> overlay until the new start
    // answers -> hard reload. Error text renders inline in the banner.
    let restarting = RwSignal::new(Restart::No);
    let restart_err: RwSignal<String> = RwSignal::new(String::new());
    // Both confirmations are the shared two-step ConfirmSheet now (they used
    // to be native confirm()s): the restart itself, and -- when the server
    // answers 409 because a zone is watering -- the force override. The 409
    // detail names the zones, so it is held in a signal the second sheet's
    // body reads.
    let restart_open = RwSignal::new(false);
    let force_open = RwSignal::new(false);
    let force_detail: RwSignal<String> = RwSignal::new(String::new());
    let on_restart = Callback::new(move |_: leptos::ev::MouseEvent| restart_open.set(true));

    // Confirmed restart: POST, then either ride the reload out or, on the
    // watering guard, stage the force override behind the second sheet.
    #[allow(unused_variables)]
    let do_restart = Callback::new(move |()| {
        #[cfg(feature = "hydrate")]
        {
            restart_err.set(String::new());
            leptos::task::spawn_local(async move {
                match restart_and_reload(false, restarting).await {
                    Ok(()) => {}
                    Err((409, body)) => {
                        // Watering in progress: name the zones, offer force.
                        let detail = serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| {
                                v.get("detail").and_then(|d| d.as_str()).map(String::from)
                            })
                            .unwrap_or_else(|| "a zone is currently watering".into());
                        force_detail.set(detail);
                        force_open.set(true);
                    }
                    Err((s, b)) => restart_err.set(format!("Restart failed (HTTP {s}): {b}")),
                }
            });
        }
    });

    // Confirmed force: the same POST with force=true.
    #[allow(unused_variables)]
    let do_force_restart = Callback::new(move |()| {
        #[cfg(feature = "hydrate")]
        {
            restart_err.set(String::new());
            leptos::task::spawn_local(async move {
                if let Err((s, b)) = restart_and_reload(true, restarting).await {
                    restart_err.set(format!("Restart failed (HTTP {s}): {b}"));
                }
            });
        }
    });
    view! {
        <Show when=show>
            // Sticky so a save made from the bottom of a long form still
            // shows the notice; it previously sat at the top of the page
            // and a bottom-of-form save looked like it silently did not
            // take (issue #8 follow-up).
            <div class="health-banner health-banner--sticky" role="status">
                <span class="health-banner__icon" aria-hidden="true">
                    <Icon name="alert-triangle" size=16/>
                </span>
                <div class="health-banner__text">
                    <strong>"Restart required to apply."</strong>
                    " Settings saved. Restart LocalSky to use them."
                    // One line per server reason; plain divs keep the banner
                    // tight (no default list margins to fight).
                    {move || reasons.get()
                        .into_iter()
                        .map(|r| view! { <div>{r}</div> })
                        .collect_view()}
                    {move || {
                        let e = restart_err.get();
                        (!e.is_empty())
                            .then(|| view! { <div class="health-banner__error">{e}</div> })
                    }}
                </div>
                <Button
                    variant="primary"
                    size="sm"
                    aria_label="Restart LocalSky now"
                    on_click=on_restart
                >
                    "Restart now"
                </Button>
                {(!persistent).then(|| view! { <Button
                    variant="ghost"
                    size="sm"
                    aria_label="Dismiss restart-required notice"
                    on_click=Callback::new(move |_| dismissed.set(true))
                >
                    "Dismiss"
                </Button> })}
            </div>
        </Show>
        // Cleared by the reload when LocalSky answers again.
        <RestartOverlay title="Restarting LocalSky\u{2026}" state=restarting/>
        // Always mounted (each sheet hides itself), so the banner's Show and
        // the overlay never take a live confirmation down with them.
        <ConfirmSheet
            visible=restart_open
            title="Restart LocalSky now?"
            body=Signal::derive(|| "It takes a few seconds.".to_string())
            confirm_label=Signal::derive(|| "Restart now".to_string())
            on_confirm=do_restart
        />
        // The 409 override. Not danger styling: this is a confirm-to-allow
        // past the watering guard, and the backstop still closes the valves.
        <ConfirmSheet
            visible=force_open
            title="Restart anyway?"
            body=Signal::derive(move || {
                let raw = force_detail.get();
                let detail = raw.trim().trim_end_matches('.').trim_end();
                let consequence = "The shut-off backstop closes valves and boot \
                                   reconciliation double-checks them.";
                if detail.is_empty() {
                    consequence.to_string()
                } else {
                    format!("{detail}. {consequence}")
                }
            })
            confirm_label=Signal::derive(|| "Restart anyway".to_string())
            on_confirm=do_force_restart
        />
    }
}

#[cfg(feature = "hydrate")]
async fn fetch_field_sources() -> Result<FieldSourcesData, String> {
    use gloo_net::http::Request;
    let resp = Request::get("/api/config/field_sources")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.ok() {
        let body = resp.text().await.unwrap_or_default();
        return Err(crate::components::settings_ui::load_error_message(
            resp.status(),
            &body,
        ));
    }
    let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    let user_fields = v
        .get("user_fields")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|pair| {
                    let p = pair.as_array()?;
                    Some((
                        p.first()?.as_str()?.to_string(),
                        p.get(1)?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let sources = v
        .get("sources")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .map(|s| SourceCandidate {
                    id: s
                        .get("id")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    label: s
                        .get("label")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    tier: s
                        .get("tier")
                        .and_then(|x| x.as_str())
                        .unwrap_or("cloud")
                        .to_string(),
                    kind: s
                        .get("kind")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    fields: s
                        .get("fields")
                        .and_then(|x| x.as_array())
                        .map(|fa| {
                            fa.iter()
                                .filter_map(|f| f.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default(),
                    region_priority: s
                        .get("region_priority")
                        .and_then(|x| x.as_i64())
                        .unwrap_or(0) as i32,
                    nature: s
                        .get("nature")
                        .and_then(|x| x.as_str())
                        .unwrap_or("device")
                        .to_string(),
                    // Per-field natures: an array of [field, nature] two-tuples ->
                    // field_name -> nature. Absent on an old endpoint, in which case
                    // the map is empty and every row falls back to `nature`.
                    field_natures: s
                        .get("field_natures")
                        .and_then(|x| x.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|pair| {
                                    let p = pair.as_array()?;
                                    Some((
                                        p.first()?.as_str()?.to_string(),
                                        p.get(1)?.as_str()?.to_string(),
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    let overrides = v
        .get("overrides")
        .and_then(|o| o.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, val)| Some((k.clone(), val.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let field_source_chains = v
        .get("field_source_chains")
        .and_then(|o| o.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, val)| {
                    let ids: Vec<String> = val
                        .as_array()?
                        .iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect();
                    Some((k.clone(), ids))
                })
                .collect()
        })
        .unwrap_or_default();
    let region_label = v
        .get("region_label")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let forecast_candidates = v
        .get("forecast_candidates")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .map(|s| ForecastCandidate {
                    id: s
                        .get("id")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    let forecast_provider = v
        .get("forecast_provider")
        .and_then(|x| x.as_str())
        .map(str::to_string);
    Ok(FieldSourcesData {
        user_fields,
        sources,
        overrides,
        field_source_chains,
        forecast_candidates,
        forecast_provider,
        region_label,
    })
}

/// Live-ownership read off the irrigation snapshot, plus the freshness context
/// the empty captions need to tell "warming up" from "not assigned".
#[cfg(feature = "hydrate")]
#[derive(Default)]
struct LiveOwners {
    /// field_name -> the source label currently driving that reading.
    owners: std::collections::BTreeMap<String, String>,
    current_weather: std::collections::BTreeMap<String, crate::weather::CurrentWeatherSample>,
    /// Live forecast-source label (forecast.forecast_source_label).
    forecast_label: String,
    /// UTC epoch of the most recent successful poll (last_refresh_epoch); 0 if
    /// LocalSky has never refreshed (cold start), which reads as "warming up".
    refresh_epoch: i64,
    /// Deployment IANA timezone, for formatting refresh_epoch via timefmt.
    tz: String,
}

/// Read the live per-field owner labels off the irrigation snapshot's
/// `field_sources` map, the live forecast-source label off
/// `forecast.forecast_source_label`, and the snapshot's freshness
/// (last_refresh_epoch + timezone). Best-effort: defaults on any failure just
/// mean the page shows "Warming up" rather than erroring.
#[cfg(feature = "hydrate")]
async fn fetch_live_owners() -> LiveOwners {
    use gloo_net::http::Request;
    let Ok(resp) = Request::get("/api/v1/irrigation/snapshot").send().await else {
        return Default::default();
    };
    let Ok(v) = resp.json::<serde_json::Value>().await else {
        return Default::default();
    };
    let owners = v
        .get("field_sources")
        .and_then(|o| o.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, val)| Some((k.clone(), val.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let forecast_label = v
        .get("forecast")
        .and_then(|f| f.get("forecast_source_label"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let refresh_epoch = v
        .get("last_refresh_epoch")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let tz = v
        .get("timezone")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    LiveOwners {
        current_weather: v
            .get("current_weather")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default(),
        owners,
        forecast_label,
        refresh_epoch,
        tz,
    }
}

/// The field -> ORDERED source-id list, and the forecast pin. A field without
/// a list follows the region default; an empty pin is Auto.
type Choices = (std::collections::BTreeMap<String, Vec<String>>, String);

/// The choices as the settings hold them, seeded like the view: a legacy single
/// pin is a list of one.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn choices_of(cfg: &serde_json::Value) -> Choices {
    let read = |key: &str| cfg.get(key).cloned().unwrap_or_default();
    let mut chains: std::collections::BTreeMap<String, Vec<String>> =
        serde_json::from_value(read("field_source_chains")).unwrap_or_default();
    let pins: std::collections::BTreeMap<String, String> =
        serde_json::from_value(read("field_source_overrides")).unwrap_or_default();
    for (field, id) in pins {
        chains.entry(field).or_insert_with(|| vec![id]);
    }
    chains.retain(|_, ids| ids.iter().any(|id| !id.is_empty()));
    let pick = read("forecast_provider");
    (chains, pick.as_str().unwrap_or_default().to_string())
}

/// Make the step from `shown`, what the view was drawn from, to `chosen` in the
/// live config: into `field_source_chains` and `forecast_provider`, field by
/// field, so a choice somebody else made meanwhile stays. The same field chosen
/// in two ways is refused. The answer is what is stored now.
///
/// The legacy single-pin map `field_source_overrides` is CLEARED here: the chain
/// editor now fully owns per-field ownership (a pin is just a one-element chain,
/// and the editor already seeds its chains from any saved pin on load), so writing
/// chains and clearing the old pins keeps ONE representation and avoids a stale
/// pin silently overriding a newly-cleared chain.
///
/// Returns the restart_reasons the PUT response carried (empty when the change
/// hot-reloaded). Per-field chains + forecast pins re-apply to the live engine
/// with no restart, so this is normally empty; it is non-empty only when the
/// spliced config also touched something a boot must wire (e.g. a new source
/// connection), in which case the caller raises the restart-required banner.
#[cfg(feature = "hydrate")]
async fn patch_config(shown: &Choices, chosen: &Choices) -> Result<(Choices, Vec<String>), String> {
    use crate::components::config_client::change;
    let (stored, outcome) = change(|cfg| choose(cfg, shown, chosen)).await?;
    // restart_required + restart_reasons: a tunable change (the common case
    // here) hot-reloads and reports restart_required=false; only a change a
    // boot must wire flags it. The shared client reads them off the PUT body
    // (a missing/old field reads as "no restart", the safe default).
    Ok((choices_of(&stored), outcome.restart_reasons))
}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn choose(cfg: &mut serde_json::Value, shown: &Choices, chosen: &Choices) -> Result<(), String> {
    let doc = |(chains, pick): &Choices| serde_json::json!({ "chains": chains, "pick": pick });
    let now = doc(&choices_of(cfg));
    let mut merged =
        crate::components::config_client::rebased(&doc(shown), &doc(chosen), &now, false)
            .ok_or(crate::voice::CHANGED_ELSEWHERE)?;
    cfg["field_source_chains"] = merged["chains"].take();
    // The chain editor is the single home for per-field ownership now, so
    // clear the legacy single-pin map (its saved pins were already folded
    // into the chains as one-element ones).
    cfg["field_source_overrides"] = serde_json::json!({});
    // Auto by priority is null; an id pins that provider.
    let pick = merged["pick"].take();
    cfg["forecast_provider"] = if pick == "" { Default::default() } else { pick };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chain-row candidate carrying only the two fields the live-owner match
    /// reads, so a test states the case and nothing else.
    fn cand(id: &str, kind: &str) -> SourceCandidate {
        SourceCandidate {
            id: id.to_string(),
            kind: kind.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn a_live_tempest_station_row_is_the_owner_by_its_config_id() {
        // The regression this page carried: it resolved the tempest_udp /
        // tempest_ws kinds to a hardcoded "Tempest" writer label while the merge
        // stamps the source's CONFIG ID, so the station row could never equal the
        // snapshot owner and rendered "standby" (or "backstop", last in a chain)
        // while it was in fact the source answering the reading.
        let station = cand("tempest_lan", "tempest_udp");
        assert!(
            row_owns_live(Some(&station), Some("tempest_lan")),
            "a Tempest UDP row whose config id is the live owner is reporting now"
        );
        let cloud_station = cand("tempest_cloud", "tempest_ws");
        assert!(
            row_owns_live(Some(&cloud_station), Some("tempest_cloud")),
            "the Tempest WebSocket kind resolves by config id too"
        );
    }

    #[test]
    fn the_tempest_vendor_literal_is_not_an_owner() {
        // The dead constant must not come back as a match: "Tempest" is a vendor
        // name, never a writer label, so it owns nothing on this page.
        let station = cand("tempest_lan", "tempest_udp");
        assert!(!row_owns_live(Some(&station), Some("Tempest")));
    }

    #[test]
    fn a_cloud_row_matches_only_its_own_id() {
        // Unchanged behavior, pinned so the station path and the cloud path stay
        // one rule: two same-kind cloud rows have colliding display names and are
        // told apart by id alone.
        let primary = cand("open_meteo", "open_meteo");
        let second = cand("open_meteo_backup", "open_meteo");
        assert!(row_owns_live(Some(&primary), Some("open_meteo")));
        assert!(!row_owns_live(Some(&second), Some("open_meteo")));
    }

    #[test]
    fn an_off_row_owns_nothing_and_a_missing_owner_owns_nothing() {
        // A disabled or removed source renders "off" and must never claim the live
        // marker. In particular an absent owner must not match an absent candidate.
        assert!(!row_owns_live(None, Some("tempest_lan")));
        assert!(!row_owns_live(None, None));
        let station = cand("tempest_lan", "tempest_udp");
        assert!(!row_owns_live(Some(&station), None));
    }
}

#[cfg(test)]
mod choice_tests {
    use super::*;
    use serde_json::json;

    /// Choices are saved reading by reading: what somebody else chose for
    /// another one stays, and the same one chosen in two ways is not decided
    /// here.
    #[test]
    fn a_choice_does_not_go_over_somebody_elses() {
        let cfg = json!({
            "field_source_overrides": { "wind": "a" },
            "field_source_chains": { "rain": ["a", "b"] },
            "forecast_provider": null,
        });
        let shown = choices_of(&cfg);
        assert_eq!(shown.0["wind"], ["a"], "an old pin is a list of one");
        let mut chosen = shown.clone();
        chosen.0.insert("rain".into(), vec!["b".into(), "a".into()]);

        let mut now = cfg;
        now["field_source_chains"]["humidity"] = json!(["c"]);
        now["forecast_provider"] = json!("nws");
        choose(&mut now, &shown, &chosen).unwrap();
        assert_eq!(
            now["field_source_chains"],
            json!({ "wind": ["a"], "rain": ["b", "a"], "humidity": ["c"] })
        );
        assert_eq!(now["field_source_overrides"], json!({}));
        assert_eq!(now["forecast_provider"], "nws");

        now["field_source_chains"]["rain"] = json!(["c"]);
        let before = now.clone();
        assert_eq!(
            choose(&mut now, &shown, &chosen),
            Err(crate::voice::CHANGED_ELSEWHERE.to_string())
        );
        assert_eq!(now, before);
    }
}

#[cfg(all(test, feature = "ssr"))]
mod waiting_tests {
    use super::*;

    /// What LocalSky puts to use by itself is said in the words of the server,
    /// with nothing to press.
    #[test]
    fn a_change_that_waits_by_itself_is_told_and_asks_for_nothing() {
        let shown = |changes_waiting: Vec<String>| {
            let owner = Owner::new();
            owner.set();
            let snap = crate::model::IrrigationSnapshot {
                changes_waiting,
                ..Default::default()
            };
            let (snap, _) = signal(snap);
            view! { <ChangesWaitingBanner snap/> }.to_html()
        };
        let html = shown(vec!["Used as soon as this watering is over: Front.".into()]);
        assert!(
            html.contains("Settings saved, and not in use yet."),
            "{html}"
        );
        assert!(html.contains("this watering is over: Front."), "{html}");
        assert!(!html.contains("<button"), "{html}");
        assert!(!shown(Vec::new()).contains("health-banner"));
    }
}
