// Live precipitation radar, Leaflet map + multi-layer overlay set
// built dynamically by /public/radar.js from the provider/feature
// catalog (crates/localsky-model/src/radar_catalog.rs). This component renders the target
// div + control row and pipes everything radar.js needs in via data-*
// attrs read at SSR: station lat/lon/zoom, the EFFECTIVE provider
// descriptors (config ui.radar.providers resolved against the
// region-smart recommended set), the full feature catalog, and the
// configured default-visible layer ids. The old data-nexrad region
// flag is superseded by the per-provider coverage resolution and is
// gone.
//
// Lifecycle note: leaflet.js and radar.js are loaded ONCE at app boot
// via app.rs::shell, not per-route. Earlier versions injected the
// <script> tags from inside this component's view; on every route
// swap Leptos reinserted them, the browser re-executed the IIFE in
// radar.js, and MutationObservers stacked up so the second visit to
// /weather sometimes showed a dead map until a full reload. The IIFE's
// MutationObserver picks up #radar-map appearing/disappearing on
// route changes and calls init()/teardown() accordingly, so no script
// reload is needed here.

use leptos::prelude::*;

use crate::components::units_fmt::{distance_unit, use_unit_prefs};
use crate::radar_catalog;

/// Everything the panel needs from config: station coords + zoom, the
/// configured provider menu (empty = Auto), and the default-visible
/// layer ids.
struct PanelInputs {
    lat: f64,
    lon: f64,
    zoom: u32,
    /// False when the install has no location anywhere: the center is a
    /// placeholder continental view, and radar.js suppresses the station
    /// marker and shows the "no location set" note instead of presenting
    /// the default as the user's surroundings.
    located: bool,
    providers: Vec<String>,
    default_layers: Vec<String>,
}

/// Where the map gets the animated radar from this server: the prefix of
/// the frame list and tile routes (src/api/radar_tiles.rs). None on the
/// demo, without a data folder, and with the owner's switch off; radar.js
/// then asks the sources itself.
#[cfg(feature = "ssr")]
fn local_tiles() -> Option<String> {
    use_context::<crate::first_frame::RadarTilesAvailable>().filter(|a| a.0)?;
    // No config yet reads as the default, on.
    let keep = use_context::<crate::first_frame::PageConfig>()
        .and_then(|page| page.0)
        .is_none_or(|cfg| cfg.ui.radar.keep_tiles);
    keep.then(|| crate::base::url("/api/v1/radar"))
}

/// The browser mounts this panel itself after a navigation from another
/// page, with no config at hand: the shell left the answer in the head.
#[cfg(all(feature = "hydrate", not(feature = "ssr")))]
fn local_tiles() -> Option<String> {
    head_note(TILES_NOTE)
}

#[cfg(not(any(feature = "ssr", feature = "hydrate")))]
fn local_tiles() -> Option<String> {
    None
}

/// What the owner chose for the map (`ui.radar`): the sources it offers,
/// empty for the ones recommended for the home, and what is on when it opens.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct MapChoice {
    providers: Vec<String>,
    default_layers: Vec<String>,
    /// This server can keep radar pictures, whether or not it does now.
    can_keep: bool,
}

impl Default for MapChoice {
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            default_layers: stock_default_layers(),
            can_keep: false,
        }
    }
}

#[cfg(feature = "ssr")]
impl MapChoice {
    fn current() -> Self {
        let can_keep = use_context::<crate::first_frame::RadarTilesAvailable>()
            .is_some_and(|available| available.0);
        let cfg = use_context::<crate::first_frame::PageConfig>().and_then(|page| page.0);
        cfg.map_or_else(
            || Self {
                can_keep,
                ..Self::default()
            },
            |c| Self {
                providers: c.ui.radar.providers.clone(),
                default_layers: c.ui.radar.default_layers.clone(),
                can_keep,
            },
        )
    }
}

#[cfg(all(feature = "hydrate", not(feature = "ssr")))]
impl MapChoice {
    fn current() -> Self {
        head_note(CHOICE_NOTE)
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }
}

#[cfg(not(any(feature = "ssr", feature = "hydrate")))]
impl MapChoice {
    fn current() -> Self {
        Self::default()
    }
}

#[cfg(any(test, all(feature = "hydrate", not(feature = "ssr"))))]
impl MapChoice {
    /// The choice once `cfg` is the configuration, and whether the map then
    /// takes its pictures from this server.
    fn after(&self, cfg: &serde_json::Value) -> (Self, bool) {
        let stored = |key: &str| cfg.pointer("/ui/radar").and_then(|radar| radar.get(key));
        let list = |key: &str| {
            stored(key).and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok())
        };
        let keep = stored("keep_tiles")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let next = Self {
            providers: list("providers").unwrap_or_default(),
            default_layers: list("default_layers").unwrap_or_else(stock_default_layers),
            can_keep: self.can_keep,
        };
        (next, self.can_keep && keep)
    }
}

/// The two notes the shell leaves in the head for a map the browser mounts.
const TILES_NOTE: &str = "localsky-radar-tiles";
const CHOICE_NOTE: &str = "localsky-radar-choice";

/// The shell's half of `local_tiles` and `MapChoice::current`, on every page:
/// the map may be the second page of a visit. A regional source tells where the
/// home is, so a caller who has not signed in gets no choice; signing in loads
/// the page again.
pub fn head_notes() -> impl IntoView {
    let signed_out = with_context::<crate::first_frame::FirstFrame, _>(|frame| frame.signed_out)
        .unwrap_or(false);
    let choice = (!signed_out)
        .then(|| serde_json::to_string(&MapChoice::current()).ok())
        .flatten();
    view! {
        {local_tiles().map(|prefix| view! { <meta name=TILES_NOTE content=prefix/> })}
        {choice.map(|choice| view! { <meta name=CHOICE_NOTE content=choice/> })}
    }
}

#[cfg(all(feature = "hydrate", not(feature = "ssr")))]
fn head_note(name: &str) -> Option<String> {
    web_sys::window()?
        .document()?
        .query_selector(&format!("meta[name='{name}']"))
        .ok()??
        .get_attribute("content")
}

/// Write a note over the one the page came with; None takes it away.
#[cfg(all(feature = "hydrate", not(feature = "ssr")))]
fn write_head_note(name: &str, content: Option<&str>) -> Option<()> {
    let document = web_sys::window()?.document()?;
    let present = document
        .query_selector(&format!("meta[name='{name}']"))
        .ok()?;
    let Some(content) = content else {
        if let Some(note) = present {
            note.remove();
        }
        return Some(());
    };
    let note = match present {
        Some(note) => note,
        None => {
            let note = document.create_element("meta").ok()?;
            note.set_attribute("name", name).ok()?;
            document
                .query_selector("head")
                .ok()??
                .append_child(&note)
                .ok()?;
            note
        }
    };
    note.set_attribute("content", content).ok()
}

/// `cfg` is the configuration now: the next map of this visit follows it
/// without a reload. Called by the one function that saves it.
#[cfg(all(feature = "hydrate", not(feature = "ssr")))]
pub fn config_saved(cfg: &serde_json::Value) {
    let (choice, keeps) = MapChoice::current().after(cfg);
    if let Ok(choice) = serde_json::to_string(&choice) {
        let _ = write_head_note(CHOICE_NOTE, Some(&choice));
    }
    let prefix = keeps.then(|| crate::base::url("/api/v1/radar"));
    let _ = write_head_note(TILES_NOTE, prefix.as_deref());
}

#[cfg(feature = "ssr")]
fn panel_inputs() -> PanelInputs {
    // Prefer the live deployment.location from the config so changes
    // made in Settings -> Location actually flow through to the radar
    // center. Earlier this read env vars only; env_compat seeds the
    // config from WEATHER_APP_LAT/LON at first boot, but later edits via
    // the settings page never updated the env, so the radar kept
    // recentering on the env defaults (40.0, -75.0, NYC area) regardless
    // of what the user configured. One load also supplies the radar UI
    // block (provider menu + default layer set).
    let cfg = use_context::<crate::first_frame::PageConfig>().and_then(|page| page.0);

    // One resolution shared with GET /api/v1/location, so the SSR attrs and
    // the SPA recenter fetch can never disagree about where (or whether) the
    // install is located.
    let center = crate::radar_catalog::center::resolve_map_center(
        cfg.as_ref()
            .map(|c| (c.deployment.location.lat, c.deployment.location.lon)),
    );
    let (lat, lon, zoom, located) = (center.lat, center.lon, center.zoom, center.located);

    // The default layers seed the visible set for browsers with no stored
    // preference; radar.js persists per-browser toggles to localStorage,
    // which then win over this list.
    let choice = MapChoice::current();
    PanelInputs {
        lat,
        lon,
        zoom,
        located,
        providers: choice.providers,
        default_layers: choice.default_layers,
    }
}

#[cfg(not(feature = "ssr"))]
fn panel_inputs() -> PanelInputs {
    // A map the browser mounts after a navigation: the home as the page
    // knows it, so the sources that cover it are offered here too, and the
    // owner's choice from the page's head. Without a home it mirrors the
    // stock unlocated view: continental center, unlocated. radar.js recenters
    // (and re-flags) from GET /api/v1/location on init either way.
    let site = use_context::<crate::app::SiteCoordinates>().and_then(|site| site.0.get_untracked());
    let (lat, lon, zoom) = site.map_or((39.8, -98.6, 4), |(lat, lon)| (lat, lon, 8));
    let choice = MapChoice::current();
    PanelInputs {
        lat,
        lon,
        zoom,
        located: site.is_some(),
        providers: choice.providers,
        default_layers: choice.default_layers,
    }
}

/// The catalog's stock default-visible trio as owned strings; shared
/// by the ssr no-config fallback and the hydrate fallback so they
/// cannot drift from the config schema default (which is built from
/// the same catalog list).
fn stock_default_layers() -> Vec<String> {
    radar_catalog::default_layer_ids()
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// Comma-joined canonical layer ids for data-default-layers: legacy
/// ids (precip/nexrad/lightning) normalize to their catalog
/// successors, unknown or retired ids drop, duplicates collapse. An
/// intentionally empty configured list yields "" (start with
/// everything off); radar.js only falls back on attribute ABSENCE.
fn default_layers_attr(ids: &[String]) -> String {
    let mut out: Vec<&'static str> = Vec::new();
    for id in ids {
        if let Some(canon) = radar_catalog::canonical_layer_id(id) {
            if !out.contains(&canon) {
                out.push(canon);
            }
        }
    }
    out.join(",")
}

/// The credit line under the map, with the links the sources' terms ask
/// for. As HTML in one piece, not as elements: the server knows the station
/// and the browser's first render does not, so their lists can differ, and
/// hydration only forgives that inside `inner_html`. Every part is a
/// constant of the catalog.
fn credits_html(providers: &[&radar_catalog::RadarProvider]) -> String {
    providers
        .iter()
        .map(|p| match p.attribution_url {
            Some(url) => format!(
                "<a href=\"{url}\" target=\"_blank\" rel=\"noopener\">{}</a>",
                p.attribution
            ),
            None => p.attribution.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[component]
pub fn RadarPanel() -> impl IntoView {
    let inputs = panel_inputs();
    let prefs = use_unit_prefs();
    // Resolve the configured menu (or the region recommendation) to
    // descriptors once, server-side; radar.js builds the overlay menu
    // from the serialized JSON and never needs the catalog itself.
    let kept = local_tiles();
    let effective = radar_catalog::effective_providers(
        &inputs.providers,
        inputs.lat,
        inputs.lon,
        kept.is_some(),
    );
    let providers_attr = radar_catalog::providers_json(&effective);
    // Feature catalog localizes to the station: the tropical entry's
    // label/endpoint order follow the home basin for these coords.
    let features_attr = radar_catalog::features_json(inputs.lat, inputs.lon);
    let layers_attr = default_layers_attr(&inputs.default_layers);
    // Attribution for the offered providers, rendered server-side so
    // it is correct before (and without) radar.js running.
    let credits = credits_html(&effective);
    view! {
        <section class="panel radar-panel">
            <h2 class="panel-title">"Radar"</h2>
            // Positioned shell for the JS-built Layers chip + drawer
            // (public/radar.js): they anchor here, OUTSIDE #radar-map,
            // because the map div's role="img" makes its descendants
            // presentational to assistive tech and the drawer is a real
            // dialog. The drawer overlays the map; the map itself never
            // resizes when it slides in.
            <div class="radar-map-shell">
                // An interactive map (Leaflet adds its own zoom controls
                // inside), so `application`, not `img`: an image cannot
                // contain controls.
                <div id="radar-map"
                    class="radar-map"
                    role="application"
                    aria-label="Precipitation radar centered on the station"
                    data-lat=inputs.lat.to_string()
                    data-lon=inputs.lon.to_string()
                    data-zoom=inputs.zoom.to_string()
                    data-located=if inputs.located { "yes" } else { "no" }
                    data-distance-unit=move || distance_unit(prefs.get())
                    data-radar-providers=providers_attr
                    data-radar-features=features_attr
                    data-default-layers=layers_attr
                    data-radar-tiles=kept>
                </div>
            </div>
            <div class="radar-controls">
                <crate::components::ui::Button id="radar-play" class="radar-btn" variant="secondary" size="sm">"Pause"</crate::components::ui::Button>
                <span id="radar-time" class="radar-time"></span>
                <span id="radar-attributions" class="radar-attr" inner_html=credits></span>
            </div>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fallback() -> PanelInputs {
        // Mirror of the non-ssr panel_inputs() without a home, reproduced
        // here so the test also guards the ssr no-config defaults against
        // drift.
        PanelInputs {
            lat: 39.8,
            lon: -98.6,
            zoom: 4,
            located: false,
            providers: Vec::new(),
            default_layers: stock_default_layers(),
        }
    }

    #[test]
    fn fallback_attrs_pin_the_default_serialization() {
        // Byte-exact pin of what SSR and hydrate both emit for the
        // stock config at the fallback coordinates (CONUS, so Auto
        // resolves to rainviewer + both US sources). radar.js parses
        // exactly this shape from data-radar-providers.
        let inputs = fallback();
        let effective =
            radar_catalog::effective_providers(&inputs.providers, inputs.lat, inputs.lon, true);
        assert_eq!(
            radar_catalog::providers_json(&effective),
            concat!(
                "[{\"id\":\"librewxr\",\"label\":\"Radar + nowcast (LibreWXR)\",",
                "\"kind\":\"rainviewer\",\"coverage\":\"librewxr\",",
                "\"coverageLabel\":\"US, Canada, Europe, Japan, Taiwan, SE Asia\",",
                "\"url\":\"https://api.librewxr.net/public/weather-maps.json\",",
                "\"attribution\":\"Weather data via LibreWXR (librewxr.net)\",",
                "\"attributionUrl\":\"https://librewxr.net/\",\"crossfade\":false},",
                "{\"id\":\"rainviewer\",\"label\":\"RainViewer (global composite)\",",
                "\"kind\":\"rainviewer\",\"coverage\":\"global\",\"coverageLabel\":\"Global\",",
                "\"url\":\"https://api.rainviewer.com/public/weather-maps.json\",",
                "\"attribution\":\"Weather data by RainViewer\",",
                "\"attributionUrl\":\"https://www.rainviewer.com/\",\"crossfade\":false},",
                "{\"id\":\"nexrad_iem\",\"label\":\"IEM NEXRAD Base Reflectivity (CONUS)\",",
                "\"kind\":\"wms\",\"coverage\":\"conus\",\"coverageLabel\":\"US (CONUS)\",",
                "\"url\":\"https://mesonet.agron.iastate.edu/cgi-bin/wms/nexrad/n0r-t.cgi\",",
                "\"wmsLayer\":\"nexrad-n0r-wmst\",",
                "\"attribution\":\"Iowa Environmental Mesonet / NWS NEXRAD\",\"crossfade\":true},",
                "{\"id\":\"nowcoast\",",
                "\"label\":\"NOAA nowCOAST Radar Mosaic (US incl. AK/HI/PR/Guam)\",",
                "\"kind\":\"wms\",\"coverage\":\"us_all\",",
                "\"coverageLabel\":\"US (CONUS, Alaska, Hawaii, Caribbean, Guam)\",",
                "\"url\":\"https://nowcoast.noaa.gov/geoserver/observations/weather_radar/wms\",",
                "\"wmsLayer\":\"base_reflectivity_mosaic\",",
                "\"attribution\":\"NOAA/NWS nowCOAST (MRMS)\",\"crossfade\":true}]"
            )
        );
        assert_eq!(
            default_layers_attr(&inputs.default_layers),
            "librewxr,rainviewer,bom,nexrad_iem,lightning_tempest"
        );
    }

    #[test]
    fn a_save_changes_what_the_next_map_of_the_visit_offers() {
        let before = MapChoice {
            can_keep: true,
            ..MapChoice::default()
        };
        let saved = serde_json::json!({ "ui": { "radar": {
            "providers": ["rainviewer"], "default_layers": [], "keep_tiles": false,
        } } });
        let (choice, keeps) = before.after(&saved);
        assert_eq!(choice.providers, ["rainviewer"]);
        assert!(choice.default_layers.is_empty(), "nothing on is a choice");
        assert!(choice.can_keep && !keeps);
        // A document without the block is the stock map.
        assert_eq!(
            choice.after(&serde_json::json!({})),
            (before.clone(), true),
            "the switch can be turned on again"
        );
        // Where the server cannot keep pictures no save makes it.
        let demo = MapChoice::default();
        assert!(!demo.after(&serde_json::json!({})).1);
        let text = serde_json::to_string(&choice).unwrap();
        assert_eq!(serde_json::from_str::<MapChoice>(&text).unwrap(), choice);
    }

    #[test]
    fn the_credit_line_links_the_sources_that_ask_for_it() {
        let html = credits_html(&radar_catalog::effective_providers(&[], 39.8, -98.6, true));
        assert!(html.starts_with(
            "<a href=\"https://librewxr.net/\" target=\"_blank\" rel=\"noopener\">\
             Weather data via LibreWXR (librewxr.net)</a> · \
             <a href=\"https://www.rainviewer.com/\" target=\"_blank\" rel=\"noopener\">\
             Weather data by RainViewer</a> · Iowa"
        ));
        // In Sydney the Bureau stands behind RainViewer, with its credit.
        let html = credits_html(&radar_catalog::effective_providers(&[], -33.9, 151.2, true));
        assert!(
            html.ends_with(
                "Weather data by RainViewer</a> · \
                 <a href=\"https://www.bom.gov.au/\" target=\"_blank\" rel=\"noopener\">\
                 Bureau of Meteorology</a>"
            ),
            "{html}"
        );
    }

    #[test]
    fn legacy_default_layer_ids_normalize_in_the_attr() {
        // A config written before the catalog (precip/nexrad/lightning,
        // possibly with the retired satellite layer) still seeds the
        // right overlays.
        let legacy: Vec<String> = ["precip", "nexrad", "satellite", "lightning"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            default_layers_attr(&legacy),
            "rainviewer,nexrad_iem,lightning_tempest"
        );
        // Deliberately empty list means start with everything off, not
        // "fall back to defaults": the attribute renders empty.
        assert_eq!(default_layers_attr(&[]), "");
    }

    #[test]
    fn explicit_provider_menu_overrides_region() {
        // A non-empty ui.radar.providers list is the menu, verbatim,
        // even where Auto would have offered more (or fewer) sources.
        let configured: Vec<String> = vec!["geomet_ca".to_string()];
        let effective = radar_catalog::effective_providers(&configured, 40.0, -75.0, true);
        let json = radar_catalog::providers_json(&effective);
        assert!(json.contains("\"id\":\"geomet_ca\""));
        assert!(!json.contains("\"id\":\"nexrad_iem\""));
    }
}
