// ZonesStep. Walks the operator through what a "zone" is in LocalSky's
// model, then shows the full grass-species catalog as a visual gallery so
// they know what they're picking (and have a fighting chance of picking
// right). Image files live under public/grass-species/<slug>.jpg; cards
// with no image present degrade to the description-only layout.

use leptos::prelude::*;

use crate::components::settings::zones::{plant_facts, pretty_species, ZoneForm};
use crate::components::setup::fields::StepFields;
use crate::components::setup::shell::SetupFooter;
use crate::components::ui::{Button, Disclosure, Panel, SegmentedControl, Sheet, SheetVariant};
use crate::components::units_fmt::use_unit_prefs;

#[component]
pub fn ZonesStep() -> impl IntoView {
    // Create real zones in the wizard by reusing the settings ZoneForm,
    // wired to the wizard draft instead of the live config. `config_json` is the
    // draft's `config` object (the form mutates config["zones"] and reads
    // config["controllers"] for its picker); `persist` folds it back into the
    // full draft and PUTs it.
    let draft = RwSignal::new(serde_json::Value::Null);
    let config_json = RwSignal::new(serde_json::Value::Null);
    let loaded = RwSignal::new(false);

    let add_open = RwSignal::new(false);
    let editing_slug: RwSignal<Option<String>> = RwSignal::new(None);
    let new_slug = RwSignal::new(String::new());
    let new_display_name = RwSignal::new(String::new());
    // Preset-seeded with sensible warm-season defaults; re-seeded cool-season
    // from the configured latitude on load (matches the settings form).
    let new_species = RwSignal::new("st_augustine".to_string());
    let new_soil = RwSignal::new("sandy_loam".to_string());
    let new_area = RwSignal::new(1000.0f64);
    let new_sprinkler = RwSignal::new("rotor".to_string());
    let new_precip = RwSignal::new(String::new());
    let new_max_run = RwSignal::new(String::new());
    let new_weekly_budget = RwSignal::new(String::new());
    let new_sessions = RwSignal::new(String::new());
    let new_rain_cap = RwSignal::new(String::new());
    // Per-zone scheduling-model pin ("" = engine default). New installs
    // apply onto the soil model at wizard finish, so a blank pin here
    // means the zone follows that.
    let new_sched_model = RwSignal::new(String::new());
    let new_controller = RwSignal::new(String::new());
    let new_station = RwSignal::new(String::new());
    let new_photo_url = RwSignal::new(String::new());
    let new_soil_probes = RwSignal::new(Vec::<crate::config::SoilProbeConfig>::new());
    let new_soil_aggregation = RwSignal::new(crate::config::SoilAggregation::default());
    let new_soil_min = RwSignal::new(30.0f64);
    let new_soil_sat = RwSignal::new(70.0f64);
    // Sensors are configured AFTER zones in the wizard, so the soil-sensor
    // picker is empty here (no soil gate); the user assigns probes later.
    let soil_sensor_opts = RwSignal::new(Vec::<(String, String, Option<f64>, String)>::new());
    let result_msg = RwSignal::new(String::new());
    let result_ok = RwSignal::new(false);
    // Water-supply answer ("municipal" | "well" | "unsure"). No answer works
    // like "unsure", so that is what shows. Persisted on the draft like
    // telemetry_choice; "well" also writes engine.interleave_cycles=false into
    // the draft config so the soak pauses stay idle for pump recovery.
    let water_supply = RwSignal::new("unsure".to_string());

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            if let Some(d) = crate::components::setup::draft::fetch().await {
                let cfg = d
                    .get("config")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                // Cool-season default outside |lat| < 35, so a northern user does
                // not open the form to a Florida lawn.
                let lat = cfg
                    .get("deployment")
                    .and_then(|dep| dep.get("location"))
                    .and_then(|l| l.get("lat"))
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let current = new_species.get_untracked();
                let picked = crate::agronomy::climate_default_species(&current, lat);
                if picked != current {
                    new_species.set(picked.to_string());
                }
                // Default the (required) controller to the first one configured in
                // the prior step, so a beginner never faces an empty required field.
                if let Some(first) = cfg
                    .get("controllers")
                    .and_then(|c| c.as_array())
                    .and_then(|a| a.first())
                    .and_then(|c| c.get("id"))
                    .and_then(|v| v.as_str())
                {
                    new_controller.set(first.to_string());
                }
                // Restore a previously-answered water-supply question.
                if let Some(ws) = d.get("water_supply").and_then(|v| v.as_str()) {
                    water_supply.set(ws.to_string());
                }
                config_json.set(cfg);
                draft.set(d);
                loaded.set(true);
            }
        });
    });

    // Commit-immediately: fold the edited config back into the draft and save.
    let persist = Callback::new(move |()| {
        if !loaded.get_untracked() {
            return;
        }
        draft.update(|d| {
            if let Some(obj) = d.as_object_mut() {
                obj.insert("config".into(), config_json.get_untracked());
            }
        });
        let candidate = draft.get_untracked();
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            let _ = crate::components::setup::draft::save(&candidate).await;
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = candidate;
    });

    // Record the water-supply answer: the tri-state rides the draft (so a
    // resumed wizard shows it), and the config consequence is written into
    // the draft config the same way the zone form's edits are (fold + PUT
    // via `persist`). Well = keep the soak pauses idle (interleave off);
    // the other answers keep the default (on).
    let choose_supply = Callback::new(move |choice: String| {
        if !loaded.get_untracked() {
            return;
        }
        let interleave = choice != "well";
        config_json.update(|c| {
            if c.as_object().is_some() {
                c["engine"]["interleave_cycles"] = serde_json::json!(interleave);
            }
        });
        draft.update(|d| {
            if let Some(obj) = d.as_object_mut() {
                obj.insert("water_supply".into(), serde_json::json!(choice));
            }
        });
        persist.run(());
    });

    // (display name, species key) for the added-zones list.
    let zone_list = move || {
        config_json
            .get()
            .get("zones")
            .and_then(|z| z.as_object())
            .map(|m| {
                m.iter()
                    .map(|(slug, z)| {
                        let name = z
                            .get("display_name")
                            .and_then(|v| v.as_str())
                            .unwrap_or(slug)
                            .to_string();
                        let species = z
                            .get("species")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        (name, species)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };

    view! {
        <div class="setup-step">
            <h2 class="setup-step__title">"Tell us about your yard"</h2>
            <p class="setup-step__body">
                "Each zone is an area watered by one valve. Add its grass, soil and sprinkler details to help LocalSky estimate how much water it needs."
            </p>

            <StepFields loaded>
            // The actual zone-creation surface (reuses the settings form).
            <Panel title="Your zones".to_string()>
                {move || {
                    let zones = zone_list();
                    if zones.is_empty() {
                        view! {
                            <p class="setup-step__body">
                                "Add your first watering zone. You can add more or edit them later in Settings."
                            </p>
                        }
                        .into_any()
                    } else {
                        view! {
                            <ul class="setup-zone-list">
                                {zones
                                    .into_iter()
                                    .map(|(name, species)| {
                                        // The grass as it is written in the form, never
                                        // the key it is stored under; a zone without one
                                        // shows its name alone.
                                        let kind = (!species.is_empty()).then(|| {
                                            pretty_species(&species)
                                        });
                                        view! {
                                            <li>
                                                <strong>{name}</strong>
                                                {kind
                                                    .map(|k| {
                                                        view! {
                                                            <span class="setup-zone-list__kind">
                                                                {k}
                                                            </span>
                                                        }
                                                    })}
                                            </li>
                                        }
                                            .into_any()
                                    })
                                    .collect::<Vec<_>>()}
                            </ul>
                        }
                        .into_any()
                    }
                }}
                <Show when=move || !add_open.get()>
                    <Button
                        variant="secondary"
                        on_click=Callback::new(move |_| add_open.set(true))
                    >
                        {move || {
                            if zone_list().is_empty() {
                                "+ Add your first zone"
                            } else {
                                "+ Add another zone"
                            }
                        }}
                    </Button>
                </Show>
                {move || {
                    let msg = result_msg.get();
                    if msg.is_empty() {
                        ().into_any()
                    } else {
                        let color = if result_ok.get() {
                            "var(--status-online)"
                        } else {
                            "var(--accent-warm)"
                        };
                        view! {
                            <p class="setup-step__body" style=format!("color: {color}")>
                                {msg}
                            </p>
                        }
                        .into_any()
                    }
                }}
            </Panel>

            <Sheet
                open=add_open
                title=Signal::derive(|| "Zone details".to_string())
                variant=SheetVariant::Drawer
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
                    result_msg=result_msg
                    result_ok=result_ok
                    persist=persist
                    // Closing the drawer leaves a clean draft behind, which
                    // is what the form's Cancel used to do.
                    on_close=Callback::new(move |()| {
                        crate::components::settings::zones::reset_zone_draft(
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
                        add_open.set(false);
                    })
                />
            </Sheet>

            <Panel title="Water supply".to_string()>
                <p class="setup-step__body" class:u-mb3-only=true>
                    "What feeds your sprinklers?"
                </p>
                <SegmentedControl
                    value=water_supply
                    options=vec![
                        ("municipal".into(), "City water".into()),
                        ("well".into(), "Well or weak supply".into()),
                        ("unsure".into(), "Not sure".into()),
                    ]
                    aria_label="Water supply".to_string()
                    on_change=choose_supply
                />
                <p class="sensors-section__hint">
                    {move || if water_supply.get() == "well" {
                        "LocalSky leaves pauses between runs, so the pressure can come back."
                    } else {
                        "LocalSky uses the pauses of one zone to water another, so it finishes sooner."
                    }}
                </p>
            </Panel>
            </StepFields>

            <Disclosure label="Which grass do I have?" class="setup-reference" quiet=true>
                <p class="setup-step__body" class:u-mb3-only=true>
                    "Choose the one closest to what grows in your yard."
                </p>
                {species_groups().into_iter().map(|(title, hint, cards)| view! {
                    <section>
                        <h4 style="margin: 1.1rem 0 0; color: var(--text); font-family: var(--font-display); font-size: var(--text-body)">{title}</h4>
                        <p class="species-card__meta" style="margin: 0.15rem 0 0">{hint}</p>
                        <div class="species-gallery">
                            {cards.into_iter().map(|s| view! {
                                <SpeciesCard species=s/>
                            }.into_any()).collect::<Vec<_>>()}
                        </div>
                    </section>
                }.into_any()).collect::<Vec<_>>()}
            </Disclosure>

            <Disclosure label="Help with zone details" class="setup-reference" quiet=true>
                <ul class="setup-source-list">
                    <li>
                        <strong>"Soil"</strong>
                        ": how much water the soil holds and how quickly it absorbs it."
                    </li>
                    <li>
                        <strong>"Measured rate"</strong>
                        ": how much water your sprinklers put down in an hour. Cups on the lawn tell it better than the usual rate for the type."
                    </li>
                    <li>
                        <strong>"Controller station"</strong>
                        ": the valve that waters this zone. Pick it from the list, or enter its number or name."
                    </li>
                    <li>
                        <strong>"Photo"</strong>
                        ": makes the zone easier to recognize."
                    </li>
                </ul>
            </Disclosure>

            <SetupFooter
                step="zones"
                editing=add_open
            />
        </div>
    }
}

#[component]
fn SpeciesCard(species: SpeciesCardData) -> impl IntoView {
    let img = crate::base::url(&format!("/grass-species/{}.jpg", species.slug));
    let name = pretty_species(species.slug);
    let prefs = use_unit_prefs();
    view! {
        <article class="species-card">
            <div class="species-card__photo-wrap">
                <img
                    class="species-card__photo"
                    src=img
                    alt=name
                    loading="lazy"
                    onerror="this.style.display='none'"
                />
            </div>
            <div class="species-card__body">
                <h4 class="species-card__name">{name}</h4>
                <p class="species-card__meta">{move || plant_facts(species.slug, prefs.get())}</p>
                <p class="species-card__desc">{species.note}</p>
            </div>
        </article>
    }
}

#[derive(Clone)]
struct SpeciesCardData {
    slug: &'static str,
    note: &'static str,
}

/// Gallery sections: (title, climate hint, cards). Grouped by climate
/// band rather than region so no single locale's turf reads as the
/// default; species are alphabetical within each group.
fn species_groups() -> Vec<(&'static str, &'static str, Vec<SpeciesCardData>)> {
    vec![
        (
            "Lawns for warm climates",
            "Hot summers and mild winters.",
            vec![
                SpeciesCardData {
                    slug: "bahia",
                    note: "Needs little care and copes with poor, sandy soil.",
                },
                SpeciesCardData {
                    slug: "bermuda",
                    note: "Spreads fast, stands up to heavy use and wants full sun. Called couch in Australia and New Zealand.",
                },
                SpeciesCardData {
                    slug: "centipede",
                    note: "Likes acidic soil and needs little fertilizer.",
                },
                SpeciesCardData {
                    slug: "kikuyu",
                    note: "Grows and spreads strongly. Common in Australia, New Zealand and South Africa.",
                },
                SpeciesCardData {
                    slug: "st_augustine",
                    note: "The usual lawn of the southeastern US, coarse and good in shade. Sold as buffalo grass in Australia and New Zealand.",
                },
                SpeciesCardData {
                    slug: "zoysia",
                    note: "Fine and dense. Slow to grow in, then stands up to drought.",
                },
            ],
        ),
        (
            "Lawns for cool climates",
            "Cold winters and mild summers.",
            vec![
                SpeciesCardData {
                    slug: "kentucky_bluegrass",
                    note: "For cool summers: the northern US, Canada, northern Europe, New Zealand\u{2019}s South Island.",
                },
                SpeciesCardData {
                    slug: "perennial_ryegrass",
                    note: "Comes up fast. Often sown into other lawns for a green winter.",
                },
                SpeciesCardData {
                    slug: "tall_fescue",
                    note: "Deep roots, so it stands up to drought better than the other two.",
                },
            ],
        ),
        (
            "Beds",
            "Shrubs, vegetables and dry gardens, in any climate.",
            vec![
                SpeciesCardData {
                    slug: "ornamental_shrubs",
                    note: "A mixed bed of shrubs. Best watered seldom and deeply, by drip or slow rotors.",
                },
                SpeciesCardData {
                    slug: "vegetable_garden",
                    note: "A mixed vegetable bed. Drinks most while the plants bear fruit.",
                },
                SpeciesCardData {
                    slug: "drip_xeriscape",
                    note: "Native and dry-climate plants that need little water beyond rain.",
                },
                SpeciesCardData {
                    slug: "other",
                    note: "For anything not listed. Water it by a weekly amount you set.",
                },
            ],
        ),
    ]
}

#[cfg(all(test, feature = "ssr"))]
mod species_gallery_tests {
    use super::species_groups;

    /// Every card names a species the catalog knows, and every species the
    /// catalog knows has a card. The gallery used to carry its own copy of
    /// each species' Kc range, root depth and MAD, which had drifted from
    /// the catalog on most of them; the numbers now come from the catalog,
    /// and this keeps the two lists in step.
    #[test]
    fn the_gallery_and_the_catalog_cover_the_same_species() {
        let carded: Vec<&str> = species_groups()
            .iter()
            .flat_map(|(_, _, cards)| cards.iter().map(|c| c.slug))
            .collect();
        for slug in carded.iter() {
            let p = crate::agronomy::species_profile_by_slug(slug);
            let generic = crate::agronomy::species_profile_by_slug("__unknown__");
            assert!(
                p.root_depth_mm != generic.root_depth_mm
                    || p.kc_monthly != generic.kc_monthly
                    || *slug == "other",
                "card {slug} falls through to the generic profile: the catalog does not know it"
            );
        }
        for species in [
            crate::config::schema::GrassSpecies::StAugustine,
            crate::config::schema::GrassSpecies::Bermuda,
            crate::config::schema::GrassSpecies::Zoysia,
            crate::config::schema::GrassSpecies::Bahia,
            crate::config::schema::GrassSpecies::Centipede,
            crate::config::schema::GrassSpecies::Kikuyu,
            crate::config::schema::GrassSpecies::KentuckyBluegrass,
            crate::config::schema::GrassSpecies::TallFescue,
            crate::config::schema::GrassSpecies::OrnamentalShrubs,
            crate::config::schema::GrassSpecies::VegetableGarden,
            crate::config::schema::GrassSpecies::DripXeriscape,
        ] {
            let slug = crate::engine::species_slug(species);
            assert!(
                carded.contains(&slug),
                "the catalog knows {slug} but the setup gallery offers no card for it"
            );
        }
    }
}
