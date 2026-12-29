// <LineChart/>, multi-series SVG line chart. SVG draws the paths +
// gridlines; HTML draws the legend and axis labels (the pattern the
// history panel already documents: vector data in SVG, text in HTML so
// it inherits fonts/tokens and stays crisp). Pure render, every series
// is pre-computed (x, y) data, auto-scaled across all series so they
// share one coordinate space. Reused by History (YoY, correlation),
// Simulator (baseline vs hypothetical), and zone soil-moisture history.

use leptos::prelude::*;

/// One plotted line. `dashed` changes its pattern while preserving contrast.
#[derive(Clone)]
pub struct Series {
    pub label: String,
    /// CSS color token, e.g. "var(--accent)".
    pub color: String,
    pub points: Vec<(f64, f64)>,
    pub dashed: bool,
}

impl Series {
    pub fn new(
        label: impl Into<String>,
        color: impl Into<String>,
        points: Vec<(f64, f64)>,
    ) -> Self {
        Self {
            label: label.into(),
            color: color.into(),
            points,
            dashed: false,
        }
    }
    pub fn dashed(mut self) -> Self {
        self.dashed = true;
        self
    }
}

/// Day zero is the current probe reading; subsequent points are the model's
/// evidenced forecast prefix. Never invent missing days or imply watering.
#[component]
pub fn SoilProjectionChart(points: Vec<f64>) -> impl IntoView {
    let labels = (0..points.len())
        .map(|i| match i {
            0 => "Today".to_string(),
            1 => "Tomorrow".to_string(),
            _ => format!("In {i} days"),
        })
        .collect();
    let points = points
        .into_iter()
        .enumerate()
        .map(|(i, value)| (i as f64, value))
        .collect();
    view! {
        <LineChart series=vec![Series::new("Soil moisture ahead", "var(--chart-soil)", points).dashed()]
            height=160 y_unit="%" x_labels=labels/>
        <p class="chart-note">"From today's reading, with the rain in the forecast and what the plants use. Watering is not counted."</p>
    }
}

#[component]
pub fn LineChart(
    series: Vec<Series>,
    /// Logical height in px (width is fluid via viewBox). Default 220.
    #[prop(default = 220u32)]
    height: u32,
    /// Show the legend row.
    #[prop(default = true)]
    legend: bool,
    /// Optional unit suffix for the y-axis max/min labels.
    #[prop(into, optional)]
    y_unit: String,
    /// Optional x-axis display labels, indexed by point position of the
    /// first series (all current callers share one x domain). Shown as
    /// the tooltip header while scrubbing.
    #[prop(optional)]
    x_labels: Vec<String>,
) -> impl IntoView {
    const W: f64 = 600.0;
    let h = height as f64;
    let pad_l = 4.0;
    let pad_t = 8.0;
    let pad_b = 8.0;
    let plot_h = h - pad_t - pad_b;

    // Bounds across all series.
    let all: Vec<(f64, f64)> = series
        .iter()
        .flat_map(|s| s.points.iter().cloned())
        .collect();
    let (xmin, xmax, ymin, ymax) = bounds(&all);
    let xspan = (xmax - xmin).max(f64::EPSILON);
    let yspan = (ymax - ymin).max(f64::EPSILON);

    let project = move |(x, y): (f64, f64)| {
        let px = pad_l + ((x - xmin) / xspan) * (W - 2.0 * pad_l);
        let py = pad_t + (1.0 - (y - ymin) / yspan) * plot_h;
        (px, py)
    };

    let paths: Vec<_> = series
        .iter()
        .map(|s| {
            let mut d = String::new();
            for (i, p) in s.points.iter().enumerate() {
                let (px, py) = project(*p);
                if i == 0 {
                    d.push_str(&format!("M {px:.2} {py:.2}"));
                } else {
                    d.push_str(&format!(" L {px:.2} {py:.2}"));
                }
            }
            (d, s.color.clone(), s.dashed)
        })
        .collect();

    // Three horizontal gridlines (0/50/100% of plot).
    let grid: Vec<f64> = [0.0_f64, 0.5, 1.0]
        .iter()
        .map(|f| pad_t + f * plot_h)
        .collect();

    let legend_items: Vec<_> = series
        .iter()
        .map(|s| (s.label.clone(), s.color.clone(), s.dashed))
        .collect();
    let ymax_label = format!("{:.0}{}", ymax, y_unit);
    let ymin_label = format!("{:.0}{}", ymin, y_unit);
    let empty = all.is_empty();

    // Accessible text alternative: the SVG stays aria-hidden and the
    // summary is available without exploring, so a visually-hidden role="img"
    // node carries the data non-visually: per series the latest value
    // plus the observed min/max. Computed from props, so SSR and the
    // hydrate first frame render the identical string.
    let summary = if empty {
        "Line chart with no data.".to_string()
    } else {
        let parts: Vec<String> = series
            .iter()
            .filter(|s| !s.points.is_empty())
            .map(|s| {
                let latest = s
                    .points
                    .iter()
                    .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
                    .map(|p| p.1)
                    .unwrap_or_default();
                let (lo, hi) = s
                    .points
                    .iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                        (lo.min(p.1), hi.max(p.1))
                    });
                let name = if s.label.is_empty() {
                    "Series"
                } else {
                    s.label.as_str()
                };
                format!(
                    "{name}: latest {latest:.1}{y_unit}, min {lo:.1}{y_unit}, max {hi:.1}{y_unit}"
                )
            })
            .collect();
        format!("Line chart. {}.", parts.join("; "))
    };

    // Scrub state: pointer x as a 0..1 fraction of the plot width. None
    // when the pointer is outside. Hover only ever changes client-side,
    // so SSR and the first hydrate frame render no crosshair (DOM match).
    let hover: RwSignal<Option<f64>> = RwSignal::new(None);
    // The axis row; the full label set still drives the scrub tooltip.
    let x_ticks: Vec<String> = axis_marks(x_labels.len())
        .into_iter()
        .map(|i| x_labels[i].clone())
        .collect();
    let lookup = StoredValue::new((series.clone(), x_labels, y_unit.clone()));

    let on_move = move |ev: leptos::ev::PointerEvent| {
        #[cfg(feature = "hydrate")]
        {
            use wasm_bindgen::JsCast;
            if let Some(t) = ev.current_target() {
                if let Ok(el) = t.dyn_into::<web_sys::Element>() {
                    let r = el.get_bounding_client_rect();
                    if r.width() > 0.0 {
                        let fx = ((ev.client_x() as f64 - r.left()) / r.width()).clamp(0.0, 1.0);
                        hover.set(Some(fx));
                    }
                }
            }
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = &ev;
    };
    let on_leave = move |_| hover.set(None);
    let steps = series
        .first()
        .map_or(1, |s| s.points.len().saturating_sub(1).max(1));
    let on_key = move |ev: leptos::ev::KeyboardEvent| {
        let current = hover.get_untracked().unwrap_or(0.0);
        let next = match ev.key().as_str() {
            "ArrowRight" => Some((current + 1.0 / steps as f64).min(1.0)),
            "ArrowLeft" => Some((current - 1.0 / steps as f64).max(0.0)),
            "Home" => Some(0.0),
            "End" => Some(1.0),
            "Escape" => None,
            _ => return,
        };
        ev.prevent_default();
        hover.set(next);
    };

    let scrub = move || {
        let fx = hover.get()?;
        if empty {
            return None;
        }
        let xv = xmin + fx * xspan;
        let (rows, header) = lookup.with_value(|(series, x_labels, y_unit)| {
            let rows: Vec<(String, String, String)> = series
                .iter()
                .filter_map(|s| {
                    let (idx, &(_, y)) = s.points.iter().enumerate().min_by(|(_, a), (_, b)| {
                        (a.0 - xv).abs().partial_cmp(&(b.0 - xv).abs()).unwrap()
                    })?;
                    let _ = idx;
                    Some((s.label.clone(), s.color.clone(), format!("{y:.1}{y_unit}")))
                })
                .collect();
            let header = series.first().and_then(|s| {
                let (idx, _) = s.points.iter().enumerate().min_by(|(_, a), (_, b)| {
                    (a.0 - xv).abs().partial_cmp(&(b.0 - xv).abs()).unwrap()
                })?;
                x_labels.get(idx).cloned()
            });
            (rows, header)
        });
        if rows.is_empty() {
            return None;
        }
        // CSS clamps the tooltip to the plot width, including narrow phones.
        let pct = fx * 100.0;
        let tip_style = format!("--chart-cursor:{pct:.1}%;");
        Some(view! {
            <div class="ui-line-chart__cross" style=format!("left:{pct:.2}%")></div>
            <div class="ui-line-chart__tip" style=tip_style aria-live="polite" aria-atomic="true">
                {header.map(|h| view! { <div class="ui-line-chart__tip-head">{h}</div> })}
                {rows.into_iter().map(|(label, color, val)| view! {
                    <div class="ui-line-chart__tip-row">
                        <span class="ui-line-chart__swatch" style=format!("background:{color}")></span>
                        <span class="ui-line-chart__tip-label">{label}</span>
                        <span class="ui-line-chart__tip-val">{val}</span>
                    </div>
                }).collect_view()}
            </div>
        })
    };

    view! {
        <div class="ui-line-chart">
            // role="img" makes the children presentational, so the inner
            // text is not double-announced; it only keeps the node
            // non-empty (some SR/browser pairs prune empty labelled spans).
            <span class="sr-only" role="img" aria-label=summary.clone()>{summary.clone()}</span>
            <div class="ui-line-chart__plot"
                tabindex=if empty { -1 } else { 0 }
                role="group"
                aria-label="Explore chart values. Use left and right arrows, Home or End."
                on:keydown=on_key
                on:blur=move |_| hover.set(None)
                on:pointermove=on_move
                on:pointerleave=on_leave
            >
                <svg
                    class="ui-line-chart__svg"
                    viewBox=format!("0 0 {W} {h}")
                    preserveAspectRatio="none"
                    aria-hidden="true"
                >
                    {grid.into_iter().map(|gy| view! {
                        <line class="ui-line-chart__grid" x1="0" x2=W.to_string() y1=gy.to_string() y2=gy.to_string()/>
                    }).collect_view()}
                    {paths.into_iter().map(|(d, color, dashed)| view! {
                        <path
                            class="ui-line-chart__line"
                            class:ui-line-chart__line--dashed=dashed
                            d=d
                            style=format!("stroke:{color}")
                        />
                    }).collect_view()}
                </svg>
                {(!empty).then(|| view! {
                    <div class="ui-line-chart__yaxis">
                        <span>{ymax_label}</span>
                        <span>{ymin_label}</span>
                    </div>
                })}
                {scrub}
            </div>
            {empty.then(|| view! { <p class="empty-note">"No readings available for this period."</p> })}
            {(!empty && !x_ticks.is_empty()).then(|| view! {
                <div class="ui-line-chart__xaxis">
                    {x_ticks.into_iter().map(|t| view! { <span>{t}</span> }).collect_view()}
                </div>
            })}
            {(legend && !legend_items.is_empty()).then(|| view! {
                <div class="ui-line-chart__legend">
                    {legend_items.into_iter().map(|(label, color, dashed)| view! {
                        <span class="ui-line-chart__legend-item">
                            <span
                                class="ui-line-chart__swatch"
                                class:ui-line-chart__swatch--dashed=dashed
                                style=format!("background:{color}")
                            ></span>
                            {label}
                        </span>
                    }).collect_view()}
                </div>
            })}
        </div>
    }
}

/// Which of `n` points get a label under the chart: the first, the last and up
/// to three between them. On a short axis the steps are equal, or "Today,
/// Tomorrow, In 3 days, In 4 days" stands at even distances for uneven days.
fn axis_marks(n: usize) -> Vec<usize> {
    if n < 2 {
        return Vec::new();
    }
    let last = n - 1;
    let most = 5.min(n);
    let count = if n <= 12 {
        (2..=most)
            .rev()
            .find(|c| last.is_multiple_of(c - 1))
            .unwrap_or(2)
    } else {
        most
    };
    (0..count).map(|i| i * last / (count - 1)).collect()
}

fn bounds(pts: &[(f64, f64)]) -> (f64, f64, f64, f64) {
    if pts.is_empty() {
        return (0.0, 1.0, 0.0, 1.0);
    }
    let mut xmin = f64::INFINITY;
    let mut xmax = f64::NEG_INFINITY;
    let mut ymin = f64::INFINITY;
    let mut ymax = f64::NEG_INFINITY;
    for &(x, y) in pts {
        xmin = xmin.min(x);
        xmax = xmax.max(x);
        ymin = ymin.min(y);
        ymax = ymax.max(y);
    }
    // Pad the y-range a touch so peaks don't clip the top edge; never
    // pad below zero for non-negative data (a "-11 min" axis label is
    // nonsense).
    let pad = ((ymax - ymin) * 0.08).max(if ymax == ymin { 1.0 } else { 0.0 });
    let padded_min = if ymin >= 0.0 {
        (ymin - pad).max(0.0)
    } else {
        ymin - pad
    };
    (xmin, xmax, padded_min, ymax + pad)
}

#[cfg(test)]
mod axis_tests {
    use super::axis_marks;

    #[test]
    fn a_short_axis_is_marked_at_equal_steps() {
        assert_eq!(axis_marks(7), [0, 2, 4, 6]);
        assert_eq!(axis_marks(5), [0, 1, 2, 3, 4]);
        assert_eq!(axis_marks(2), [0, 1]);
        assert_eq!(axis_marks(30), [0, 7, 14, 21, 29]);
        assert!(axis_marks(1).is_empty());
    }
}
