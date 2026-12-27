// The readings of the probe assigned to this zone, and where its moisture is
// headed.

use leptos::prelude::*;

use super::{PanelTitle, ZoneSource};
use crate::components::ui::line_chart::SoilProjectionChart;
use crate::components::ui::StatTile;
use crate::components::units_fmt::{temp_unit, temp_value, UnitPrefs};
use crate::model::{IrrigationSnapshot, SoilForecast, ZoneState};

/// One reading as it is shown.
#[derive(Debug, Clone, PartialEq)]
struct Tile {
    label: &'static str,
    value: String,
    unit: &'static str,
    detail: String,
    accent: &'static str,
}

fn forecast_of<'a>(snap: &'a IrrigationSnapshot, zone: &ZoneState) -> Option<&'a SoilForecast> {
    snap.soil_forecasts
        .iter()
        .find(|f| f.zone_slug == zone.slug)
}

/// Assigned-probe data: live moisture + band from the snapshot's
/// soil_forecasts (keyed by slug), plus the probe's native temp/EC/battery
/// readings carried on the ZoneState itself. Nothing for what it does not
/// report.
fn tiles(snap: &IrrigationSnapshot, z: &ZoneState, p: UnitPrefs) -> Vec<Tile> {
    let moisture = forecast_of(snap, z).and_then(|f| {
        let pct = f.current_pct?;
        let (lo, hi) = (f.target_min_pct, f.target_max_pct);
        Some(Tile {
            label: "Moisture",
            value: format!("{pct:.0}"),
            unit: "%",
            detail: format!("target {lo:.0}-{hi:.0}%"),
            accent: if pct < lo || pct >= hi {
                "var(--accent-warn)"
            } else {
                "var(--status-online)"
            },
        })
    });
    let temp = z.soil_temp_f.map(|t| Tile {
        label: "Soil temp",
        value: temp_value(t, p),
        unit: temp_unit(p),
        detail: "frost gate input".into(),
        accent: "var(--accent)",
    });
    let conductivity = z.soil_ec.map(|ec| Tile {
        label: "Conductivity",
        value: format!("{ec:.0}"),
        unit: "µS/cm",
        detail: "salinity / fertility".into(),
        accent: "var(--accent)",
    });
    let battery = z.soil_battery_pct.map(|b| {
        let (detail, accent) = if b <= 20.0 {
            ("replace soon", "var(--verdict-skip)")
        } else {
            ("healthy", "var(--status-online)")
        };
        Tile {
            label: "Probe battery",
            value: format!("{b:.0}"),
            unit: "%",
            detail: detail.into(),
            accent,
        }
    });
    [moisture, temp, conductivity, battery]
        .into_iter()
        .flatten()
        .collect()
}

#[component]
pub(super) fn ProbePanel(zone: ZoneSource, prefs: Signal<UnitPrefs>, alone: bool) -> impl IntoView {
    let readings = zone.memo(move |s, z| tiles(s, z, prefs.get()));
    let has_probe = Memo::new(move |_| !readings.with(Vec::is_empty));
    let uncalibrated =
        zone.memo(|s, z| forecast_of(s, z).is_some_and(|f| f.status == "uncalibrated"));
    let outlook = zone.memo(|s, z| {
        forecast_of(s, z)
            .map(|f| f.predicted_pct.clone())
            .filter(|points| points.len() >= 2)
    });
    move || {
        has_probe.get().then(|| {
            view! {
                <section class="zone-detail__panel">
                    <PanelTitle alone>"Soil sensor"</PanelTitle>
                    <div class="zone-soil__grid">
                        {move || readings.get().into_iter().map(|tile| view! {
                            <StatTile layout="compact" label=tile.label value=tile.value unit=tile.unit detail=tile.detail accent=tile.accent/>
                        }).collect_view()}
                    </div>
                    {move || uncalibrated.get().then(|| view! {
                        <p class="muted">"Relative probe reading: percentage forecasts need a water-volume calibration."</p>
                    })}
                    {move || outlook.get().map(|points| view! {
                        <div class="zone-soil__forecast">
                            <span class="zone-soil__forecast-label">"Soil moisture outlook"</span>
                            <SoilProjectionChart points/>
                        </div>
                    })}
                </section>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::yard;
    use super::*;

    #[test]
    fn a_probe_shows_only_what_it_reports() {
        let p = UnitPrefs::default();
        let mut snap = yard(
            ZoneState {
                slug: "back".into(),
                ..Default::default()
            },
            None,
        );
        assert!(tiles(&snap, &snap.zones[0], p).is_empty());

        // A forecast without a reading is no moisture.
        snap.soil_forecasts = vec![SoilForecast {
            zone_slug: "back".into(),
            target_min_pct: 20.0,
            target_max_pct: 35.0,
            ..Default::default()
        }];
        snap.zones[0].soil_battery_pct = Some(20.0);
        let shown = tiles(&snap, &snap.zones[0], p);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].detail, "replace soon");

        for (pct, accent) in [
            (19.9, "var(--accent-warn)"),
            (20.0, "var(--status-online)"),
            (35.0, "var(--accent-warn)"),
        ] {
            snap.soil_forecasts[0].current_pct = Some(pct);
            let shown = tiles(&snap, &snap.zones[0], p);
            assert_eq!(shown[0].label, "Moisture");
            assert_eq!(shown[0].detail, "target 20-35%");
            assert_eq!(shown[0].accent, accent, "{pct}");
        }
    }
}
