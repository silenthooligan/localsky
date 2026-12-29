// Multi-layer Leaflet bootstrap for the radar panel.
//
// The layer menu is built DYNAMICALLY from two JSON attributes that the
// server renders on #radar-map from the Rust radar catalog
// (crates/localsky-model/src/radar_catalog.rs):
//
//   data-radar-providers : effective provider descriptors (config-resolved
//                          or recommended-by-region). kind "rainviewer"
//                          drives the animated frame machinery; kind "wms"
//                          becomes an L.tileLayer.wms overlay.
//   data-radar-tiles     : prefix of LocalSky's own frame list and tile
//                          routes (src/api/radar_tiles.rs), present when this
//                          server keeps the animated radar's pictures. The
//                          loop then comes from here, and from the source
//                          itself should the server fail to answer.
//   data-radar-features  : feature descriptors. Known ids:
//                          precip_forecast  Open-Meteo precip forecast
//                          warnings_us      NWS active-alert polygons
//                          hurricanes       tropical cyclones, all basins
//                                           (id kept for pref persistence;
//                                           label is basin-localized:
//                                           hurricanes/typhoons/cyclones;
//                                           data via the normalized
//                                           /api/v1/radar/tropical feed)
//                          lightning_tempest lightning strikes (id kept
//                                           for pref persistence; covers
//                                           Tempest rings AND Blitzortung
//                                           positioned dots)
//                          wind             Open-Meteo particle wind flow
//
// Center/zoom default to data-lat / data-lon / data-zoom on #radar-map
// (set by SSR from the configured station location). The lightning layer
// pulls from /api/snapshot. Tempest reports distance to a strike but not
// bearing, so Tempest strikes plot as distance rings centered on the
// station. Strikes carrying real lat/lon (the opt-in Blitzortung
// community source, merged server-side into lightning_recent with a
// source tag) plot as small positioned dots that fade with age. The
// lightning legend copy in the Layers drawer and the Leaflet
// attribution line adapt to whichever networks actually contributed;
// the Blitzortung credit (CC BY-SA 4.0) is required by their terms
// whenever community strikes are shown.
//
// Layer visibility persists per-browser via localStorage (PREFS_KEY
// below), seeded from data-default-layers (config ui.radar.default_layers).
// The stored blob extends naturally to any catalog id; unknown stored ids
// are ignored on read and carried through on write so a pref survives the
// layer temporarily leaving the effective set (e.g. a region change).
//
// Every external source degrades silently to whatever still works: at most
// one console.warn per failed source per page lifetime, never a broken map.

(function () {
  // The radar lives on a Leptos route that gets mounted/unmounted on
  // client-side navigation. Plain DOMContentLoaded-once init was fine
  // when every nav was a full page reload, but after switching the
  // top nav to <A> (router-driven swap), the second visit to /
  // showed a dead map: the script tag is deduped by URL, the IIFE
  // already ran, and the new #radar-map element never gets bootstrapped.
  //
  // Fix: a MutationObserver watches the body for the element appearing
  // and disappearing, calling init/teardown so the lifecycle tracks
  // route changes. Multiple visits work; multiple maps don't pile up.

  var currentMap = null;
  var mapResizeObserver = null;
  var radarPollTimer = null;
  var radarAgeTimer = null;
  var strikePollTimer = null;
  var warningsPollTimer = null;
  var hurricanePollTimer = null;
  var windPollTimer = null;
  var windMoveTimer = null;
  var precipMoveTimer = null;
  var animationTimer = null;
  var framePumpTimer = null;
  var frameSettleTimer = null;
  // The radar tile budget outlives a map: leaving the page and coming back
  // must not hand the same address a fresh allowance while the provider is
  // still counting. Times are performance.now() values, which run on
  // across a route change.
  var tileStamps = [];     // start times of radar tile requests, oldest first
  var frameHoldUntil = 0;  // no new radar frame before this time, after a failure
  var frameRefusals = 0;   // pauses in a row; each one is longer
  // Sources fetched directly for now, because LocalSky's own copy did not
  // answer: provider id -> the time from which LocalSky is asked again. A
  // wall display that never reloads finds its way back to the shared copy.
  var LOCAL_RETRY_MS = 10 * 60 * 1000;
  var directSources = {};
  // Sources that kept refusing their tiles while another one was on offer:
  // provider id -> the time from which it is preferred again. Until then
  // the others go before it.
  var STEP_ASIDE_MS = 30 * 60 * 1000;
  var steppedAside = {};
  var localFailures = 0;   // tile requests in a row that LocalSky failed
  var localListAt = NaN;   // the server's clock when it sent the frame list
  var localHoldUntil = 0;  // the time its last 429 named

  // One console.warn per failed source per page lifetime (not per init):
  // a flaky upstream on a 2-minute refresh loop must not spam the console.
  var warnedSources = {};
  function warnOnce(key, msg, err) {
    if (warnedSources[key]) return;
    warnedSources[key] = true;
    console.warn(msg, err || '');
  }

  function teardownExisting() {
    if (mapResizeObserver) { mapResizeObserver.disconnect(); mapResizeObserver = null; }
    if (animationTimer) { clearTimeout(animationTimer); animationTimer = null; }
    if (framePumpTimer) { clearTimeout(framePumpTimer); framePumpTimer = null; }
    if (frameSettleTimer) { clearTimeout(frameSettleTimer); frameSettleTimer = null; }
    if (radarPollTimer) { clearInterval(radarPollTimer); radarPollTimer = null; }
    if (radarAgeTimer) { clearInterval(radarAgeTimer); radarAgeTimer = null; }
    if (strikePollTimer) { clearInterval(strikePollTimer); strikePollTimer = null; }
    if (warningsPollTimer) { clearInterval(warningsPollTimer); warningsPollTimer = null; }
    if (hurricanePollTimer) { clearInterval(hurricanePollTimer); hurricanePollTimer = null; }
    if (windPollTimer) { clearInterval(windPollTimer); windPollTimer = null; }
    if (windMoveTimer) { clearTimeout(windMoveTimer); windMoveTimer = null; }
    if (precipMoveTimer) { clearTimeout(precipMoveTimer); precipMoveTimer = null; }
    if (currentMap) {
      try { currentMap.remove(); } catch (e) { /* swallow */ }
      currentMap = null;
    }
  }

  // Descriptor field access tolerant of either serde casing. The Rust
  // catalog serializes camelCase to match the recon catalog, but a
  // snake_case slip on the Rust side must not blank the whole menu.
  function dget(obj, camel, snake) {
    if (obj == null) return undefined;
    if (obj[camel] != null) return obj[camel];
    return obj[snake];
  }

  function normalizeProvider(raw) {
    return {
      id: raw.id,
      label: raw.label || raw.id,
      kind: raw.kind || 'wms',
      coverageLabel: dget(raw, 'coverageLabel', 'coverage_label') || '',
      url: raw.url || '',
      wmsLayer: dget(raw, 'wmsLayer', 'wms_layer') || '',
      attribution: raw.attribution || '',
      attributionUrl: dget(raw, 'attributionUrl', 'attribution_url') || '',
      crossfade: raw.crossfade === true,
    };
  }

  function normalizeFeature(raw) {
    // The catalog serializes `endpoints` as an array (possibly empty),
    // in a feature-specific order documented per entry in
    // radar_catalog.rs. Tolerate a singular `endpoint` string from
    // older descriptors by promoting it to a one-element array.
    var endpoints = Array.isArray(raw.endpoints)
      ? raw.endpoints.filter(function (e) { return typeof e === 'string' && e.length > 0; })
      : (typeof raw.endpoint === 'string' && raw.endpoint.length > 0 ? [raw.endpoint] : []);
    return {
      id: raw.id,
      label: raw.label || raw.id,
      endpoints: endpoints,
      attribution: raw.attribution || '',
    };
  }

  function parseDescriptorAttr(attrValue, normalize) {
    if (attrValue == null || attrValue === '') return null;
    try {
      var parsed = JSON.parse(attrValue);
      if (!Array.isArray(parsed)) return null;
      return parsed
        .filter(function (d) { return d && typeof d === 'object' && typeof d.id === 'string'; })
        .map(normalize);
    } catch (e) {
      return null;
    }
  }

  // Non-SSR safety net mirroring what the Rust catalog resolves for the
  // stock config at the continental-US fallback view (39.8/-98.6) (RainViewer
  // plus both US reflectivity sources) and the full feature catalog.
  // The Rust component renders identical attribute strings for the
  // default config, so this only fires when the attributes are missing
  // or unparseable.
  var FALLBACK_PROVIDERS = [
    {
      id: 'librewxr',
      label: 'Radar + nowcast (LibreWXR)',
      kind: 'rainviewer',
      coverageLabel: 'US, Canada, Europe, Japan, Taiwan, SE Asia',
      url: 'https://api.librewxr.net/public/weather-maps.json',
      attribution: 'Weather data via LibreWXR (librewxr.net)',
      attributionUrl: 'https://librewxr.net/',
      crossfade: false,
    },
    {
      id: 'rainviewer',
      label: 'RainViewer (global composite)',
      kind: 'rainviewer',
      coverageLabel: 'Global',
      url: 'https://api.rainviewer.com/public/weather-maps.json',
      attribution: 'Weather data by RainViewer',
      attributionUrl: 'https://www.rainviewer.com/',
      crossfade: false,
    },
    {
      id: 'nexrad_iem',
      label: 'IEM NEXRAD Base Reflectivity (CONUS)',
      kind: 'wms',
      coverageLabel: 'US (CONUS)',
      url: 'https://mesonet.agron.iastate.edu/cgi-bin/wms/nexrad/n0r-t.cgi',
      wmsLayer: 'nexrad-n0r-wmst',
      attribution: 'Iowa Environmental Mesonet / NWS NEXRAD',
      crossfade: true,
    },
    {
      id: 'nowcoast',
      label: 'NOAA nowCOAST Radar Mosaic (US incl. AK/HI/PR/Guam)',
      kind: 'wms',
      coverageLabel: 'US (CONUS, Alaska, Hawaii, Caribbean, Guam)',
      url: 'https://nowcoast.noaa.gov/geoserver/observations/weather_radar/wms',
      wmsLayer: 'base_reflectivity_mosaic',
      attribution: 'NOAA/NWS nowCOAST (MRMS)',
      crossfade: true,
    },
  ];
  var FALLBACK_FEATURES = [
    { id: 'precip_forecast', label: 'Precipitation forecast', endpoints: ['/api/v1/radar/precip'], attribution: 'Open-Meteo' },
    { id: 'warnings_us', label: 'NWS severe weather alerts (US)', endpoints: [], attribution: 'NOAA/NWS' },
    { id: 'hurricanes', label: 'Hurricanes (NOAA NHC)', endpoints: [], attribution: 'NOAA NHC/CPHC · JMA · BOM · JTWC' },
    { id: 'lightning_tempest', label: 'Lightning strikes', endpoints: [], attribution: 'Tempest (local station) · Blitzortung.org contributors (CC BY-SA 4.0)' },
    { id: 'wind', label: 'Wind flow (Open-Meteo)', endpoints: [], attribution: 'Open-Meteo' },
  ];

  // Pre-catalog stored prefs and default lists spoke short ids. Map them
  // onto catalog ids so a returning browser keeps its toggles. "satellite"
  // has no successor (RainViewer's IR arrays come back empty key-free) and
  // falls out as an unknown id like any other.
  var LEGACY_IDS = {
    precip: 'rainviewer',
    nexrad: 'nexrad_iem',
    lightning: 'lightning_tempest',
  };

  // Compact row labels for the Layers drawer, keyed by catalog id.
  // Anything not listed falls back to the descriptor label with the
  // parenthetical stripped, so a brand-new provider still gets a usable
  // row name (the full label lives in the row's legend expander).
  var SHORT_LABELS = {
    rainviewer: 'Precip',
    nexrad_iem: 'NEXRAD',
    nowcoast: 'NOAA Mosaic',
    geomet_ca: 'Radar CA',
    dwd_de: 'Radar DE',
    fmi_fi: 'Radar FI',
    precip_forecast: 'Forecast',
    warnings_us: 'Alerts',
    // hurricanes is intentionally unlisted: the descriptor label is
    // basin-localized ("Hurricanes (NOAA NHC)", "Typhoons (JMA / RSMC
    // Tokyo)", "Cyclones (BOM)"), so the parenthetical-stripping
    // fallback below yields the right local term for the row.
    lightning_tempest: 'Strikes',
    wind: 'Wind',
  };

  // The name of an animated source inside the time line ("via ...").
  var SOURCE_NAMES = { librewxr: 'LibreWXR', rainviewer: 'RainViewer.com', bom: 'Bureau of Meteorology' };

  // A source LocalSky draws itself, from pictures it keeps. There is no other
  // address to ask for it.
  function isOurs(provider) {
    return provider.url.charAt(0) === '/';
  }

  function shortLabelFor(id, label) {
    if (SHORT_LABELS[id]) return SHORT_LABELS[id];
    return String(label || id).replace(/\s*\(.*$/, '');
  }

  // NWS alert etiquette: api.weather.gov wants a meaningful User-Agent
  // identifying the app and a contact. Browsers that treat User-Agent as
  // a forbidden header silently drop the override and send their own UA,
  // which still satisfies the "never empty" requirement.
  var NWS_USER_AGENT = 'LocalSky/1.0 (self-hosted weather app; https://github.com/silenthooligan/localsky)';
  var NWS_ALERTS_URL =
    'https://api.weather.gov/alerts/active?status=actual&severity=Severe,Extreme';

  // LocalSky's own normalized tropical feed. The server fetches every
  // verified basin agency (NOAA NHC/CPHC, JMA RSMC Tokyo, BOM, JTWC
  // fallback basins), normalizes them into ONE GeoJSON FeatureCollection
  // (Point = storm position, LineString = track, Polygon = forecast cone,
  // with term/name/agency/intensity_kt properties on each feature) and
  // caches it ~10 minutes, windgrid-style. The browser never talks to
  // the agencies directly, so basin quirks (JMA's [lat, lon] coordinate
  // order, JTWC's ATCF fixed-width text) stay server-side.
  var TROPICAL_URL = '/api/v1/radar/tropical';

  // Our own wind grid endpoint. The server batches one Open-Meteo call
  // per cache window (~30 min, keyed on the rounded grid) and answers in
  // leaflet-velocity's grib2json-style two-record [U, V] format, so the
  // browser never talks to Open-Meteo directly. Fallback for descriptors
  // that arrive without endpoints, same pattern as the NWS constant.
  var WINDGRID_URL = '/api/v1/radar/windgrid';
  var PRECIP_URL = '/api/v1/radar/precip';

  // NWS alert severity ramp. Fill + stroke share the color; opacity keeps
  // the radar readable underneath.
  var SEVERITY_COLORS = {
    Extreme: '#ff4d6d',
    Severe: '#ff9f1c',
    Moderate: '#ffd166',
    Minor: '#8ecae6',
    Unknown: '#9aa0a6',
  };

  function escHtml(s) {
    return String(s == null ? '' : s).replace(/[&<>"']/g, function (c) {
      return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c];
    });
  }

  // A source's credit for Leaflet's credit line, with the link its terms
  // ask for.
  function creditHtml(desc) {
    var text = escHtml(desc.attribution);
    if (desc.attributionUrl.indexOf('https://') !== 0) return text;
    return '<a href="' + escHtml(desc.attributionUrl) + '" target="_blank" rel="noopener">' + text + '</a>';
  }

  function init() {
    var el = document.getElementById('radar-map');
    if (!el) return;
    if (typeof L === 'undefined') {
      // Leaflet's <script> hasn't finished loading yet. Try again.
      setTimeout(init, 250);
      return;
    }
    // If the element we're handed is the SAME one that holds an
    // already-running map, leave it alone. If it's a fresh element
    // (post-route-swap), tear down any prior map and re-init.
    if (currentMap && currentMap.getContainer() === el) return;
    teardownExisting();
    el.dataset.bootstrapped = 'yes';

    // Fallbacks mirror the server's UNLOCATED view (continental scale):
    // an install with no location must read as "a map of the country",
    // never as a neighborhood the user does not live in.
    var lat = parseFloat(el.dataset.lat || '39.8');
    var lon = parseFloat(el.dataset.lon || '-98.6');
    var zoom = parseInt(el.dataset.zoom || '4', 10);
    var located = el.dataset.located !== 'no';

    // Effective layer catalog, resolved server-side (config providers list
    // or recommended-by-region) and serialized onto the element. The
    // fallbacks mirror the stock config at the continental-US default view above so a
    // non-SSR mount stays self-consistent.
    var providers =
      parseDescriptorAttr(el.dataset.radarProviders, normalizeProvider) ||
      FALLBACK_PROVIDERS.map(normalizeProvider);
    var features =
      parseDescriptorAttr(el.dataset.radarFeatures, normalizeFeature) ||
      FALLBACK_FEATURES.map(normalizeFeature);

    function featureById(id) {
      for (var i = 0; i < features.length; i++) {
        if (features[i].id === id) return features[i];
      }
      return null;
    }

    // Config-driven default layer ids (ui.radar.default_layers). The
    // fallback matches the stock config trio (the catalog successors of
    // the old hardcoded precip + NEXRAD + strikes behavior). Only
    // attribute ABSENCE falls back: a deliberately empty configured list
    // renders data-default-layers="" and means start with everything off.
    var defaultLayersAttr = el.dataset.defaultLayers;
    if (defaultLayersAttr == null) {
      defaultLayersAttr = 'librewxr,rainviewer,bom,nexrad_iem,lightning_tempest';
    }
    var defaultLayerIds = defaultLayersAttr
      .split(',')
      .map(function (s) { return s.trim(); })
      .filter(function (s) { return s.length > 0; })
      .map(function (id) { return LEGACY_IDS[id] || id; });

    // Mobile detection: the bottom-tab breakpoint matches the rest of the
    // app (760px). On a phone we move the zoom control to the bottom-right
    // (easier thumb reach) and turn off `tap` so single-tap-then-drag
    // doesn't get eaten by Leaflet's tap-handler quirk on iOS Safari. The
    // Layers drawer is the same at every width; only its geometry changes
    // (CSS turns it into a full-width sheet under 760px).
    var isMobile = (typeof window.matchMedia === 'function')
      ? window.matchMedia('(max-width: 760px)').matches
      : false;

    var map = L.map(el, {
      zoomControl: false,
      attributionControl: false,
      preferCanvas: true,
      // Allow zoom 0-19 across the full Leaflet range so the user can
      // pull back to continental scale or punch in to street level.
      // Each overlay below explicitly inherits these bounds via its
      // own minNativeZoom / maxNativeZoom so tiles stretch at extreme
      // zooms instead of failing to load.
      minZoom: 0,
      maxZoom: 19,
      worldCopyJump: true,
      // Mobile gesture polish: `tap: false` skips Leaflet's custom tap
      // handler, which on iOS Safari can swallow the second tap of a
      // double-tap-zoom. `tapTolerance` higher tolerates fat-finger
      // jitter. `inertia: true` (default) gives momentum-pan, which
      // feels native on touch.
      tap: !isMobile,
      tapTolerance: isMobile ? 24 : 15,
      // Bigger zoom delta on touch so each tap of +/- moves a meaningful
      // amount; pinch-zoom is unaffected.
      zoomSnap: isMobile ? 1 : 0.5,
    }).setView([lat, lon], zoom);

    // Recompute tile coverage whenever the .radar-map element resizes. On
    // wide screens the radar lives in a flex-grown side column so its
    // height tracks the left column's content; without invalidateSize()
    // Leaflet only paints tiles at the initial container size and the
    // fresh whitespace below falls back to leaflet.css's default
    // .leaflet-container background.
    if (typeof ResizeObserver !== 'undefined') {
      mapResizeObserver = new ResizeObserver(function () {
        if (currentMap === map && el.isConnected) map.invalidateSize();
      });
      mapResizeObserver.observe(el);
    }

    L.control
      .zoom({ position: isMobile ? 'bottomright' : 'topleft' })
      .addTo(map);
    // The attribution control aggregates the `attribution` option of every
    // layer currently ON the map, so the credit line tracks the active
    // descriptor set instead of hardcoding any one provider.
    L.control
      .attribution({ position: 'bottomleft', prefix: false })
      .addTo(map);

    // CARTO's raster tiles now require a key and otherwise return a watermarked
    // image with HTTP 200. A default install must have a usable map without an
    // account. Keep OSM attribution visible and let the browser honor its tile
    // cache headers; request only the normal interactive viewport.
    // https://operations.osmfoundation.org/policies/tiles/
    // Theme only the geographic base. Radar colors, warnings, and markers
    // retain their original meaning in every theme.
    //
    // The pane sits BELOW Leaflet's tile pane (z-index 200), which holds
    // the radar frames and the WMS imagery. At the same level the base
    // pane, being later in the page, is drawn after the tile pane and its
    // opaque map tiles cover every radar picture: the rain then shows only
    // for a moment during a zoom, through the gaps of the reloading map.
    var basePane = map.createPane('radar-base');
    basePane.classList.add('radar-basemap');
    basePane.style.zIndex = '100';
    L.tileLayer(
      'https://tile.openstreetmap.org/{z}/{x}/{y}.png',
      {
        attribution: '© <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors',
        referrerPolicy: 'strict-origin-when-cross-origin',
        pane: 'radar-base',
        minZoom: 0,
        maxZoom: 19,
      }
    ).addTo(map);

    // The marker + the unlocated note both follow `located`, which can flip
    // in either direction when the /api/v1/location fetch below answers
    // (SPA navigation renders the fallback attrs first, and the user may
    // set a location in Settings between page loads).
    var stationMarker = null;
    var unlocatedNote = null;
    function syncLocatedUi() {
      if (located && !stationMarker) {
        stationMarker = L.circleMarker([lat, lon], {
          radius: 7,
          color: '#7ed957',
          fillColor: '#7ed957',
          fillOpacity: 0.85,
          weight: 2,
        })
          .bindTooltip('Tempest', { permanent: false, direction: 'top' })
          .addTo(map);
      } else if (located && stationMarker) {
        stationMarker.setLatLng([lat, lon]);
      } else if (!located && stationMarker) {
        map.removeLayer(stationMarker);
        stationMarker = null;
      }
      if (!located && !unlocatedNote) {
        // Lives on the SHELL, not the map div: the map's role="img" makes
        // descendants presentational, which would hide the link from
        // assistive tech (same reason the Layers chip sits on the shell).
        // Plain anchor: the app's ingress click-capture rewrites hrefs, so
        // the link works under HA ingress too.
        unlocatedNote = document.createElement('div');
        unlocatedNote.className = 'radar-unlocated-note';
        unlocatedNote.innerHTML =
          'No location set - showing a default view. ' +
          '<a href="/settings/location">Set location</a>';
        (el.closest('.radar-map-shell') || el.parentElement || el).appendChild(
          unlocatedNote
        );
      } else if (located && unlocatedNote) {
        unlocatedNote.remove();
        unlocatedNote = null;
      }
    }
    syncLocatedUi();

    // Authoritative center. The data-* attrs are correct on a server-
    // rendered load but fall back to a default on client-side (SPA)
    // navigation, so the map could open on the wrong region until a
    // refresh. Fetch the configured location (config-or-env) and recenter
    // the map + station marker; updating lat/lon here also means any
    // strike rings drawn afterward use the true center.
    fetch('/api/v1/location')
      .then(function (r) { return r.json(); })
      .then(function (d) {
        if (d && isFinite(d.lat) && isFinite(d.lon)) {
          lat = d.lat;
          lon = d.lon;
          if (isFinite(d.zoom)) zoom = d.zoom;
          if (typeof d.located === 'boolean') located = d.located;
          map.setView([lat, lon], zoom);
          syncLocatedUi();
        }
      })
      .catch(function () { /* keep the data-* center on failure */ });

    currentMap = map;

    // 1x1 transparent PNG, base64. Served when a tile URL fails so
    // we silently degrade instead of showing the upstream error tile.
    var TRANSPARENT_TILE =
      'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkAAIAAAoAAv/lxKUAAAAASUVORK5CYII=';

    // ---------- Providers: RainViewer animated frames ----------
    //
    // Exactly one rainviewer-kind provider gets the frame machinery (the
    // catalog only defines one; extras would double-animate, so they are
    // skipped). The precip_forecast FEATURE appends Open-Meteo forecast
    // overlays after the observed frames when toggled on.

    var animated = providers.filter(function (p) { return p.kind === 'rainviewer'; });
    var rainviewerDesc = animated[0] || null;

    var radarLayer = rainviewerDesc ? L.layerGroup() : null;
    var activeRadarProvider = rainviewerDesc;
    // Prefix of LocalSky's own radar routes; '' asks the sources directly.
    var localPrefix = el.dataset.radarTiles || '';
    var activeRadarLocal = false; // the frames on the map come from there
    var sourceSilent = false; // the source gave no list the last time it was asked
    var radarProviderStatus = '';
    // One record per radar tile frame of the loop, in playing order
    // (buildFrame, below, describes a record).
    var radarFrames = [];
    var radarPastCount = 0;
    var radarCurrent = 0;
    var radarPlaying = true;
    var precipOverlays = []; // Open-Meteo forecast frames {time, lead_min, overlay}
    var precipFetchSeq = 0; // drops out-of-order responses after a pan
    var lastRadarData = null;
    // Aliases the outer-scope animationTimer so teardownExisting()
    // can clear it on route swap. Same goes for the polling timers
    // assigned at the bottom of init.
    var radarTimer = null;

    // ---------- Providers: WMS overlays ----------
    //
    // Every wms-kind descriptor becomes a tile overlay, no region gating
    // here: the server already resolved the effective set, and a custom
    // config may deliberately enable an out-of-region provider for
    // comparison. Painting nothing over an uncovered area is the worst
    // case and that's fine.

    var wmsProviders = providers
      .filter(function (p) { return p.kind === 'wms' && p.url && p.wmsLayer; })
      .map(function (p) {
        var layer = L.tileLayer.wms(p.url, {
          layers: p.wmsLayer,
          format: 'image/png',
          transparent: true,
          opacity: 0.7,  // Standalone strength; crossfade-flagged sources are re-blended on zoom below.
          zIndex: 95,
          minZoom: 0,
          maxZoom: 19,
          // WMS reprojects to whatever bounding box you ask, so this
          // works at any zoom; past the source's native resolution it
          // just goes soft. The errorTileUrl covers upstream timeouts.
          errorTileUrl: TRANSPARENT_TILE,
          attribution: creditHtml(p),
        });
        return { desc: p, layer: layer };
      });

    // Zoom-driven crossfade, ONLY between the RainViewer layer and a
    // VISIBLE crossfade-flagged wms provider (the CONUS reflectivity
    // sources). RainViewer's animated tiles cap at z=7 native, so above
    // that they pixelate; the WMS source reprojects at any scale with
    // ~250m native detail. Linear blend between z=6 (RainViewer-only)
    // and z=9 (WMS-only) reads naturally as the user pulls in. With no
    // visible crossfade partner, RainViewer holds full strength at every
    // zoom (pixelated past z=7, but pixelated beats a blank map), and a
    // crossfade-flagged wms shown WITHOUT RainViewer paints at its
    // standalone opacity so it never fades to nothing at low zoom.
    function crossfadeActive() {
      if (!radarLayer || !map.hasLayer(radarLayer)) return false;
      return wmsProviders.some(function (p) {
        return p.desc.crossfade && map.hasLayer(p.layer);
      });
    }
    function rvOpacityForZoom(z) {
      if (!crossfadeActive()) return 0.65;
      var t = Math.max(0, Math.min(1, (z - 6) / 3));
      return 0.65 * (1 - t * 0.78);  // 0.65 at z=6 down to 0.14 at z=9
    }
    function wmsOpacityForZoom(desc, z) {
      if (desc.crossfade && radarLayer && map.hasLayer(radarLayer)) {
        var t = Math.max(0, Math.min(1, (z - 6) / 3));
        return 0.75 * t;             // 0.0 at z=6 up to 0.75 at z=9
      }
      return 0.7;
    }

    // ---------- Radar frames inside the provider's request limit ----------
    //
    // RainViewer's public tile host allows one address 300 requests in a
    // burst and 500 in 60 seconds, counts a refused request against both,
    // and answers the rest with HTTP 429 (x-ratelimit-* headers, measured
    // 2026-12-23). Thirteen frames on the map at once asked for thirteen
    // times the visible tiles on every view change: three zooms ran
    // through the limit and the layer went blank without a word. So:
    //
    //   - frames use 512 px tiles, a quarter of the requests for the same
    //     picture;
    //   - when a view change would not fit the budget, only the frame on
    //     screen follows the map, and the rest of the loop is fetched
    //     afterwards, a few frames at a time, as the budget allows;
    //   - the animation plays the frames that have arrived;
    //   - a frame with a refused tile is taken off the map (never shown
    //     blank) and tried again after a pause, and the line under the
    //     map says so.
    //
    // RainViewer's budget sits well under its limit so a second tab or
    // device behind the same address has room. Every request counts, a
    // cached tile too: the page cannot tell a cache hit from a fetch on
    // another origin, and counting high only makes the loop fill later.
    // A source with no stated limit gets a ceiling that stops a runaway
    // and nothing else. The request times and the pause after a failure
    // live outside this map (top of the file), so a route change does not
    // forget them.
    //
    // A frame's state comes from its own tile events, not from Leaflet's
    // 'loading' and 'load': a zoom out and straight back cancels the
    // tiles in flight and needs no new ones, and Leaflet then never fires
    // 'load' for that layer.
    //
    // Tiles from LocalSky itself cost the source nothing when they are
    // kept there, and those are taken off the count again (countLocalTile,
    // below). What stays on it are the ones LocalSky had to fetch, and it
    // fetches 90 a minute from RainViewer and 240 from LibreWXR for all
    // devices together. The local budgets sit below that, so the frame on
    // screen finds room while the rest of the loop fills.
    var TILE_BUDGETS = {
      rainviewer: { windowMs: 60000, windowMax: 330, burstMs: 10000, burstMax: 180 },
      other: { windowMs: 60000, windowMax: 1500, burstMs: 10000, burstMax: 600 },
    };
    var LOCAL_TILE_BUDGETS = {
      rainviewer: { windowMs: 60000, windowMax: 75, burstMs: 10000, burstMax: 75 },
      other: { windowMs: 60000, windowMax: 200, burstMs: 10000, burstMax: 200 },
    };
    var FRAMES_AT_ONCE = 3;        // frames fetching their tiles at the same time
    var FRAME_TIMEOUT_MS = 15000;  // a frame whose tiles go quiet this long counts as failed
    var frameCost = 0;       // tiles one frame asked for the last time it loaded a whole view
    var radarNotice = '';    // added to the time line while frames are failing
    var deadTiles = new Set(); // tile positions that failed again after a pause, in any frame
    var lastWholeAt = 0;     // when a frame last drew every tile it asked for, or all but tiles known to be gone
    var viewMoving = false;  // a pan or zoom is under way
    var timelineEl = null;   // the loop timeline on the map's lower edge

    // A clock that only runs forward: the budget must keep working when a
    // test or a device changes the wall clock.
    function nowMs() {
      return (window.performance && typeof window.performance.now === 'function')
        ? window.performance.now()
        : Date.now();
    }

    function tileBudget() {
      var id = activeRadarProvider && activeRadarProvider.id;
      var budgets = activeRadarLocal ? LOCAL_TILE_BUDGETS : TILE_BUDGETS;
      return budgets[id] || budgets.other;
    }

    // How many more tile requests fit the budget right now.
    function budgetRoom() {
      var b = tileBudget();
      var t = nowMs();
      while (tileStamps.length && t - tileStamps[0] >= b.windowMs) tileStamps.shift();
      var burst = 0;
      for (var i = tileStamps.length - 1; i >= 0 && t - tileStamps[i] < b.burstMs; i--) burst++;
      return Math.min(b.windowMax - tileStamps.length, b.burstMax - burst);
    }

    // Milliseconds until `need` more requests fit the budget.
    function budgetWait(need) {
      var b = tileBudget();
      var t = nowMs();
      var wait = 0;
      var overWindow = tileStamps.length + need - b.windowMax;
      if (overWindow > 0) {
        wait = tileStamps[Math.min(overWindow, tileStamps.length) - 1] + b.windowMs - t;
      }
      var burstStart = tileStamps.length;
      while (burstStart > 0 && t - tileStamps[burstStart - 1] < b.burstMs) burstStart--;
      var inBurst = tileStamps.length - burstStart;
      var overBurst = inBurst + need - b.burstMax;
      if (overBurst > 0 && inBurst > 0) {
        var freed = tileStamps[burstStart + Math.min(overBurst, inBurst) - 1];
        wait = Math.max(wait, freed + b.burstMs - t);
      }
      return Math.max(200, Math.ceil(wait) + 50);
    }

    // What one frame costs before a whole view has been measured on this
    // map: the tiles that cover the container, with one spare row and
    // column.
    function guessFrameCost() {
      var size = map.getSize();
      return (Math.ceil(size.x / 512) + 1) * (Math.ceil(size.y / 512) + 1);
    }

    // RainViewer-style hosts make real tiles up to z=7 whatever the tile
    // size (checked for 256 and 512 on RainViewer and LibreWXR, 2026-12-23;
    // z=8 answers with a "Zoom Level Not Supported" placeholder). A 512 px
    // tile at z covers what four 256 px tiles at z+1 do, so the layer
    // below draws 512 px tiles one zoom level down (zoomOffset -1) and
    // stops asking past z=7 (maxNativeZoom 8 in map terms): Leaflet
    // stretches that tile over closer zooms. errorTileUrl covers the rare
    // miss with a transparent 1x1 PNG.
    function radarTileUrl(host, frame) {
      return host + frame.path + '/512/{z}/{x}/{y}/2/1_1.png';
    }

    // Tiles from LocalSky are fetched by script, not by an <img> address:
    // an image that fails does not say whether the server was busy (429),
    // had no such tile (404) or was broken (5xx), and the loop treats the
    // three differently. The image gets the answer as a blob address. The
    // tile events are Leaflet's own.
    var LocalTileLayer = L.TileLayer.extend({
      createTile: function (coords, done) {
        var img = document.createElement('img');
        img.alt = '';
        var load = { abort: new AbortController(), url: '', stamp: 0 };
        img.radarLoad = load;
        fetch(this.getTileUrl(coords), { signal: load.abort.signal })
          .then(function (r) {
            countLocalTile(r, load);
            if (!r.ok) throw new Error('HTTP ' + r.status);
            return r.blob();
          }, function (e) {
            if (!load.abort.signal.aborted) countLocalTile(null, load);
            throw e;
          })
          .then(function (blob) {
            if (load.abort.signal.aborted) return;
            load.url = URL.createObjectURL(blob);
            img.onload = function () { dropLoad(img); done(null, img); };
            img.onerror = function () { fail(new Error('not a picture')); };
            img.src = load.url;
          })
          .catch(fail);
        function fail(e) {
          if (load.abort.signal.aborted) return;
          dropLoad(img);
          img.onload = img.onerror = null;
          img.src = TRANSPARENT_TILE;
          done(e, img);
        }
        return img;
      },
      // Leaflet's own version passes over an image without an address yet,
      // which is every tile here still on its way.
      _abortLoading: function () {
        Object.keys(this._tiles).forEach(function (key) {
          var tile = this._tiles[key];
          if (tile.coords.z === this._tileZoom || !tile.el.radarLoad) return;
          dropLoad(tile.el);
          L.DomUtil.remove(tile.el);
          delete this._tiles[key];
          this.fire('tileabort', { tile: tile.el, coords: tile.coords });
        }, this);
      },
    });

    // End a tile's load: finished, given up or taken away.
    function dropLoad(img) {
      var load = img.radarLoad;
      if (!load) return;
      img.radarLoad = null;
      load.abort.abort();
      if (load.url) URL.revokeObjectURL(load.url);
    }

    // What LocalSky's answer to one tile says about the budget and about
    // LocalSky. `r` is null when there was no answer at all.
    function countLocalTile(r, load) {
      var broken = !r || r.status >= 500;
      localFailures = broken ? localFailures + 1 : 0;
      if (r && r.status === 429) {
        var wait = parseInt(r.headers.get('retry-after'), 10) || 0;
        localHoldUntil = nowMs() + Math.min(60, wait) * 1000;
      }
      // Only a tile the source was asked for costs budget. One that says so
      // but was sent before this frame list comes from the browser's cache.
      var sent = r ? Date.parse(r.headers.get('date')) : NaN;
      if (r && (r.headers.get('x-localsky-tile') !== 'miss' || sent < localListAt)) {
        var at = tileStamps.indexOf(load.stamp);
        if (at >= 0) tileStamps.splice(at, 1);
      }
      // One that keeps no pictures any more says so on every tile.
      var off = !!r && r.headers.get('x-localsky-tile') === 'off';
      var broke = localFailures >= 3 && !isOurs(activeRadarProvider);
      if ((off || broke) && activeRadarLocal && !tearingDown) goDirect(activeRadarProvider.id);
    }

    function isDirect(id) {
      return directSources[id] > nowMs();
    }

    // LocalSky does not deliver: ask the source itself for the next ten
    // minutes. Nothing on screen says so, the map just goes on.
    function goDirect(id) {
      localFailures = 0;
      if (isDirect(id)) return;
      directSources[id] = nowMs() + LOCAL_RETRY_MS;
      refreshRainViewer();
    }

    // The tile frame that stays on the map through a view change: the one
    // on screen, or the latest observed frame while a forecast overlay
    // (not a tile frame) is showing.
    function anchorFrame() {
      if (!radarFrames.length) return -1;
      if (radarCurrent < radarFrames.length) return radarCurrent;
      return Math.max(0, Math.min(radarFrames.length, radarPastCount) - 1);
    }

    function frameDisplayable(idx) {
      if (idx >= radarFrames.length) return true; // a forecast overlay, built whole
      return radarFrames[idx].state === 'ready';
    }

    // One record per frame. state is 'off' (not on the map), 'loading'
    // (tiles in flight), 'ready' (playable) or 'failed' (a tile was
    // refused, broke or never answered). pending holds the tiles in
    // flight and bad the tiles of the layer as it stands that failed, each
    // with its position; good holds the ones that drew. Only drawing the
    // frame again empties bad. whole says the count in asked is for a
    // whole view. fails counts failures in a row and lastBad the positions
    // of the last one. gaps says the frame plays with holes. retryAt is
    // this frame's own time to be drawn again (0: none), retries how often
    // that has happened, startedAt when it was last drawn from nothing and
    // failedFrom when the draw that last failed began.
    function buildFrame(host, meta) {
      var fr = {
        key: host + meta.path, time: meta.time, path: meta.path, layer: null,
        state: 'off', pending: new Map(), bad: new Map(), good: new Set(),
        asked: 0, whole: false, since: 0,
        fails: 0, lastBad: null, gaps: false, retryAt: 0, retries: 0, startedAt: 0, failedFrom: 0,
      };
      var TileLayer = activeRadarLocal ? LocalTileLayer : L.TileLayer;
      fr.layer = new TileLayer(radarTileUrl(host, meta), {
        opacity: 0,
        zIndex: 100,
        minZoom: 0,
        maxZoom: 19,
        tileSize: 512,
        zoomOffset: -1,
        minNativeZoom: 1,
        maxNativeZoom: 8,
        errorTileUrl: TRANSPARENT_TILE,
        attribution: creditHtml(activeRadarProvider),
        className: 'radar-frame',
      });
      fr.layer.on('tileloadstart', function (e) {
        fr.pending.set(e.tile, tileKey(e.coords));
        fr.since = nowMs();
        tileStamps.push(fr.since);
        if (e.tile.radarLoad) e.tile.radarLoad.stamp = fr.since;
        if (fr.state === 'ready') {
          // The view moved and this frame needs more tiles: it is not
          // ready again until they are in. This draw begins now: a
          // failure in it is judged against what other frames did since
          // now, not since the frame first went onto the map.
          fr.state = 'loading';
          fr.asked = 0;
          fr.whole = false;
          fr.startedAt = fr.since;
          paintTimeline();
        }
        fr.asked++;
      });
      fr.layer.on('tileerror', function (e) {
        fr.good.delete(e.tile);
        fr.bad.set(e.tile, tileKey(e.coords));
        tileDone(fr, e.tile);
      });
      // A refused tile's stand-in (errorTileUrl) loads and reports too: it
      // stays a failed tile.
      fr.layer.on('tileload', function (e) {
        if (!fr.bad.has(e.tile)) fr.good.add(e.tile);
        tileDone(fr, e.tile);
      });
      // Cancelled by a zoom.
      fr.layer.on('tileabort', function (e) { tileDone(fr, e.tile); });
      // Taken away, loaded or not, when the view or the layer goes.
      fr.layer.on('tileunload', function (e) {
        dropLoad(e.tile);
        fr.bad.delete(e.tile);
        fr.good.delete(e.tile);
        tileDone(fr, e.tile);
      });
      return fr;
    }

    function tileKey(coords) {
      return coords.z + '/' + coords.x + '/' + coords.y;
    }

    function tileDone(fr, tile) {
      fr.pending.delete(tile);
      fr.since = nowMs();
      if (fr.state === 'loading' && fr.pending.size === 0) queueSettle();
    }

    // Draw a frame from nothing: onto the map, or again where it is.
    function startFrame(fr) {
      fr.state = 'loading';
      fr.bad.clear();
      fr.good.clear();
      fr.asked = 0;
      fr.whole = true;
      fr.since = nowMs();
      fr.startedAt = fr.since;
      if (radarLayer.hasLayer(fr.layer)) fr.layer.redraw();
      else radarLayer.addLayer(fr.layer);
      // Nothing to fetch (a map with no size yet): the frame is as ready
      // as it can be, and Leaflet asks when the map gets its size.
      if (fr.pending.size === 0) queueSettle();
      paintTimeline();
    }

    function dropFrame(fr) {
      if (radarLayer.hasLayer(fr.layer)) radarLayer.removeLayer(fr.layer);
      fr.pending.clear();
      fr.bad.clear();
      fr.good.clear();
      fr.state = 'off';
      fr.fails = 0;
      fr.lastBad = null;
      fr.gaps = false;
      fr.retryAt = 0;
      fr.retries = 0;
    }

    // A frame with a refused or missing tile. The one on screen stays on
    // the map (part of a picture beats none) and is drawn again after the
    // pause; any other comes off, so the loop never steps onto a blank
    // frame.
    function failFrame(fr) {
      fr.state = 'failed';
      fr.gaps = false;
      if (fr !== radarFrames[anchorFrame()] && radarLayer.hasLayer(fr.layer)) {
        radarLayer.removeLayer(fr.layer);
        fr.pending.clear();
      }
    }

    // A frame with holes is still a picture when most of it drew: at most
    // a quarter of its tiles missing, or on a small map up to two, as long
    // as at least as many drew.
    function mostlyDrawn(fr) {
      var total = fr.good.size + fr.bad.size;
      return fr.good.size > 0 &&
        fr.bad.size <= Math.max(Math.floor(total / 4), Math.min(2, fr.good.size));
    }

    // How long a frame waits for a retry of its own: 30 seconds, then
    // twice as long each time, up to 5 minutes.
    function retryDelay(fr) {
      return Math.min(300000, 30000 * Math.pow(2, fr.retries));
    }

    // One pause for every frame that failed together. The provider counts
    // a refused request too, so asking again at once only extends the
    // refusal. A failure after the pause makes the next one longer: 12,
    // 24, 48, then 60 seconds. LocalSky's own 429 names the time instead.
    function holdAfterFailure() {
      var t = nowMs();
      if (t < frameHoldUntil) return;
      frameRefusals++;
      frameHoldUntil = t + Math.min(60000, 12000 * Math.pow(2, frameRefusals - 1));
      if (activeRadarLocal && localHoldUntil > t) frameHoldUntil = localHoldUntil;
      if (frameRefusals >= 2) stepAside();
    }

    function isAside(provider) {
      return steppedAside[provider.id] > nowMs();
    }

    // The source refused again after a pause: another one that has a loop,
    // and was not in the same trouble lately, plays for half an hour. With
    // none, the pauses go on as they are.
    function stepAside() {
      var id = activeRadarProvider.id;
      var others = animated.filter(function (p) { return p.id !== id && !isAside(p); });
      loadRainViewer(others).then(function (result) {
        if (tearingDown || activeRadarProvider.id !== id || isOldLoop(result)) return;
        steppedAside[id] = nowMs() + STEP_ASIDE_MS;
        takeLoop(result);
      }, function () {});
    }

    // The notice stands from a frame's failure until that frame has drawn
    // whole, also while it is being drawn again: taken off for the length of
    // a retry, it made the line under the map shorter and the page jump. It
    // stands too while the frame on screen waits out a pause (a map built
    // during a pause it inherited has nothing to show yet). A switched-off
    // layer has nothing to say.
    function updateNotice() {
      var on = !!radarLayer && map.hasLayer(radarLayer) && radarFrames.length > 0;
      var anchor = radarFrames[anchorFrame()];
      var trying = on && (
        radarFrames.some(function (fr) { return !!fr.lastBad; }) ||
        (nowMs() < frameHoldUntil && !!anchor && anchor.state !== 'ready'));
      radarNotice = trying ? ' · some radar tiles did not load, trying again' : '';
    }

    // Judge a frame whose draw left failed tiles. 'gap': it plays with
    // the holes. 'alone': it waits on a retry time of its own. 'shared':
    // the whole loop pauses.
    function judgeFailed(fr, t) {
      var keys = [];
      fr.bad.forEach(function (key) { keys.push(key); });
      var fresh = keys.filter(function (key) { return !deadTiles.has(key); });
      var again = !!fr.lastBad && fresh.every(function (key) { return fr.lastBad.indexOf(key) >= 0; });
      if (mostlyDrawn(fr) && (fresh.length === 0 || again)) {
        // The only tiles missing are ones that failed again after a
        // pause, here or in another frame. The page cannot tell a
        // refusal from a tile the source does not have, but a tile that
        // fails twice while its neighbors load is rarely a rate limit:
        // play the frame with the holes, and draw it again later. (It
        // can still be one when the neighbors came from the browser's
        // cache. The holes then fill at the frame's next draw.)
        // Positions from views long gone are dead weight: start over
        // before the list grows without end.
        if (deadTiles.size > 256) deadTiles.clear();
        fresh.forEach(function (key) { deadTiles.add(key); });
        if (!fr.gaps || fr.whole) fr.retryAt = t + retryDelay(fr);
        fr.state = 'ready';
        fr.gaps = true;
        fr.fails = 0;
        fr.lastBad = keys;
        // The source answered everything else: the next pause starts
        // short, and a frame that fails beside this one fails alone.
        lastWholeAt = t;
        if (t >= frameHoldUntil) frameRefusals = 0;
        return 'gap';
      }
      fr.fails++;
      fr.lastBad = keys;
      // Failing again while other frames drew whole since its last
      // failed draw began is this frame's own trouble (the source may no
      // longer have it): it gets a retry time of its own, and the rest
      // of the loop goes on. It keeps that retry time for as long as it
      // fails, also once the others are all in and nothing draws beside
      // it any more. Any other failure pauses the whole loop.
      var alone = fr.fails >= 2 && (lastWholeAt > fr.failedFrom || fr.retryAt > 0);
      fr.failedFrom = fr.startedAt;
      failFrame(fr);
      if (alone) {
        fr.retryAt = t + retryDelay(fr);
        return 'alone';
      }
      fr.retryAt = 0;
      return 'shared';
    }

    // Judge several frames in one pass, the ones seen failing before
    // first: what they teach about tiles that are gone for good spares
    // the others a pause. True when the whole loop should pause.
    function judgeAll(frames, t) {
      var shared = false;
      frames.slice().sort(function (a, b) {
        return (b.lastBad ? 1 : 0) - (a.lastBad ? 1 : 0);
      }).forEach(function (fr) {
        if (judgeFailed(fr, t) === 'shared') shared = true;
      });
      return shared;
    }

    // Settling runs from a timer of its own, never inside a Leaflet tile
    // event: taking a layer off the map in the middle of its own event
    // breaks the rest of that event.
    function queueSettle() {
      if (frameSettleTimer) return;
      frameSettleTimer = setTimeout(settleFrames, 0);
    }

    function settleFrames() {
      frameSettleTimer = null;
      if (tearingDown || !radarLayer) return;
      var settled = radarFrames.filter(function (fr) {
        return fr.state === 'loading' && fr.pending.size === 0;
      });
      if (!settled.length) return;
      var t = nowMs();
      // Whole frames first, so a frame that fails beside them is judged
      // against what the others just did.
      var whole = false;
      settled.forEach(function (fr) {
        if (fr.bad.size > 0) return;
        // Its holes filled: the same tiles may be back in the other frames.
        if (fr.gaps) deadTiles.clear();
        fr.state = 'ready';
        fr.fails = 0;
        fr.lastBad = null;
        fr.gaps = false;
        fr.retryAt = 0;
        fr.retries = 0;
        whole = true;
        if (fr.whole && fr.asked > 0) frameCost = fr.asked;
      });
      if (whole) {
        lastWholeAt = t;
        // The source is serving again: the next pause starts short.
        if (t >= frameHoldUntil) frameRefusals = 0;
      }
      var failing = settled.filter(function (fr) { return fr.bad.size > 0; });
      if (judgeAll(failing, t)) holdAfterFailure();
      updateNotice();
      if (radarFrames.length) showRadarFrame(radarCurrent);
      schedulePump(0);
    }

    function schedulePump(delay) {
      if (framePumpTimer) clearTimeout(framePumpTimer);
      framePumpTimer = setTimeout(pumpFrames, Math.max(0, delay || 0));
    }

    // Bring the loop onto the map: the frame on screen first, then the
    // others in playing order, a few at a time, each only when the budget
    // has room for it. Every frame that settles pumps again.
    function pumpFrames() {
      framePumpTimer = null;
      if (tearingDown || viewMoving || !radarLayer || !map.hasLayer(radarLayer) || !radarFrames.length) return;
      var t = nowMs();
      var anchorIdx = anchorFrame();
      var loading = 0;
      var soonest = Infinity; // until the first frame in flight would time out
      var late = [];
      radarFrames.forEach(function (fr) {
        if (fr.state !== 'loading') return;
        if (fr.pending.size === 0) { queueSettle(); return; }
        var quiet = t - fr.since;
        if (quiet >= FRAME_TIMEOUT_MS) {
          // Its tiles stopped answering: they count as failed where they
          // are, and the frame is judged like any other with failed
          // tiles. Every frame in that state is judged in this one pass,
          // under at most one pause.
          fr.pending.forEach(function (key, tile) {
            fr.good.delete(tile);
            fr.bad.set(tile, key);
          });
          fr.pending.clear();
          late.push(fr);
          return;
        }
        loading++;
        soonest = Math.min(soonest, FRAME_TIMEOUT_MS - quiet);
      });
      if (late.length) {
        if (judgeAll(late, t)) holdAfterFailure();
        updateNotice();
        showRadarFrame(radarCurrent);
      }
      // A frame whose tiles never answer fires no event, so the pump looks
      // again when the first one in flight would time out.
      var watch = soonest + 100;
      if (t < frameHoldUntil) {
        schedulePump(Math.min(frameHoldUntil - t, watch));
        return;
      }
      var cost = Math.min(frameCost || guessFrameCost(), tileBudget().burstMax);
      // The frame on screen first. Then two frames not yet tried for each
      // one to draw again, in playing order: a run of frames that keep
      // failing must not stand in front of frames that would load, and a
      // frame that failed still gets its second try early, which is how
      // the loop learns that a tile is gone for good.
      var anchor = radarFrames[anchorIdx];
      var queue = [];
      var untried = [];
      var retries = [];
      for (var i = 0; i < radarFrames.length; i++) {
        var cand = radarFrames[(anchorIdx + i) % radarFrames.length];
        var again = cand.state === 'failed' || (cand.state === 'ready' && cand.gaps);
        if (cand.state !== 'off' && !again) continue;
        if (again && cand.retryAt > t) {
          // Waiting for its own retry time.
          watch = Math.min(watch, cand.retryAt - t + 100);
          continue;
        }
        if (cand.gaps && cand === anchor && radarPlaying) {
          // A frame that plays with holes is not drawn again under the
          // viewer: it waits until the loop has moved on. With the loop
          // stopped by the viewer it never does, so then it is drawn again
          // where it is.
          watch = Math.min(watch, 5000);
          continue;
        }
        if (cand === anchor) queue.push(cand);
        else if (again) retries.push(cand);
        else untried.push(cand);
      }
      while (untried.length || retries.length) {
        if (untried.length) queue.push(untried.shift());
        if (untried.length) queue.push(untried.shift());
        if (retries.length) queue.push(retries.shift());
      }
      for (var q = 0; q < queue.length && loading < FRAMES_AT_ONCE; q++) {
        var fr = queue[q];
        // The frame on screen always loads; the rest of the loop waits for room.
        if (fr !== anchor && budgetRoom() < cost) {
          schedulePump(Math.min(budgetWait(cost), watch));
          return;
        }
        if (fr.state !== 'off' && fr.retryAt) fr.retries++;
        startFrame(fr);
        if (fr.pending.size > 0) {
          loading++;
          watch = Math.min(watch, FRAME_TIMEOUT_MS + 100);
        }
      }
      if (!framePumpTimer && isFinite(watch)) schedulePump(watch);
    }

    // A view change makes every frame on the map ask for tiles again, all
    // at once. When that does not fit the budget, only the frame on screen
    // stays with the map, and the pump brings the others back afterwards.
    //
    // How much room a change needs, in views of every frame on the map:
    // a zoom about one and a half (measured: Leaflet fetches for the
    // animation and again for where it ends), a pan about half (the
    // edges it uncovers), a resize one ('move' is its only event, and the
    // cost of a frame is guessed again from the new size). While a change
    // goes on, the loop is let go once the budget is spent.
    var VIEW_CHANGE_COST = { zoomstart: 1.5, movestart: 0.5, move: 1 };
    function onViewChange(e) {
      var starting = !viewMoving;
      viewMoving = true;
      if (framePumpTimer) { clearTimeout(framePumpTimer); framePumpTimer = null; }
      if (!radarLayer || !map.hasLayer(radarLayer) || !radarFrames.length) return;
      if (starting && e.type === 'move') frameCost = 0;
      var anchor = radarFrames[anchorFrame()];
      var held = 0;
      radarFrames.forEach(function (fr) {
        if (!radarLayer.hasLayer(fr.layer)) return;
        fr.whole = false; // what it asks for from here on is part of a view
        if (fr !== anchor) held++;
      });
      if (held === 0) return;
      var cost = frameCost || guessFrameCost();
      var views = e.type === 'zoomstart' ? VIEW_CHANGE_COST.zoomstart : starting ? VIEW_CHANGE_COST[e.type] : 0;
      var need = views ? Math.ceil((held + 1) * cost * views) : held + 1;
      if (budgetRoom() >= need) return;
      radarFrames.forEach(function (fr) {
        if (fr !== anchor && radarLayer.hasLayer(fr.layer)) dropFrame(fr);
      });
      paintTimeline();
    }
    map.on('movestart zoomstart move', onViewChange);
    map.on('moveend', function () {
      viewMoving = false;
      schedulePump(250);
    });

    if (radarLayer) {
      // While the layer is switched off its group holds no frame, so
      // switching it on asks for one frame first, not for the loop.
      radarLayer.on('remove', function () {
        if (tearingDown) return;
        radarFrames.forEach(dropFrame);
        updateNotice();
        if (radarFrames.length) showRadarFrame(radarCurrent);
        else paintTimeline();
      });
      radarLayer.on('add', function () {
        // Switched on during a pause, there is nothing to show yet: the
        // line under the map says why.
        updateNotice();
        if (radarFrames.length) showRadarFrame(radarCurrent);
        else paintTimeline();
        schedulePump(0);
      });

      // The loop timeline. It sits on the shell like the Layers chip, so
      // it never becomes part of the map's own subtree.
      var timelineShell = el.closest('.radar-map-shell');
      if (timelineShell) {
        var staleTimelines = timelineShell.querySelectorAll('.radar-timeline');
        for (var sti = 0; sti < staleTimelines.length; sti++) {
          staleTimelines[sti].parentNode.removeChild(staleTimelines[sti]);
        }
        timelineEl = document.createElement('div');
        timelineEl.className = 'radar-timeline';
        timelineEl.setAttribute('aria-hidden', 'true');
        timelineEl.hidden = true;
        timelineShell.appendChild(timelineEl);
        // Keeps a lane along the map's lower edge free of Leaflet's
        // corner controls, from the start, so nothing jumps when the
        // timeline appears.
        timelineShell.classList.add('has-timeline');
      }
    }

    // One mark per frame of the loop: short while a frame is still on its
    // way, taller once it has arrived, tallest for the one on screen,
    // dashed for a forecast frame. The time beside the play button says
    // the same in words, so this is hidden from assistive tech.
    function paintTimeline() {
      if (!timelineEl) return;
      var total = totalFrames();
      var on = !!(radarLayer && map.hasLayer(radarLayer)) && total > 1;
      timelineEl.hidden = !on;
      if (!on) return;
      while (timelineEl.children.length > total) timelineEl.removeChild(timelineEl.lastChild);
      while (timelineEl.children.length < total) {
        var seg = document.createElement('span');
        seg.className = 'radar-timeline__seg';
        timelineEl.appendChild(seg);
      }
      for (var i = 0; i < total; i++) {
        var mark = timelineEl.children[i];
        mark.classList.toggle('is-forecast', i >= radarPastCount);
        mark.classList.toggle('is-ready', frameDisplayable(i));
        mark.classList.toggle('is-current', i === radarCurrent);
      }
    }

    // The scrubber spans observed RainViewer frames (indices 0 ..
    // radarFrames.length-1, the last being "now") and, when the forecast
    // layer is on, the Open-Meteo precip overlays appended after them.
    function clockLabel(epochS) {
      return new Date(epochS * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    }

    // The newest observed frame is "now" while it is at most this old. Both
    // sources publish one every ten minutes.
    var NOW_MAX_S = 20 * 60;
    function ageS(epochS) {
      return Date.now() / 1000 - epochS;
    }
    function observedTag(epochS) {
      var age = ageS(epochS);
      if (age <= NOW_MAX_S) return ' (now)';
      if (age < 3600) return ' (' + Math.floor(age / 60) + ' min ago)';
      return ' (' + Math.floor(age / 3600) + ' h ago)';
    }
    function forecastTag(epochS) {
      // The list of a silent source names forecast frames whose time is past.
      var lead = Math.round(-ageS(epochS) / 60);
      return lead > 0 ? ' (+' + lead + 'm forecast)' : ' (forecast)';
    }

    // Added to the time line while the loop has grown old because its source
    // is silent. It stands in for the notice of failing tiles: they fail for
    // the same reason, and this one says which.
    function sourceNotice() {
      var newest = radarFrames[radarPastCount - 1];
      return sourceSilent && map.hasLayer(radarLayer) && ageS(newest.time) > NOW_MAX_S
        ? ' · the radar source is not answering' : '';
    }

    // Added to the time line while a grid on screen has points the model
    // gave no value for. The grid spans the view it was fetched for.
    function gapNotice(what) {
      return ' · the ' + what + ' has no data for part of this view';
    }
    function windNotice() {
      return windGap && map.hasLayer(windGroup) ? gapNotice('wind') : '';
    }

    // What the time line says while this frame is on screen.
    function frameText(idx) {
      if (idx < radarFrames.length) {
        var f = radarFrames[idx];
        var tag = '';
        if (idx === radarPastCount - 1) tag = observedTag(f.time);
        else if (idx >= radarPastCount) tag = forecastTag(f.time);
        return clockLabel(f.time) + tag + radarProviderStatus +
          (sourceNotice() || radarNotice) + windNotice();
      }
      var pf = precipOverlays[idx - radarFrames.length];
      return clockLabel(pf.time) + ' (+' + pf.lead_min + 'm forecast)' +
        (pf.gap ? gapNotice('forecast') : '') + windNotice();
    }

    // The text is longer on some frames than on others, so in a narrow card
    // it wrapped to one more line for part of every loop, and the row grew and
    // shrank with it. The longest text of the loop holds the room for all of
    // them (.radar-time in _controls.scss draws it unseen).
    function writeTimeLine(text) {
      var timeEl = document.getElementById('radar-time');
      if (!timeEl) return;
      var longest = text;
      for (var i = 0; i < totalFrames(); i++) {
        var other = frameText(i);
        if (other.length > longest.length) longest = other;
      }
      timeEl.textContent = text;
      timeEl.dataset.longest = longest;
    }

    function showRadarFrame(idx) {
      var tileN = radarFrames.length; // observed + any radar nowcast tiles
      var timeEl = document.getElementById('radar-time');
      if (timeEl && activeRadarProvider) timeEl.dataset.provider = activeRadarProvider.id;
      if (idx < tileN) {
        // A radar tile: observed, or a real nowcast past radarPastCount.
        var visibleOp = rvOpacityForZoom(map.getZoom());
        radarFrames.forEach(function (fr, i) {
          fr.layer.setOpacity(i === idx ? visibleOp : 0);
        });
        precipOverlays.forEach(function (p) { if (p.overlay) p.overlay.setOpacity(0); });
      } else {
        // Open-Meteo model overlay (where the provider has no radar
        // nowcast); its color already carries per-pixel transparency.
        var pidx = idx - tileN;
        radarFrames.forEach(function (fr) { fr.layer.setOpacity(0); });
        precipOverlays.forEach(function (p, i) {
          if (p.overlay) p.overlay.setOpacity(i === pidx ? 1 : 0);
        });
      }
      if (idx < totalFrames()) writeTimeLine(frameText(idx));
      paintTimeline();
    }

    function radarTick() {
      var total = totalFrames();
      if (!radarPlaying || total === 0) return;
      // Step to the next frame that has arrived; stay put when none has.
      for (var step = 1; step < total; step++) {
        var cand = (radarCurrent + step) % total;
        if (frameDisplayable(cand)) {
          radarCurrent = cand;
          showRadarFrame(radarCurrent);
          break;
        }
      }
      radarTimer = animationTimer = setTimeout(radarTick, 600);
    }

    // A silent source's loop, too old for its newest frame to be "now". It
    // plays only when no other source has a newer one.
    function isOldLoop(result) {
      var past = result.data.radar.past;
      return result.silent && ageS(past[past.length - 1].time) > NOW_MAX_S;
    }

    // The loop of the first of these sources that has one. Only configured
    // or recommended providers participate. A denied or quiet preferred
    // endpoint must not blank the animation while a listed backup is usable;
    // regional WMS layers remain independent throughout.
    function loadRainViewer(candidates) {
      function load(provider, local) {
        var abort = new AbortController();
        var timer = setTimeout(function () { abort.abort(); }, 8000);
        var url = local ? localPrefix + '/frames/' + provider.id : provider.url;
        var answeredAt = NaN;
        var silent = false;
        return fetch(url, { signal: abort.signal, cache: 'no-cache' })
          .then(function (r) {
            if (!r.ok) throw new Error('HTTP ' + r.status);
            if (local) {
              answeredAt = Date.parse(r.headers.get('date'));
              silent = r.headers.get('x-localsky-source') === 'silent';
            }
            return r.json();
          })
          .then(function (data) {
            // The tiles' address: the source's own host, or exactly the
            // route this page was given.
            var hostOk = data && typeof data.host === 'string' && (local
              ? data.host === localPrefix + '/tiles/' + provider.id
              : data.host.startsWith('https://'));
            if (!hostOk ||
                !data.radar || !Array.isArray(data.radar.past) || !data.radar.past.length ||
                !data.radar.past.every(function (f) { return Number.isFinite(f.time) && typeof f.path === 'string' && f.path.startsWith('/v2/radar/'); })) {
              throw new Error('Incomplete radar frame metadata');
            }
            if (local) localListAt = answeredAt;
            return { data: data, provider: provider, local: local, silent: silent };
          })
          .finally(function () { clearTimeout(timer); });
      }
      function listOf(provider) {
        var direct = !localPrefix || isDirect(provider.id);
        if (isOurs(provider)) {
          return direct ? Promise.reject(new Error('Not drawn here')) : load(provider, true);
        }
        if (direct) return load(provider, false);
        return load(provider, true).catch(function () {
          return load(provider, false).then(function (result) {
            // LocalSky has no list, or none for this browser, and the
            // source does: go on without it for now. With both silent the
            // source is down, and LocalSky is asked first again next time.
            directSources[provider.id] = nowMs() + LOCAL_RETRY_MS;
            return result;
          });
        });
      }
      function attempt(index, old) {
        if (index >= candidates.length) {
          return old ? Promise.resolve(old) : Promise.reject(new Error('No radar provider answered'));
        }
        return listOf(candidates[index]).then(function (result) {
          return isOldLoop(result) ? attempt(index + 1, old || result) : result;
        }, function () {
          return attempt(index + 1, old);
        });
      }
      return attempt(0, null);
    }

    // (Re)build the observed RainViewer frame set (history through now)
    // from the cached weather-maps.json payload. The Open-Meteo forecast
    // frames are appended virtually at animation time (see precipOverlays
    // + totalFrames), so they are not part of radarFrames.
    function rebuildRadarFrames(data) {
      lastRadarData = data;
      var host = data.host;
      var past = (data.radar && data.radar.past) || [];
      var nowcast = (data.radar && data.radar.nowcast) || [];
      radarPastCount = past.length;
      // Real radar nowcast tiles (e.g. LibreWXR) extend the loop into the
      // future when the forecast layer is on. A provider with an empty
      // nowcast (RainViewer) falls back to the Open-Meteo model overlays
      // built in refreshPrecip.
      var forecastOn = !!(precipGroup && map.hasLayer(precipGroup));
      var metas = forecastOn && nowcast.length ? past.concat(nowcast) : past.slice();

      // A refresh usually adds one frame and drops one. The frames that
      // did not change keep their layer, so nothing is asked for twice.
      var prior = {};
      radarFrames.forEach(function (fr) { prior[fr.key] = fr; });
      radarFrames = metas.map(function (meta) {
        var kept = prior[host + meta.path];
        if (!kept) return buildFrame(host, meta);
        delete prior[kept.key];
        kept.time = meta.time;
        return kept;
      });
      Object.keys(prior).forEach(function (key) { dropFrame(prior[key]); });

      radarCurrent = Math.max(0, radarPastCount - 1);
      updateNotice();
      showRadarFrame(radarCurrent);
      if (radarTimer) clearTimeout(radarTimer);
      if (radarPlaying) radarTimer = animationTimer = setTimeout(radarTick, 1500);
      // The pump puts the frame on screen on the map first, then the rest,
      // and does nothing while the layer is switched off.
      schedulePump(0);
    }

    // ---------- Feature: Open-Meteo precipitation forecast ----------
    //
    // Replaces the old RainViewer nowcast (whose key-free array was always
    // empty). A toggle group that, when enabled, fetches a short-range
    // precip grid for the viewport and renders each 15-minute step as an
    // interpolated heatmap image overlay. Those overlays extend the radar
    // scrubber into the future: the loop runs observed RainViewer frames
    // through "now", then the forecast frames tagged "(+Nm forecast)".
    // Lazy (nothing fetched while off), with a debounced moveend refetch,
    // same discipline as the wind layer.

    var precipDesc = featureById('precip_forecast');
    var precipGroup = precipDesc ? L.layerGroup() : null;

    function precipActive() {
      return !!(precipGroup && map.hasLayer(precipGroup) && precipOverlays.length > 0);
    }
    function totalFrames() {
      return radarFrames.length + (precipActive() ? precipOverlays.length : 0);
    }

    // mm-per-15min to an absolute precip color (so intensity reads the
    // same regardless of the day). Below trace returns fully transparent;
    // alpha is baked in so the basemap shows through.
    function precipColor(mm) {
      if (!(mm > 0.1)) return [0, 0, 0, 0];
      var stops = [
        [0.1, 155, 227, 255],
        [0.5, 74, 163, 255],
        [1.0, 46, 224, 106],
        [2.5, 232, 226, 58],
        [5.0, 240, 146, 42],
        [10.0, 232, 65, 58],
        [20.0, 178, 30, 122],
      ];
      var a = 165;
      if (mm <= stops[0][0]) return [stops[0][1], stops[0][2], stops[0][3], a];
      for (var i = 1; i < stops.length; i++) {
        if (mm <= stops[i][0]) {
          var t = (mm - stops[i - 1][0]) / (stops[i][0] - stops[i - 1][0]);
          return [
            Math.round(stops[i - 1][1] + t * (stops[i][1] - stops[i - 1][1])),
            Math.round(stops[i - 1][2] + t * (stops[i][2] - stops[i - 1][2])),
            Math.round(stops[i - 1][3] + t * (stops[i][3] - stops[i - 1][3])),
            a,
          ];
        }
      }
      var last = stops[stops.length - 1];
      return [last[1], last[2], last[3], a];
    }

    // Bilinear sample of a row-major grid (cols x rows, row 0 = north).
    // A corner without a value (null) is left out and the known corners
    // share its weight; null when none of the four has a value.
    function precipSample(values, cols, rows, gx, gy) {
      var x0 = Math.max(0, Math.min(cols - 2, Math.floor(gx)));
      var y0 = Math.max(0, Math.min(rows - 2, Math.floor(gy)));
      var x1 = Math.min(cols - 1, x0 + 1), y1 = Math.min(rows - 1, y0 + 1);
      var fx = gx - x0, fy = gy - y0;
      var sum = 0, known = 0;
      function corner(x, y, weight) {
        var v = values[y * cols + x];
        if (typeof v !== 'number') return;
        // Never quite zero, so a pixel right on a missing point still
        // takes the value of the known corners.
        weight += 1e-9;
        sum += v * weight;
        known += weight;
      }
      corner(x0, y0, (1 - fx) * (1 - fy));
      corner(x1, y0, fx * (1 - fy));
      corner(x0, y1, (1 - fx) * fy);
      corner(x1, y1, fx * fy);
      return known ? sum / known : null;
    }

    function renderPrecipCanvas(values, cols, rows) {
      var W = 160, H = 160;
      var canvas = document.createElement('canvas');
      canvas.width = W;
      canvas.height = H;
      var ctx = canvas.getContext('2d');
      var img = ctx.createImageData(W, H);
      for (var y = 0; y < H; y++) {
        var gy = (y / (H - 1)) * (rows - 1);
        for (var x = 0; x < W; x++) {
          var gx = (x / (W - 1)) * (cols - 1);
          var c = precipColor(precipSample(values, cols, rows, gx, gy));
          var o = (y * W + x) * 4;
          img.data[o] = c[0];
          img.data[o + 1] = c[1];
          img.data[o + 2] = c[2];
          img.data[o + 3] = c[3];
        }
      }
      ctx.putImageData(img, 0, 0);
      return canvas;
    }

    function precipUrl() {
      var b = map.getBounds();
      var minLat = Math.max(-85, Math.min(85, b.getSouth()));
      var maxLat = Math.max(-85, Math.min(85, b.getNorth()));
      var minLon = Math.max(-180, Math.min(180, b.getWest()));
      var maxLon = Math.max(-180, Math.min(180, b.getEast()));
      if (!(maxLat > minLat && maxLon > minLon)) return null;
      var base = (precipDesc.endpoints && precipDesc.endpoints[0]) || PRECIP_URL;
      return base + '?bbox=' +
        [minLon, minLat, maxLon, maxLat]
          .map(function (v) { return v.toFixed(2); })
          .join(',');
    }

    function refreshPrecip() {
      if (!precipGroup || !map.hasLayer(precipGroup)) return;
      // If the active radar provider already supplies real nowcast tiles
      // (LibreWXR), those carry the forecast through the scrubber; skip
      // the model overlay so the forecast is not rendered twice.
      if (lastRadarData && lastRadarData.radar && (lastRadarData.radar.nowcast || []).length) {
        precipGroup.clearLayers();
        precipOverlays = [];
        return;
      }
      var url = precipUrl();
      if (!url) return;
      var seq = ++precipFetchSeq;
      fetch(url)
        .then(function (r) { if (!r.ok) throw new Error('HTTP ' + r.status); return r.json(); })
        .then(function (data) {
          if (seq !== precipFetchSeq || tearingDown) return;
          precipGroup.clearLayers();
          precipOverlays = [];
          var frames = (data && data.frames) || [];
          var cols = (data && data.cols) || 8;
          var rows = (data && data.rows) || 8;
          if (frames.length && data.bounds) {
            var bnds = [
              [data.bounds.south, data.bounds.west],
              [data.bounds.north, data.bounds.east],
            ];
            frames.forEach(function (fr) {
              var canvas = renderPrecipCanvas(fr.values || [], cols, rows);
              var ov = L.imageOverlay(canvas.toDataURL(), bnds, {
                opacity: 0,
                interactive: false,
                attribution: precipDesc.attribution || 'Open-Meteo',
              });
              precipGroup.addLayer(ov);
              precipOverlays.push({
                time: fr.time, lead_min: fr.lead_min, overlay: ov,
                gap: (fr.values || []).some(function (v) { return v === null; }),
              });
            });
          }
          if (radarCurrent >= totalFrames()) radarCurrent = Math.max(0, radarPastCount - 1);
          showRadarFrame(radarCurrent);
        })
        .catch(function (e) { warnOnce('precip', 'Precip forecast fetch failed', e); });
    }

    // ---------- Feature: NWS active alerts ----------
    //
    // Severity-filtered alert polygons, refreshed every 2 minutes while
    // visible. Many NWS alerts are zone-coded with null geometry; only
    // polygon-bearing features are drawn. Popup carries event + headline.

    var warningsDesc = featureById('warnings_us');
    var warningsGroup = warningsDesc ? L.layerGroup() : null;

    function alertStyle(feature) {
      var sev = (feature.properties && feature.properties.severity) || 'Unknown';
      var color = SEVERITY_COLORS[sev] || SEVERITY_COLORS.Unknown;
      return { color: color, weight: 1.4, fillColor: color, fillOpacity: 0.18 };
    }

    function refreshWarnings() {
      if (!warningsGroup || !map.hasLayer(warningsGroup)) return;
      fetch(warningsDesc.endpoints[0] || NWS_ALERTS_URL, {
        headers: {
          Accept: 'application/geo+json',
          'User-Agent': NWS_USER_AGENT,
        },
      })
        .then(function (r) { return r.json(); })
        .then(function (geo) {
          if (!geo || !Array.isArray(geo.features)) return;
          warningsGroup.clearLayers();
          L.geoJSON(geo, {
            filter: function (f) { return !!f.geometry; },
            style: alertStyle,
            attribution: warningsDesc.attribution || 'NOAA/NWS',
            onEachFeature: function (f, layer) {
              var p = f.properties || {};
              layer.bindPopup(
                '<strong>' + escHtml(p.event || 'Alert') + '</strong><br>' +
                escHtml(p.headline || '')
              );
            },
          }).addTo(warningsGroup);
        })
        .catch(function (e) { warnOnce('nws-alerts', 'NWS alerts fetch failed', e); });
    }

    // ---------- Feature: tropical cyclones (all basins) ----------
    //
    // ONE fetch per refresh against LocalSky's own normalized endpoint
    // (TROPICAL_URL above); the same code path serves every basin. The
    // descriptor's endpoints list documents the upstream agency feeds
    // (home basin first) and is deliberately NOT fetched from here: the
    // raw feeds are not browser-friendly, so normalization lives on the
    // server and this layer stays dumb. Geometry type decides rendering:
    //
    //   Polygon / MultiPolygon        forecast cone (translucent fill;
    //                                 only where the agency provides one)
    //   LineString / MultiLineString  track polyline
    //   Point                         storm position marker, tooltip
    //                                 built from the term-aware
    //                                 properties the normalizer attaches
    //                                 (term/name/agency/intensity_kt),
    //                                 e.g. "Typhoon NANMADOL (JMA)"
    //
    // Cones draw first, then tracks, then markers, so positions stay on
    // top. A quiet planet (zero features) renders nothing at all,
    // silently; a failed fetch warns once and keeps whatever is already
    // drawn. 15-minute cadence: advisories move slowly.

    var hurricanesDesc = featureById('hurricanes');
    var hurricanesGroup = hurricanesDesc ? L.layerGroup() : null;

    // "Typhoon NANMADOL (JMA) · 85 kt", degrading gracefully when the
    // normalizer had no term/agency/intensity_kt for a storm. The
    // server sends terms lowercase ("typhoon"); capitalize for display.
    // escHtml because bindTooltip interprets its string as HTML.
    function stormTooltip(p) {
      p = p || {};
      var term = p.term ? p.term.charAt(0).toUpperCase() + p.term.slice(1) + ' ' : '';
      var label = term + (p.name || 'Storm');
      if (p.agency) label += ' (' + p.agency + ')';
      var kt = Number(p.intensity_kt);
      if (isFinite(kt) && kt > 0) label += ' · ' + Math.round(kt) + ' kt';
      return escHtml(label);
    }

    function refreshHurricanes() {
      if (!hurricanesGroup || !map.hasLayer(hurricanesGroup)) return;
      // endpoints[0] is the normalizer per the descriptor contract; the
      // constant covers descriptors that arrive without endpoints
      // (windgrid precedent).
      var url = (hurricanesDesc.endpoints && hurricanesDesc.endpoints[0]) || TROPICAL_URL;
      fetch(url)
        .then(function (r) {
          if (!r.ok) throw new Error('HTTP ' + r.status);
          return r.json();
        })
        .then(function (geo) {
          if (tearingDown) return;
          if (!geo || !Array.isArray(geo.features)) return;
          // An all-agencies-down sweep is served (never cached) as an
          // empty collection whose sources are all ok:false; that is a
          // dead feed, not a quiet globe, so keep whatever is already
          // drawn instead of clearing good storms.
          var srcs = Array.isArray(geo.sources) ? geo.sources : [];
          if (srcs.length && !srcs.some(function (s) { return s && s.ok; })) {
            warnOnce('tropical', 'Tropical cyclone feed: all upstream agencies down');
            return;
          }
          hurricanesGroup.clearLayers();
          var attribution = hurricanesDesc.attribution || 'NOAA NHC/CPHC · JMA · BOM · JTWC';
          var cones = [];
          var tracks = [];
          var points = [];
          geo.features.forEach(function (f) {
            var t = (f && f.geometry && f.geometry.type) || '';
            if (t === 'Polygon' || t === 'MultiPolygon') cones.push(f);
            else if (t === 'LineString' || t === 'MultiLineString') tracks.push(f);
            else if (t === 'Point' || t === 'MultiPoint') points.push(f);
          });
          if (cones.length) {
            L.geoJSON({ type: 'FeatureCollection', features: cones }, {
              style: { color: '#ff6b81', weight: 1, fillColor: '#ff6b81', fillOpacity: 0.12 },
              attribution: attribution,
            }).addTo(hurricanesGroup);
          }
          if (tracks.length) {
            L.geoJSON({ type: 'FeatureCollection', features: tracks }, {
              style: { color: '#ff6b81', weight: 2 },
              attribution: attribution,
            }).addTo(hurricanesGroup);
          }
          if (points.length) {
            L.geoJSON({ type: 'FeatureCollection', features: points }, {
              pointToLayer: function (f, latlng) {
                return L.circleMarker(latlng, {
                  radius: 6,
                  color: '#ff4757',
                  fillColor: '#ff4757',
                  fillOpacity: 0.9,
                  weight: 2,
                  attribution: attribution,
                }).bindTooltip(stormTooltip(f.properties), { direction: 'top' });
              },
              attribution: attribution,
            }).addTo(hurricanesGroup);
          }
        })
        .catch(function (e) { warnOnce('tropical', 'Tropical cyclone feed fetch failed', e); });
    }

    // ---------- Feature: lightning strikes ----------
    //
    // Two render modes, decided per strike by what the snapshot reports:
    //
    //   ring  Tempest reports distance-to-strike but not bearing, so the
    //         strike draws as a pulsing ring at the reported radius
    //         around the station.
    //   dot   Blitzortung community strikes (opt-in server source) carry
    //         real lat/lon, so they draw as small positioned markers
    //         that fade as they age toward the 1-hour prune line.
    //
    // Both ride the same snapshot array (lightning_recent); the server
    // tags each strike with `source` ("tempest" / "blitzortung").
    // Strikes missing the tag (older server) are inferred from shape:
    // lat/lon present means blitzortung. Per-marker Leaflet attribution
    // makes the credit line track what is actually on screen; the
    // CC BY-SA credit is mandatory under Blitzortung's terms whenever
    // their strikes are shown.

    var lightningDesc = featureById('lightning_tempest');
    var strikeLayer = lightningDesc ? L.layerGroup() : null;
    // key -> { layer, point } for every strike currently drawn, so dots
    // can be re-faded each poll and aged-out strikes removed one by one
    // instead of nuking the whole group.
    var strikeEntries = {};
    // Fingerprint of the last contributing-source set ('t', 'b', 'tb',
    // or ''), so the legend only rewrites when the networks change.
    var strikeSourceKey = null;

    var TEMPEST_STRIKE_ATTR = 'Lightning: Tempest (local station)';
    var BLITZ_STRIKE_ATTR =
      'Lightning data: <a href="https://www.blitzortung.org/" target="_blank" rel="noopener">Blitzortung.org</a> contributors, CC BY-SA 4.0';

    function strikeRadiusMeters(distanceMi) {
      return Math.max(distanceMi, 0.1) * 1609.34;
    }

    // Subtle age fade for positioned dots: near full strength when
    // fresh, dim but still readable at the 1-hour prune line.
    function dotOpacityForAge(ageMin) {
      var t = Math.max(0, Math.min(1, ageMin / 60));
      return 0.9 - t * 0.65;
    }

    function strikeSource(s, hasPos) {
      if (s.source === 'blitzortung' || s.source === 'tempest') return s.source;
      return hasPos ? 'blitzortung' : 'tempest';
    }

    // Source-aware legend copy. The drawer row's name stays the
    // catalog's generic short label; the row's legend expander is ours
    // and tracks the networks that actually contributed.
    function lightningLegendLabel(sources) {
      if (sources.tempest && sources.blitzortung) {
        return 'Lightning (Tempest station + Blitzortung community network)';
      }
      if (sources.blitzortung) return 'Lightning (Blitzortung community network)';
      if (sources.tempest) return 'Lightning (Tempest station)';
      return lightningDesc ? lightningDesc.label : 'Lightning strikes';
    }

    function lightningLegendText(sources) {
      var ringText = 'Yellow ring = Tempest strike at the reported ' +
        'distance (Tempest gives no bearing).';
      var dotText = 'Yellow dot = Blitzortung community strike at its ' +
        'true position, fading with age. Data: Blitzortung.org ' +
        'contributors, CC BY-SA 4.0.';
      if (sources.tempest && sources.blitzortung) {
        return ringText + ' ' + dotText;
      }
      if (sources.blitzortung) return dotText;
      if (sources.tempest) return ringText;
      // No strikes buffered yet: describe both possible renderings.
      return 'Tempest strikes draw as distance rings around the station ' +
        '(distance, no bearing); Blitzortung community strikes, when ' +
        'that source is enabled, draw as positioned dots that fade ' +
        'with age.';
    }

    // Rewrite the lightning legend block in place when the contributing
    // networks change (legend expanders carry a data-legend-id; see the
    // Layers drawer below). The block is in the DOM whether collapsed
    // or expanded, so the rewrite always lands; missing DOM is a clean
    // no-op. textContent keeps this injection-safe without escaping.
    function updateLightningLegend(sources) {
      var row = document.querySelector(
        '.radar-drawer-legend[data-legend-id="lightning_tempest"]'
      );
      if (!row) return;
      var strongEl = row.querySelector('strong');
      var spanEl = row.querySelector('span');
      if (strongEl) strongEl.textContent = lightningLegendLabel(sources);
      if (spanEl) spanEl.textContent = lightningLegendText(sources);
    }

    // In the unit this device reads distances in, which the page writes on the
    // map (radar.rs).
    function strikeDistance(km) {
      return el.dataset.distanceUnit === 'km'
        ? km.toFixed(1) + ' km'
        : (km * 0.621371).toFixed(1) + ' mi';
    }

    function addStrikeRing(s) {
      var miles = s.distance_km * 0.621371;
      var ring = L.circle([lat, lon], {
        radius: strikeRadiusMeters(miles),
        color: '#ffe066',
        weight: 1.4,
        fill: false,
        opacity: 0.0,
        attribution: TEMPEST_STRIKE_ATTR,
      }).addTo(strikeLayer);
      // Pulse-in then settle.
      var t0 = Date.now();
      var pulse = setInterval(function () {
        var age = (Date.now() - t0) / 1500;
        if (age >= 1) {
          ring.setStyle({ opacity: 0.55 });
          clearInterval(pulse);
        } else {
          ring.setStyle({ opacity: 0.85 - age * 0.3 });
        }
      }, 60);
      // Asked for each time it opens, so it follows a change of the units.
      ring.bindTooltip(
        function () {
          return strikeDistance(s.distance_km) + ' · ' +
            new Date(s.time_epoch * 1000).toLocaleTimeString() +
            ' · Tempest station';
        },
        { sticky: true }
      );
      return ring;
    }

    function addStrikeDot(s, ageMin) {
      var settled = dotOpacityForAge(ageMin);
      var dot = L.circleMarker([s.lat, s.lon], {
        radius: 4,
        color: '#ffe066',
        weight: 1,
        fillColor: '#ffe066',
        opacity: settled,
        fillOpacity: settled,
        attribution: BLITZ_STRIKE_ATTR,
      }).addTo(strikeLayer);
      dot.bindTooltip(
        new Date(s.time_epoch * 1000).toLocaleTimeString() +
          ' · Blitzortung community',
        { sticky: true }
      );
      // Flash-in only for strikes that are actually fresh: the first
      // poll can hydrate hundreds of buffered strikes at once, and
      // pulsing them all would just spawn a pile of pointless timers.
      if (ageMin < 2) {
        var t0 = Date.now();
        var pulse = setInterval(function () {
          var p = (Date.now() - t0) / 1200;
          if (p >= 1) {
            dot.setRadius(4);
            dot.setStyle({ opacity: settled, fillOpacity: settled });
            clearInterval(pulse);
          } else {
            var o = 1 - p * (1 - settled);
            dot.setRadius(4 + 3 * (1 - p));
            dot.setStyle({ opacity: o, fillOpacity: o });
          }
        }, 60);
      }
      return dot;
    }

    function refreshStrikes() {
      if (!strikeLayer) return;
      fetch('/api/snapshot')
        .then(function (r) { return r.json(); })
        .then(function (snap) {
          var strikes = snap.lightning_recent || [];
          var seen = new Set();
          var sources = { tempest: false, blitzortung: false };
          var nowSec = Date.now() / 1000;
          strikes.forEach(function (s) {
            var hasPos = isFinite(s.lat) && isFinite(s.lon);
            var source = strikeSource(s, hasPos);
            sources[source] = true;
            var key = source + '_' + s.time_epoch + '_' +
              (hasPos ? s.lat + '_' + s.lon : s.distance_km);
            seen.add(key);
            var ageMin = Math.max(0, (nowSec - s.time_epoch) / 60);
            var entry = strikeEntries[key];
            if (entry) {
              // Re-fade existing dots on every poll so the age fade
              // stays honest between strikes; rings keep their settled
              // opacity.
              if (entry.point) {
                var o = dotOpacityForAge(ageMin);
                entry.layer.setStyle({ opacity: o, fillOpacity: o });
              }
              return;
            }
            strikeEntries[key] = (hasPos && source === 'blitzortung')
              ? { layer: addStrikeDot(s, ageMin), point: true }
              : { layer: addStrikeRing(s), point: false };
          });
          // Drop markers for strikes that aged out of the snapshot
          // buffer (server prunes at 1 hour).
          Object.keys(strikeEntries).forEach(function (k) {
            if (!seen.has(k)) {
              strikeLayer.removeLayer(strikeEntries[k].layer);
              delete strikeEntries[k];
            }
          });
          var srcKey = (sources.tempest ? 't' : '') +
            (sources.blitzortung ? 'b' : '');
          if (srcKey !== strikeSourceKey) {
            strikeSourceKey = srcKey;
            updateLightningLegend(sources);
          }
        })
        .catch(function () {});
    }

    // ---------- Feature: Open-Meteo wind flow ----------
    //
    // Animated particle wind via leaflet-velocity (vendored at
    // /vendor/leaflet-velocity.min.js, loaded after Leaflet in the SSR
    // shell). The toggle handle is an empty group (same virtual-group
    // pattern) so the menu/chips/persistence machinery stays uniform; the real
    // L.velocityLayer is built lazily inside it on the first enable, so
    // no windgrid request leaves the browser while the layer is off. The
    // grid tracks the viewport: debounced moveend refetch while visible,
    // plus a 15-minute timer so the current-hour sample doesn't go stale
    // on an idle map. If the vendored script failed to load (no
    // L.velocityLayer), the feature is skipped entirely: no menu entry,
    // no errors, the rest of the map is untouched.

    var windDesc = featureById('wind');
    var windGroup = (windDesc && typeof L.velocityLayer === 'function')
      ? L.layerGroup()
      : null;
    var windVelocity = null;  // the real L.velocityLayer, built on first data
    var windFetchSeq = 0;     // drops out-of-order responses after a pan
    var windGap = false;      // the grid on screen has points without a value

    function windGridUrl() {
      // Round to 2 decimals so small pans land on the same server cache
      // entry, and clamp to plausible degrees (worldCopyJump can hand
      // back longitudes past the antimeridian; the server 400s those).
      var b = map.getBounds();
      var minLat = Math.max(-85, Math.min(85, b.getSouth()));
      var maxLat = Math.max(-85, Math.min(85, b.getNorth()));
      var minLon = Math.max(-180, Math.min(180, b.getWest()));
      var maxLon = Math.max(-180, Math.min(180, b.getEast()));
      // Degenerate after clamping (e.g. a fully wrapped view): skip the
      // round trip rather than burn the warnOnce on a known 400.
      if (!(maxLat > minLat && maxLon > minLon)) return null;
      var base = (windDesc.endpoints && windDesc.endpoints[0]) || WINDGRID_URL;
      return base + '?bbox=' +
        [minLon, minLat, maxLon, maxLat]
          .map(function (v) { return v.toFixed(2); })
          .join(',');
    }

    function refreshWind() {
      if (!windGroup || !map.hasLayer(windGroup)) return;
      var url = windGridUrl();
      if (!url) return;
      var seq = ++windFetchSeq;
      fetch(url)
        .then(function (r) {
          if (!r.ok) throw new Error('HTTP ' + r.status);
          return r.json();
        })
        .then(function (data) {
          // A newer fetch superseded this one, or the map is mid
          // route-swap teardown: either way, don't touch layers.
          if (seq !== windFetchSeq || tearingDown) return;
          if (!Array.isArray(data) || data.length < 2 || !data[0] || !data[0].header) return;
          // leaflet-velocity multiplies the two components as they are, and
          // null counts as 0 there: calm. NaN carries through instead, and
          // it draws no particle in a cell with such a corner.
          windGap = false;
          data.forEach(function (rec) {
            rec.data = rec.data.map(function (v) {
              if (v !== null) return v;
              windGap = true;
              return NaN;
            });
          });
          if (totalFrames()) showRadarFrame(radarCurrent);
          if (windVelocity) {
            windVelocity.setData(data);
            return;
          }
          windVelocity = L.velocityLayer({
            data: data,
            // velocityScale 0.01 is 2x the library default (0.005, which
            // was tuned for whole-globe demos and reads near-static at
            // the regional zooms this map lives at). maxVelocity 15 m/s
            // saturates the color ramp around strong-breeze rather than
            // hurricane scale, so ordinary days still show contrast.
            velocityScale: 0.01,
            minVelocity: 0,
            maxVelocity: 15,
            // No mouseover speed readout: its control defaults to the
            // bottom-left corner the legend + attribution already use.
            displayValues: false,
            attribution: windDesc.attribution || 'Open-Meteo',
          });
          windGroup.addLayer(windVelocity);
        })
        .catch(function (e) { warnOnce('windgrid', 'Wind grid fetch failed', e); });
    }

    if (windGroup) {
      // Viewport changed: refetch for the new bounds, debounced 2s so a
      // pan gesture's intermediate moveends collapse into one request.
      // refreshWind no-ops while the layer is hidden, so a stray timer
      // after toggling off costs nothing and needs no cancellation here.
      map.on('moveend', function () {
        if (!map.hasLayer(windGroup)) return;
        if (windMoveTimer) clearTimeout(windMoveTimer);
        windMoveTimer = setTimeout(refreshWind, 2000);
      });
    }

    if (precipGroup) {
      // Forecast tracks the viewport too: debounced refetch so panning
      // re-samples the grid for the new bounds.
      map.on('moveend', function () {
        if (!map.hasLayer(precipGroup)) return;
        if (precipMoveTimer) clearTimeout(precipMoveTimer);
        precipMoveTimer = setTimeout(refreshPrecip, 2000);
      });
    }

    // ---------- Layer toggles: the Layers drawer ----------
    //
    // The overlay list is generated from the descriptor arrays: providers
    // first (catalog order, drawer group "imagery"), then features
    // (group "overlays"). The drawer is built from this one list, and
    // persistence speaks descriptor ids so display labels can be
    // reworded freely without invalidating stored prefs.

    var overlayDefs = [];
    if (radarLayer) {
      overlayDefs.push({ id: rainviewerDesc.id, label: rainviewerDesc.label, layer: radarLayer, desc: rainviewerDesc, group: 'imagery' });
    }
    wmsProviders.forEach(function (p) {
      overlayDefs.push({ id: p.desc.id, label: p.desc.label, layer: p.layer, desc: p.desc, group: 'imagery' });
    });
    if (precipGroup) {
      overlayDefs.push({ id: precipDesc.id, label: precipDesc.label, layer: precipGroup, desc: precipDesc, group: 'overlays' });
    }
    if (warningsGroup) {
      overlayDefs.push({ id: warningsDesc.id, label: warningsDesc.label, layer: warningsGroup, desc: warningsDesc, group: 'overlays' });
    }
    if (hurricanesGroup) {
      overlayDefs.push({ id: hurricanesDesc.id, label: hurricanesDesc.label, layer: hurricanesGroup, desc: hurricanesDesc, group: 'overlays' });
    }
    if (strikeLayer) {
      overlayDefs.push({ id: lightningDesc.id, label: lightningDesc.label, layer: strikeLayer, desc: lightningDesc, group: 'overlays' });
    }
    if (windGroup) {
      overlayDefs.push({ id: windDesc.id, label: windDesc.label, layer: windGroup, desc: windDesc, group: 'overlays' });
    }

    // Layer visibility prefs, persisted per-browser. The key carries a
    // .v1 suffix so a future schema change can move to .v2 and start
    // clean instead of migrating (or mis-parsing) old blobs. Storage is
    // best-effort throughout: private browsing throws on access, and a
    // map with amnesia beats a map that crashed.
    var PREFS_KEY = 'localsky.radar.layers.v1';

    function loadLayerPrefs() {
      try {
        var raw = window.localStorage.getItem(PREFS_KEY);
        if (!raw) return null;
        var parsed = JSON.parse(raw);
        // Shape check: must be a plain {id: bool} object. Arrays also
        // typeof 'object' and would read every id as undefined (all
        // layers off), so they fall back to defaults like any other
        // malformed blob.
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          // Migrate pre-catalog short ids in place; the legacy keys are
          // dropped on the next save.
          Object.keys(LEGACY_IDS).forEach(function (oldId) {
            var newId = LEGACY_IDS[oldId];
            if (typeof parsed[oldId] === 'boolean' && typeof parsed[newId] !== 'boolean') {
              parsed[newId] = parsed[oldId];
            }
          });
          return parsed;
        }
      } catch (e) { /* unavailable or unparseable: fall back to defaults */ }
      return null;
    }

    var storedPrefs = loadLayerPrefs();

    function saveLayerPrefs() {
      // Write the full {id: bool} map, not a diff, so the stored blob
      // is always a complete, self-describing snapshot.
      var prefs = {};
      overlayDefs.forEach(function (d) {
        prefs[d.id] = map.hasLayer(d.layer);
      });
      // Carry through stored ids that aren't in the current effective set
      // (e.g. a region-gated provider after a location change) so the pref
      // survives a round trip. Migrated legacy keys are intentionally
      // dropped; anything else unknown rides along untouched.
      if (storedPrefs) {
        Object.keys(storedPrefs).forEach(function (id) {
          if (!(id in prefs) && !(id in LEGACY_IDS) && typeof storedPrefs[id] === 'boolean') {
            prefs[id] = storedPrefs[id];
          }
        });
      }
      try {
        window.localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
      } catch (e) { /* no storage: toggles still work, they just won't stick */ }
    }

    // ---------- Layers drawer ----------
    //
    // ONE glassy "Layers" chip (top-right over the map, with an active-
    // count badge) replaces the old desktop L.control.layers AND the
    // mobile chip row, and the legend rail's per-layer copy moves into
    // an inline expander on each drawer row. Chip and drawer anchor to
    // .radar-map-shell (the positioned wrapper around #radar-map), NOT
    // the map container: the map div carries role="img", whose
    // descendants are presentational to assistive tech, and the drawer
    // is a real dialog. Living outside the Leaflet container also means
    // drawer interactions never reach the map's own handlers, so no
    // DomEvent propagation plumbing is needed.
    //
    // The pills drive the exact addLayer/removeLayer paths the old
    // surfaces used, so the toggle handler below (persistence, lazy
    // fetches, crossfade) and its teardown latch keep working
    // untouched. Open/closed state is deliberately NOT persisted (the
    // drawer always starts closed), and expanded legends reset when
    // the drawer closes.

    // Swatch colors are inline so new catalog entries need no CSS edits.
    var LEGEND_SWATCH = {
      rainviewer: '#58a6ff',
      precip_forecast: '#4aa3ff',
      warnings_us: '#ff9f1c',
      hurricanes: '#ff4757',
      lightning_tempest: '#ffe066',
      wind: '#9d8cff',
    };
    function legendText(d) {
      if (d.id === 'precip_forecast') {
        return 'Extends the radar animation into the future. Where the radar source provides it (LibreWXR), real radar nowcast out to about an hour; otherwise an Open-Meteo model forecast for the next 2 hours, sampled over the map. Frames are tagged "+Nm forecast".';
      }
      if (d.id === 'warnings_us') {
        return 'NWS active alert polygons. Fill color is severity: red extreme, orange severe. Tap a polygon for the headline. Refreshes every 2 min.';
      }
      if (d.id === 'hurricanes') {
        return 'Active tropical cyclones worldwide, normalized server-side from the responsible agencies (NOAA NHC/CPHC, JMA, BOM, JTWC): position markers, track lines, and forecast cones where the agency provides them. Empty when the basins are quiet.';
      }
      if (d.id === 'lightning_tempest') {
        // Initial render is the no-strikes-yet copy; refreshStrikes
        // rewrites the expander in place once the snapshot says which
        // networks are contributing.
        return lightningLegendText({ tempest: false, blitzortung: false });
      }
      if (d.id === 'wind') {
        return 'Animated particle flow of current 10 m winds, sampled on a grid over the visible map via Open-Meteo. Warmer particle colors = stronger wind. Refetches as you pan and every 15 min.';
      }
      if (d.desc && d.desc.kind === 'rainviewer') {
        return 'Animated recent frames. dBZ scale: blue light · green moderate · yellow to orange to red heavy.';
      }
      if (d.desc && d.desc.kind === 'wms') {
        // No attribution sentence here: every expander gets a dedicated
        // source line from the descriptor in buildDrawerRow below.
        var text = 'Reflectivity mosaic via WMS, coverage: ' + (d.desc.coverageLabel || 'regional') + '.';
        if (d.desc.crossfade) {
          text += ' Crossfades in past z=7 so detail stays sharp at street scale.';
        }
        return text;
      }
      return '';
    }
    function legendSwatchColor(d) {
      if (LEGEND_SWATCH[d.id]) return LEGEND_SWATCH[d.id];
      if (d.desc && d.desc.kind === 'wms') return '#7ed957';
      return '#9aa0a6';
    }

    var shell = el.closest('.radar-map-shell') || el;

    var drawer = document.createElement('div');
    drawer.id = 'radar-layers-drawer';
    drawer.className = 'radar-drawer';
    drawer.setAttribute('role', 'dialog');
    drawer.setAttribute('aria-label', 'Radar layers');
    drawer.setAttribute('aria-hidden', 'true');

    var drawerHead = document.createElement('div');
    drawerHead.className = 'radar-drawer-head';
    var drawerTitle = document.createElement('span');
    drawerTitle.className = 'radar-drawer-title';
    drawerTitle.textContent = 'Layers';
    var closeBtn = document.createElement('button');
    closeBtn.type = 'button';
    closeBtn.className = 'radar-drawer-close';
    closeBtn.setAttribute('aria-label', 'Close layers');
    closeBtn.textContent = '×';
    drawerHead.appendChild(drawerTitle);
    drawerHead.appendChild(closeBtn);
    drawer.appendChild(drawerHead);

    var drawerBody = document.createElement('div');
    drawerBody.className = 'radar-drawer-body';
    drawer.appendChild(drawerBody);

    // Footer: a standing link to Settings > Radar so operators jump
    // straight to the provider/default-layer catalog from the picker
    // instead of hunting through Settings. A real anchor to a same-
    // origin SSR route: leptos_router intercepts it for client-side nav
    // when mounted, and it still resolves as a normal navigation
    // otherwise, so both paths are correct. Pinned below the scrolling
    // body by the drawer's flex column.
    var drawerFoot = document.createElement('div');
    drawerFoot.className = 'radar-drawer-foot';
    var settingsLink = document.createElement('a');
    settingsLink.className = 'radar-drawer-settings';
    settingsLink.href = '/settings/radar';
    settingsLink.innerHTML =
      '<span class="radar-drawer-settings-icon" aria-hidden="true">' +
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" ' +
      'stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">' +
      '<line x1="21" x2="14" y1="4" y2="4"></line>' +
      '<line x1="10" x2="3" y1="4" y2="4"></line>' +
      '<line x1="21" x2="12" y1="12" y2="12"></line>' +
      '<line x1="8" x2="3" y1="12" y2="12"></line>' +
      '<line x1="21" x2="16" y1="20" y2="20"></line>' +
      '<line x1="12" x2="3" y1="20" y2="20"></line>' +
      '<line x1="14" x2="14" y1="2" y2="6"></line>' +
      '<line x1="8" x2="8" y1="10" y2="14"></line>' +
      '<line x1="16" x2="16" y1="18" y2="22"></line></svg></span>' +
      '<span class="radar-drawer-settings-text">' +
      '<span class="radar-drawer-settings-label">Radar settings</span>' +
      '<span class="radar-drawer-settings-sub">Add providers, set default layers</span>' +
      '</span>' +
      '<span class="radar-drawer-settings-go" aria-hidden="true">' +
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" ' +
      'stroke-width="2" stroke-linecap="round" stroke-linejoin="round">' +
      '<polyline points="9 18 15 12 9 6"></polyline></svg></span>';
    drawerFoot.appendChild(settingsLink);
    drawer.appendChild(drawerFoot);

    var rowSyncs = [];          // per-row pill repaints, run by syncLayersUi
    var legendCollapsers = [];  // per-row expander resets, run on close

    function buildDrawerRow(d) {
      var row = document.createElement('div');
      row.className = 'radar-drawer-row';

      var main = document.createElement('div');
      main.className = 'radar-drawer-row-main';

      var swatch = document.createElement('span');
      swatch.className = 'radar-drawer-swatch';
      swatch.style.background = legendSwatchColor(d);

      // Short name on the row (chip-label heritage); the expander's
      // <strong> carries the full descriptor label.
      var label = document.createElement('span');
      label.className = 'radar-drawer-label';
      label.id = 'radar-drawer-label-' + d.id;
      label.textContent = shortLabelFor(d.id, d.label);

      var legend = document.createElement('div');
      legend.className = 'radar-drawer-legend';
      legend.id = 'radar-drawer-legend-' + d.id;
      // data-legend-id lets dynamic features (lightning's source-aware
      // copy) find and rewrite their own expander.
      legend.setAttribute('data-legend-id', d.id);
      legend.hidden = true;
      var legendStrong = document.createElement('strong');
      legendStrong.textContent = d.label;
      var legendSpan = document.createElement('span');
      legendSpan.textContent = legendText(d);
      legend.appendChild(legendStrong);
      legend.appendChild(legendSpan);
      if (d.desc && d.desc.attribution) {
        var attr = document.createElement('span');
        attr.className = 'radar-drawer-attr';
        if (d.desc.attributionUrl) attr.innerHTML = creditHtml(d.desc);
        else attr.textContent = 'Source: ' + d.desc.attribution;
        legend.appendChild(attr);
      }

      var info = document.createElement('button');
      info.type = 'button';
      info.className = 'radar-drawer-info';
      info.setAttribute('aria-expanded', 'false');
      info.setAttribute('aria-controls', legend.id);
      info.setAttribute('aria-label', 'About ' + d.label);
      info.textContent = 'i';

      function setLegendExpanded(open) {
        legend.hidden = !open;
        info.setAttribute('aria-expanded', open ? 'true' : 'false');
      }
      info.addEventListener('click', function () {
        setLegendExpanded(legend.hidden);
      });
      legendCollapsers.push(function () { setLegendExpanded(false); });

      // House toggle idiom: the segmented On|Off pill from main.scss,
      // same markup the settings pages render.
      var pill = document.createElement('button');
      pill.type = 'button';
      pill.className = 'toggle-pill';
      pill.setAttribute('role', 'switch');
      pill.setAttribute('aria-checked', 'false');
      pill.setAttribute('aria-labelledby', label.id);
      var optOn = document.createElement('span');
      optOn.className = 'toggle-pill__opt toggle-pill__opt--on';
      optOn.textContent = 'On';
      var optOff = document.createElement('span');
      optOff.className = 'toggle-pill__opt toggle-pill__opt--off';
      optOff.textContent = 'Off';
      pill.appendChild(optOn);
      pill.appendChild(optOff);
      pill.addEventListener('click', function () {
        // Same add/remove calls the old surfaces made; the map-level
        // toggle handler below does persistence, lazy fetches, and
        // crossfade, and syncLayersUi repaints this pill.
        if (map.hasLayer(d.layer)) {
          map.removeLayer(d.layer);
        } else {
          d.layer.addTo(map);
        }
      });

      rowSyncs.push(function () {
        var on = map.hasLayer(d.layer);
        pill.setAttribute('aria-checked', on ? 'true' : 'false');
        optOn.classList.toggle('is-active', on);
        optOff.classList.toggle('is-active', !on);
      });

      main.appendChild(swatch);
      main.appendChild(label);
      main.appendChild(info);
      main.appendChild(pill);
      row.appendChild(main);
      row.appendChild(legend);
      return row;
    }

    [
      { key: 'imagery', title: 'Imagery' },
      { key: 'overlays', title: 'Overlays' },
    ].forEach(function (g) {
      var defs = overlayDefs.filter(function (d) { return d.group === g.key; });
      if (defs.length === 0) return;
      var section = document.createElement('div');
      section.className = 'radar-drawer-group';
      var sectionTitle = document.createElement('h3');
      sectionTitle.className = 'radar-drawer-group-title';
      sectionTitle.textContent = g.title;
      section.appendChild(sectionTitle);
      defs.forEach(function (d) { section.appendChild(buildDrawerRow(d)); });
      drawerBody.appendChild(section);
    });

    // The chip. aria-label (set in syncLayersUi) carries the count for
    // screen readers; the visual badge is hidden from them so the name
    // isn't read twice.
    var btnWrap = document.createElement('div');
    btnWrap.className = 'radar-layers-anchor';
    var layersBtn = document.createElement('button');
    layersBtn.type = 'button';
    layersBtn.className = 'radar-layers-btn';
    layersBtn.setAttribute('aria-expanded', 'false');
    layersBtn.setAttribute('aria-controls', drawer.id);
    layersBtn.setAttribute('aria-haspopup', 'dialog');
    // Stacked-sheets glyph (Lucide "layers"): the chip reads as a layer
    // picker at a glance, not just a word. Presentational, so hidden
    // from assistive tech (the button's aria-label already names it).
    var layersBtnIcon = document.createElement('span');
    layersBtnIcon.className = 'radar-layers-icon';
    layersBtnIcon.setAttribute('aria-hidden', 'true');
    layersBtnIcon.innerHTML =
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" ' +
      'stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">' +
      '<polygon points="12 2 2 7 12 12 22 7 12 2"></polygon>' +
      '<polyline points="2 17 12 22 22 17"></polyline>' +
      '<polyline points="2 12 12 17 22 12"></polyline></svg>';
    var layersBtnText = document.createElement('span');
    layersBtnText.textContent = 'Layers';
    var layersBtnCount = document.createElement('span');
    layersBtnCount.className = 'radar-layers-count';
    layersBtnCount.setAttribute('aria-hidden', 'true');
    layersBtn.appendChild(layersBtnIcon);
    layersBtn.appendChild(layersBtnText);
    layersBtn.appendChild(layersBtnCount);
    btnWrap.appendChild(layersBtn);

    var drawerOpen = false;
    function setDrawerOpen(open) {
      if (open === drawerOpen) return;
      drawerOpen = open;
      layersBtn.setAttribute('aria-expanded', open ? 'true' : 'false');
      if (open) {
        drawer.classList.add('is-open');
        drawer.setAttribute('aria-hidden', 'false');
        // Focus moves into the dialog: the close affordance is its
        // first control in tab order.
        closeBtn.focus();
      } else {
        // Hand focus back to the chip BEFORE aria-hidden flips so the
        // hidden subtree never holds focus. Only when focus was inside
        // the drawer: a click-outside already moved it where the user
        // aimed, and yanking it back would be hostile.
        if (drawer.contains(document.activeElement)) layersBtn.focus();
        drawer.classList.remove('is-open');
        drawer.setAttribute('aria-hidden', 'true');
        legendCollapsers.forEach(function (f) { f(); });
      }
    }

    layersBtn.addEventListener('click', function () { setDrawerOpen(!drawerOpen); });
    closeBtn.addEventListener('click', function () { setDrawerOpen(false); });
    // Esc + click-outside close, both document-level. Esc cannot live
    // on the drawer alone: Firefox and Safari don't move focus to a
    // button on click, so a pill tap can leave focus on <body> and a
    // drawer-scoped keydown would never hear the key. Both listeners
    // no-op while closed and are removed on the map's own unload so
    // SPA route swaps don't stack them (the same event the teardown
    // latch below rides).
    function onDocumentKeydown(ev) {
      if (!drawerOpen) return;
      if (ev.key === 'Escape' || ev.key === 'Esc') setDrawerOpen(false);
    }
    function onDocumentClick(ev) {
      if (!drawerOpen) return;
      if (drawer.contains(ev.target) || btnWrap.contains(ev.target)) return;
      setDrawerOpen(false);
    }
    document.addEventListener('keydown', onDocumentKeydown);
    document.addEventListener('click', onDocumentClick);
    map.on('unload', function () {
      document.removeEventListener('keydown', onDocumentKeydown);
      document.removeEventListener('click', onDocumentClick);
    });

    // Same-element re-init defense (the old chip row reset its
    // container's innerHTML for the same reason): if a prior init's
    // chip + drawer are still hanging off this shell, drop them before
    // appending the fresh pair so the UI can't stack.
    var staleUi = shell.querySelectorAll('.radar-layers-anchor, .radar-drawer');
    for (var sui = 0; sui < staleUi.length; sui++) {
      staleUi[sui].parentNode.removeChild(staleUi[sui]);
    }
    shell.appendChild(btnWrap);
    shell.appendChild(drawer);
    if (shell === el) {
      // Shell missing (markup older than this script): the UI fell back
      // to living inside the Leaflet container, so keep its clicks and
      // wheel away from the map's handlers, and out-z-index Leaflet's
      // panes (100-700) and controls (800-1000). The stylesheet's 2/3
      // assume the shell stacking context; inside the map container
      // they'd paint underneath the tiles.
      L.DomEvent.disableClickPropagation(btnWrap);
      L.DomEvent.disableClickPropagation(drawer);
      L.DomEvent.disableScrollPropagation(drawer);
      btnWrap.style.zIndex = '1100';
      drawer.style.zIndex = '1101';
    }

    // Badge + pill repaints. LayerGroup children (radar frames, strike
    // rings) also fire layeradd/layerremove on the map; the resync is
    // just a handful of hasLayer checks, so no filtering (the old chip
    // row took the same shortcut). Registered before the initial layer
    // set below so first paint lands the right states.
    function syncLayersUi() {
      rowSyncs.forEach(function (f) { f(); });
      var n = 0;
      overlayDefs.forEach(function (d) { if (map.hasLayer(d.layer)) n++; });
      // Accent count badge; muted when nothing's on so the chip still
      // invites a click rather than reading as a stat.
      layersBtnCount.textContent = n;
      layersBtnCount.classList.toggle('is-empty', n === 0);
      layersBtn.setAttribute('aria-label', 'Layers, ' + n + ' active');
    }
    map.on('layeradd layerremove', syncLayersUi);
    syncLayersUi();

    // Initial layer set, resolved per id: a stored pref wins when present
    // (the user's own toggles, written on every change below), else the
    // SSR'd config default (ui.radar.default_layers). Per-id fallback
    // matters: a provider added to the catalog after the user last saved
    // gets its config default instead of silently starting off. Stored or
    // defaulted ids with no layer in the current effective set are
    // silently ignored, since they never made it into overlayDefs.
    overlayDefs.forEach(function (d) {
      var on = (storedPrefs && typeof storedPrefs[d.id] === 'boolean')
        ? storedPrefs[d.id]
        : defaultLayerIds.indexOf(d.id) !== -1;
      if (on) d.layer.addTo(map);
    });

    // Refresh blend opacities whenever the map zoom settles. Also
    // run once on init so the initial render uses the right values.
    function applyZoomBlend() {
      var z = map.getZoom();
      wmsProviders.forEach(function (p) {
        if (map.hasLayer(p.layer)) {
          p.layer.setOpacity(wmsOpacityForZoom(p.desc, z));
        }
      });
      if (radarLayer && map.hasLayer(radarLayer) && radarFrames.length > 0) {
        // Re-apply opacity to the currently-visible RainViewer frame.
        // showRadarFrame computes from rvOpacityForZoom internally.
        showRadarFrame(radarCurrent);
      }
    }
    map.on('zoomend', applyZoomBlend);
    applyZoomBlend();

    // Persist + re-blend on every layer toggle. The drawer pills call
    // addLayer/removeLayer directly, which fires layeradd/layerremove
    // on the map (the overlayadd/overlayremove pair died with
    // L.control.layers). LayerGroup children (radar frames, strike
    // rings) also fire layeradd on the map and the filter drops them.
    // Registered after the initial set is applied above so first paint
    // doesn't count as a user toggle.
    function isOverlayLayer(layer) {
      return overlayDefs.some(function (d) { return d.layer === layer; });
    }
    // Leaflet's map.remove() (the route-swap teardown path) detaches
    // every layer one by one with this handler still attached, so
    // without a guard each SPA nav away from the radar would persist a
    // progressively-emptier snapshot and end by clobbering the real
    // prefs with all-false. The map fires 'unload' before that removal
    // loop; latch it and stop persisting.
    var tearingDown = false;
    map.on('unload', function () { tearingDown = true; });
    map.on('layeradd layerremove', function (e) {
      if (tearingDown || !isOverlayLayer(e.layer)) return;
      // Forecast toggled: enabling fetches + builds the future overlays;
      // disabling drops them so the scrubber collapses back to observed.
      if (precipGroup && e.layer === precipGroup) {
        if (!map.hasLayer(precipGroup)) {
          precipGroup.clearLayers();
          precipOverlays = [];
        }
        // Rebuild to splice the provider's radar nowcast tiles in (enable)
        // or out (disable); then fill the model-overlay fallback if on.
        if (lastRadarData) rebuildRadarFrames(lastRadarData);
        if (map.hasLayer(precipGroup)) refreshPrecip();
        // With no radar frame to go back to, the time line keeps the last
        // forecast frame's text; its notice goes with the layer.
        var timeEl = document.getElementById('radar-time');
        if (timeEl && !totalFrames()) {
          writeTimeLine(timeEl.textContent.replace(gapNotice('forecast'), ''));
        }
      }
      // Data features fetch lazily: nothing is requested while the layer
      // is hidden, so kick a refresh when one comes back on.
      if (warningsGroup && e.layer === warningsGroup && map.hasLayer(warningsGroup)) {
        refreshWarnings();
      }
      if (hurricanesGroup && e.layer === hurricanesGroup && map.hasLayer(hurricanesGroup)) {
        refreshHurricanes();
      }
      // First enable is also where the velocity layer gets built: the
      // group goes on empty and refreshWind populates it from the grid.
      if (windGroup && e.layer === windGroup) {
        refreshWind();
        if (totalFrames()) showRadarFrame(radarCurrent);
      }
      // Re-apply blend so reflectivity layers coming back pick up the
      // right zoom-based opacity instead of the layer's default.
      applyZoomBlend();
      saveLayerPrefs();
    });

    // ---------- Bootstrap ----------

    function takeLoop(result) {
      var changed = activeRadarProvider !== result.provider || activeRadarLocal !== result.local;
      activeRadarProvider = result.provider;
      if (radarFrames.length && changed) {
        // The count and the pause were about the other one's answers.
        tileStamps.length = 0;
        frameHoldUntil = 0;
        frameRefusals = 0;
        deadTiles.clear();
      }
      activeRadarLocal = result.local;
      sourceSilent = result.silent;
      radarProviderStatus = result.provider.id === rainviewerDesc.id
        ? ''
        : ' · via ' + (SOURCE_NAMES[result.provider.id] || result.provider.label);
      rebuildRadarFrames(result.data);
    }

    function refreshRainViewer() {
      if (!rainviewerDesc) return;
      var preferred = animated.filter(function (p) { return !isAside(p); });
      loadRainViewer(preferred.concat(animated.filter(isAside)))
        .then(function (result) {
          // The answer can arrive after this map is gone. Its timers are
          // shared with the next map, so it must not start any.
          if (tearingDown) return;
          takeLoop(result);
        })
        .catch(function (e) {
          if (tearingDown) return;
          warnOnce('rainviewer', 'Radar providers unavailable', e);
          sourceSilent = true;
          // The frames on the map stay, with their age.
          if (radarFrames.length) { showRadarFrame(radarCurrent); return; }
          writeTimeLine('Radar unavailable');
        });
    }

    var btn = document.getElementById('radar-play');
    if (btn) {
      btn.addEventListener('click', function () {
        radarPlaying = !radarPlaying;
        (btn.querySelector('.btn__label') || btn).textContent = radarPlaying ? 'Pause' : 'Play';
        if (radarPlaying) radarTick();
        else if (radarTimer) clearTimeout(radarTimer);
      });
    }

    refreshRainViewer();
    refreshStrikes();
    refreshWarnings();
    refreshHurricanes();
    // Covers a stored "wind: on" pref: the initial layer set is applied
    // before the toggle handler exists, so the lazy build has to be
    // kicked here. No-op when the layer starts hidden (the default).
    refreshWind();
    refreshPrecip();
    if (rainviewerDesc) {
      radarPollTimer = setInterval(refreshRainViewer, 5 * 60 * 1000);
      // The age in the time line grows also while the loop is stopped.
      radarAgeTimer = setInterval(function () {
        if (radarFrames.length) showRadarFrame(radarCurrent);
      }, 60 * 1000);
    }
    if (strikeLayer) {
      // Strike poll: 60s. Was 30s, doubled to halve the per-IP request
      // pressure on the OAuth-gated /api/snapshot endpoint. CF's bot
      // challenges can fire on a remote IP that issues many cookie-bearing
      // requests in quick succession, and the live SSE stream already
      // delivers the same Tempest snapshot in real time; this polling
      // loop is only the radar.js fallback path for environments where
      // the SSE stream isn't open yet (cold load on the weather route).
      strikePollTimer = setInterval(refreshStrikes, 60 * 1000);
    }
    if (warningsGroup) {
      // Alert cadence per the catalog contract: 2 minutes. refreshWarnings
      // no-ops while the layer is hidden so a toggled-off layer costs
      // api.weather.gov nothing.
      warningsPollTimer = setInterval(refreshWarnings, 2 * 60 * 1000);
    }
    if (hurricanesGroup) {
      hurricanePollTimer = setInterval(refreshHurricanes, 15 * 60 * 1000);
    }
    if (windGroup) {
      // The windgrid serves the current hour and the server caches the
      // grid ~30 minutes; a 15-minute client cadence stays ahead of the
      // hour rollover without hammering anything. refreshWind no-ops
      // while the layer is hidden, so a toggled-off layer costs nothing.
      windPollTimer = setInterval(refreshWind, 15 * 60 * 1000);
    }
  }

  // Watch for the radar element appearing/disappearing as Leptos
  // mounts/unmounts the weather route. The observer is cheap (it
  // only checks one document.getElementById on each batch); the
  // bootstrapped guard inside init() prevents double-init for
  // unrelated DOM mutations on the same route.
  function startObserver() {
    var observer = new MutationObserver(function () {
      var el = document.getElementById('radar-map');
      if (el && (!currentMap || currentMap.getContainer() !== el)) {
        init();
      } else if (!el && currentMap) {
        teardownExisting();
      }
    });
    observer.observe(document.body, { childList: true, subtree: true });
  }

  function bootstrap() {
    startObserver();
    init();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', bootstrap);
  } else {
    bootstrap();
  }
})();
