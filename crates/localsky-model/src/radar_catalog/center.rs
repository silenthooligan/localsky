// Where the map starts, for the page, GET /api/v1/location and the radar's own
// tiles alike.

/// The resolved map view: real coordinates when the install has any, an
/// honest continent-scale default when it has none.
#[cfg_attr(feature = "test-support", derive(schemars::JsonSchema))]
pub struct MapCenter {
    pub lat: f64,
    pub lon: f64,
    pub zoom: u32,
    /// False when the settings carry no location: the center is then a
    /// PLACEHOLDER view, and the UI must say so instead of rendering it as
    /// the user's surroundings.
    pub located: bool,
}

/// Resolve the map center once for every consumer (the radar panel's SSR
/// attributes and GET /api/v1/location): the config location, else a
/// continental-US overview. The environment is not consulted; an install
/// described by WEATHER_APP_LAT/LON had its config written at first boot.
///
/// The old fallback was (40.0, -75.0) at zoom 8: a neighborhood-scale view
/// of the Delaware Valley, station marker included, on every install with no
/// location. A beta tester in another state read it as "my location updates
/// are not being applied" (issue #7 thread). An unlocated install now gets
/// the CONUS centroid at zoom 4, which reads as a map of the country, and
/// `located=false` so the client suppresses the marker and says what is
/// going on.
pub fn resolve_map_center(cfg_loc: Option<(f64, f64)>) -> MapCenter {
    let located = cfg_loc.filter(|(lat, lon)| !(*lat == 0.0 && *lon == 0.0));
    let (lat, lon, located) = match located {
        Some((lat, lon)) => (lat, lon, true),
        None => (39.8, -98.6, false),
    };
    let zoom: u32 = if located { 8 } else { 4 };
    MapCenter {
        lat,
        lon,
        zoom,
        located,
    }
}

#[cfg(test)]
mod center_tests {
    use super::resolve_map_center;

    #[test]
    fn unlocated_installs_get_an_honest_continental_view() {
        // No config location (or the 0,0 sentinel): continent-scale center,
        // flagged unlocated so the client can say so.
        for loc in [None, Some((0.0, 0.0))] {
            let c = resolve_map_center(loc);
            assert!(!c.located);
            assert_eq!((c.lat, c.lon, c.zoom), (39.8, -98.6, 4));
        }
        // A real location is itself, neighborhood zoom, located.
        let c = resolve_map_center(Some((29.9, -81.3)));
        assert!(c.located);
        assert_eq!((c.lat, c.lon, c.zoom), (29.9, -81.3, 8));
    }
}
