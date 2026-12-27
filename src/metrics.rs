// A tiny zero-dependency metrics registry + Prometheus text exposition,
// scraped by the monitoring stack. Deliberately minimal: labeled counters
// (a BTreeMap keyed by metric name + the rendered label string) and unlabeled
// gauges, behind Mutexes, in a process-global OnceLock. No histograms yet --
// counters + a refresh-freshness gauge cover the first-cut signals (refresh rate,
// degraded-rate, verdict mix, controller errors). Adding a series later is a
// one-liner at the call site; only `render()` and the META tables know the shape.
//
// All mutators are best-effort: a poisoned lock silently drops the sample rather
// than panicking a hot path (metrics must never take down watering).

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex};

use crate::tasks::TaskHealth;

/// Counter metric names + HELP text. `render()` emits one TYPE block per entry,
/// then every sample whose name matches (or a single `name 0` so the series
/// always exists for scrapers/alerts even before the first event).
const COUNTER_META: &[(&str, &str)] = &[
    (
        "localsky_refresh_total",
        "Refresher ticks that produced a snapshot",
    ),
    (
        "localsky_refresh_degraded_total",
        "Refreshes whose decision ran on degraded inputs (stale/absent station or forecast)",
    ),
    (
        "localsky_verdict_total",
        "Irrigation decision verdicts by outcome",
    ),
    (
        "localsky_controller_errors_total",
        "Controller operation errors by controller and operation",
    ),
    (
        "localsky_source_fetch_total",
        "Outbound fetches per source and outcome (ok / error)",
    ),
    (
        "localsky_radar_tiles_total",
        "Radar tile answers per provider and result: hit (kept, or shared with a fetch under way), miss (fetched from the provider), refused (request budget spent), error",
    ),
    (
        "localsky_upstream_cache_total",
        "Kept outside answers by kind and result (memory / kept / kept_past_fresh / fetched / error)",
    ),
];

/// Gauge metric names + HELP text.
const GAUGE_META: &[(&str, &str)] = &[
    (
        "localsky_last_refresh_epoch",
        "Unix time of the last completed refresh (freshness; alert if it stops advancing)",
    ),
    (
        "localsky_radar_tile_cache_bytes",
        "Size of the kept radar tiles on disk",
    ),
];

/// Gauges that not every install measures. Until the first value is set they
/// are left out: a 0 would read as a measured one.
const UNMEASURED_GAUGES: &[&str] = &["localsky_radar_tile_cache_bytes"];

/// Histogram metric names + HELP text. One histogram today: outbound fetch
/// latency per source, recorded by `observe_fetch` around every poll-style
/// source's fetch.
const HISTOGRAM_META: &[(&str, &str)] = &[(
    "localsky_source_fetch_seconds",
    "Outbound fetch latency per source (every poll of a cloud, LAN or bus source)",
)];

/// Upper bounds of the latency buckets, seconds. A cloud forecast answers
/// in under a second; a LAN gateway in tens of milliseconds; the 30 s end
/// catches a provider that is timing out.
pub const FETCH_BUCKETS_S: [f64; 9] = [0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0];

#[derive(Debug, Clone, Default)]
struct Histogram {
    /// Cumulative counts per bucket in `FETCH_BUCKETS_S` order.
    buckets: [u64; FETCH_BUCKETS_S.len()],
    sum: f64,
    count: u64,
}

struct Registry {
    // (metric_name, rendered_labels) -> value. labels are "" or `k="v",k2="v2"`.
    counters: Mutex<BTreeMap<(&'static str, String), u64>>,
    gauges: Mutex<BTreeMap<&'static str, f64>>,
    histograms: Mutex<BTreeMap<(&'static str, String), Histogram>>,
}

/// The process-wide registry, the way every metrics library keeps one:
/// counters are incremented from adapters, handlers and tasks that share
/// nothing else, so the registry is the one static that is not a boot
/// handle in disguise.
static REGISTRY: LazyLock<Registry> = LazyLock::new(|| Registry {
    counters: Mutex::new(BTreeMap::new()),
    gauges: Mutex::new(BTreeMap::new()),
    histograms: Mutex::new(BTreeMap::new()),
});

fn registry() -> &'static Registry {
    &REGISTRY
}

/// Record one observation into a histogram.
pub fn observe(name: &'static str, labels: String, value: f64) {
    if let Ok(mut h) = registry().histograms.lock() {
        let entry = h.entry((name, labels)).or_default();
        for (i, bound) in FETCH_BUCKETS_S.iter().enumerate() {
            if value <= *bound {
                entry.buckets[i] += 1;
            }
        }
        entry.sum += value;
        entry.count += 1;
    }
}

/// Time one source fetch and record it: a count per source and outcome
/// (`localsky_source_fetch_total`) and the latency histogram
/// (`localsky_source_fetch_seconds`). Wraps the future so a source's
/// run loop changes one line to be instrumented.
pub async fn observe_fetch<T, E, F>(source: &str, fut: F) -> Result<T, E>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    let started = std::time::Instant::now();
    let out = fut.await;
    let secs = started.elapsed().as_secs_f64();
    let outcome = if out.is_ok() { "ok" } else { "error" };
    inc(
        "localsky_source_fetch_total",
        format!("{},{}", label("source", source), label("outcome", outcome)),
    );
    observe(
        "localsky_source_fetch_seconds",
        label("source", source),
        secs,
    );
    out
}

/// Where an answer that is kept across restarts came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UpstreamCacheResult {
    /// The memory cache, still fresh.
    Memory,
    /// The database, still fresh.
    Kept,
    /// Either of them, past its fresh time; a refresh runs behind it.
    KeptPastFresh,
    /// The outside service.
    Fetched,
    /// The outside service failed.
    Error,
}

/// Count one use of the kept answers (`localsky_upstream_cache_total`).
pub fn upstream_cache(kind: &str, result: UpstreamCacheResult) {
    let result = match result {
        UpstreamCacheResult::Memory => "memory",
        UpstreamCacheResult::Kept => "kept",
        UpstreamCacheResult::KeptPastFresh => "kept_past_fresh",
        UpstreamCacheResult::Fetched => "fetched",
        UpstreamCacheResult::Error => "error",
    };
    inc(
        "localsky_upstream_cache_total",
        format!("{},{}", label("kind", kind), label("result", result)),
    );
}

/// Escape a Prometheus label value (backslash, double-quote, newline).
fn esc(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// Render one label as `key="value"`. Caller joins multiples with `,`.
pub fn label(key: &str, value: &str) -> String {
    format!("{key}=\"{}\"", esc(value))
}

/// Increment a labeled counter by 1. `labels` is the already-joined label body
/// (e.g. `verdict="skip"`) or "" for an unlabeled counter.
pub fn inc(name: &'static str, labels: String) {
    inc_by(name, labels, 1);
}

/// Increment a labeled counter by `by`.
pub fn inc_by(name: &'static str, labels: String, by: u64) {
    if let Ok(mut c) = registry().counters.lock() {
        *c.entry((name, labels)).or_insert(0) += by;
    }
}

/// Set an unlabeled gauge.
pub fn set_gauge(name: &'static str, value: f64) {
    if let Ok(mut g) = registry().gauges.lock() {
        g.insert(name, value);
    }
}

fn render_gauges(out: &mut String, gauges: &BTreeMap<&'static str, f64>) {
    for (name, help) in GAUGE_META {
        let value = gauges.get(name).copied();
        if value.is_none() && UNMEASURED_GAUGES.contains(name) {
            continue;
        }
        out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} gauge\n"));
        out.push_str(&format!("{name} {}\n", value.unwrap_or(0.0)));
    }
}

/// Render the full registry in Prometheus text exposition format.
pub fn render() -> String {
    let mut out = String::new();
    let counters = registry().counters.lock().ok();

    for (name, help) in COUNTER_META {
        out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} counter\n"));
        let mut any = false;
        if let Some(c) = &counters {
            for ((n, labels), v) in c.iter() {
                if n == name {
                    any = true;
                    if labels.is_empty() {
                        out.push_str(&format!("{name} {v}\n"));
                    } else {
                        out.push_str(&format!("{name}{{{labels}}} {v}\n"));
                    }
                }
            }
        }
        if !any {
            out.push_str(&format!("{name} 0\n"));
        }
    }

    match registry().gauges.lock() {
        Ok(gauges) => render_gauges(&mut out, &gauges),
        Err(_) => render_gauges(&mut out, &BTreeMap::new()),
    }

    let histograms = registry().histograms.lock().ok();
    for (name, help) in HISTOGRAM_META {
        out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} histogram\n"));
        if let Some(h) = &histograms {
            for ((n, labels), hist) in h.iter() {
                if n != name {
                    continue;
                }
                let sep = if labels.is_empty() { "" } else { "," };
                for (i, bound) in FETCH_BUCKETS_S.iter().enumerate() {
                    out.push_str(&format!(
                        "{name}_bucket{{{labels}{sep}le=\"{bound}\"}} {}\n",
                        hist.buckets[i]
                    ));
                }
                out.push_str(&format!(
                    "{name}_bucket{{{labels}{sep}le=\"+Inf\"}} {}\n",
                    hist.count
                ));
                out.push_str(&format!("{name}_sum{{{labels}}} {}\n", hist.sum));
                out.push_str(&format!("{name}_count{{{labels}}} {}\n", hist.count));
            }
        }
    }
    out
}

/// The background tasks as `Tasks::report` has them at this moment.
pub fn render_tasks(tasks: &[TaskHealth]) -> String {
    let mut out = String::new();
    let mut series = |name: &str, kind: &str, help: &str, value: fn(&TaskHealth) -> u64| {
        out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}\n"));
        for task in tasks {
            let labels = label("task", &task.name);
            out.push_str(&format!("{name}{{{labels}}} {}\n", value(task)));
        }
    };
    series(
        "localsky_task_heartbeat_age_seconds",
        "gauge",
        "Time since each background task last gave a sign of life",
        |t| t.heartbeat_age_s,
    );
    series(
        "localsky_task_restarts_total",
        "counter",
        "How often each background task ended and was started again",
        |t| t.restarts,
    );
    out
}

/// The same without names, for a caller who may not see which tasks this
/// installation runs: how many are in each state, and every restart together.
pub fn render_task_totals(tasks: &[TaskHealth]) -> String {
    let mut out = String::from(
        "# HELP localsky_tasks Background tasks by state\n# TYPE localsky_tasks gauge\n",
    );
    for status in ["ok", "restarting", "stale"] {
        let count = tasks.iter().filter(|t| t.status == status).count();
        let labels = label("status", status);
        out.push_str(&format!("localsky_tasks{{{labels}}} {count}\n"));
    }
    let restarts: u64 = tasks.iter().map(|t| t.restarts).sum();
    out.push_str(&format!(
        "# HELP localsky_task_restarts_total How often background tasks ended and were started again\n\
         # TYPE localsky_task_restarts_total counter\n\
         localsky_task_restarts_total {restarts}\n"
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_fetch_is_counted_and_timed() {
        let ok: Result<u8, String> = observe_fetch("test_src", async { Ok(7) }).await;
        assert_eq!(ok, Ok(7));
        let err: Result<u8, String> = observe_fetch("test_src", async { Err("x".into()) }).await;
        assert!(err.is_err());
        let text = render();
        assert!(
            text.contains("localsky_source_fetch_total{source=\"test_src\",outcome=\"ok\"} 1"),
            "{text}"
        );
        assert!(
            text.contains("localsky_source_fetch_total{source=\"test_src\",outcome=\"error\"} 1"),
            "{text}"
        );
        assert!(
            text.contains("# TYPE localsky_source_fetch_seconds histogram"),
            "{text}"
        );
        assert!(
            text.contains(
                "localsky_source_fetch_seconds_bucket{source=\"test_src\",le=\"+Inf\"} 2"
            ),
            "{text}"
        );
        assert!(
            text.contains("localsky_source_fetch_seconds_count{source=\"test_src\"} 2"),
            "{text}"
        );
    }

    #[test]
    fn render_emits_zero_series_then_reflects_increments() {
        // A fresh metric name still appears (as 0) so alerts can reference it.
        let body = render();
        assert!(body.contains("# TYPE localsky_refresh_total counter"));
        assert!(
            body.contains("localsky_refresh_total 0") || body.contains("localsky_refresh_total ")
        );

        inc("localsky_refresh_total", String::new());
        inc("localsky_refresh_total", String::new());
        inc("localsky_verdict_total", label("verdict", "skip"));
        set_gauge("localsky_last_refresh_epoch", 1_782_000_000.0);
        let body = render();
        assert!(body.contains("localsky_refresh_total 2"));
        assert!(body.contains("localsky_verdict_total{verdict=\"skip\"} 1"));
        assert!(body.contains("# TYPE localsky_last_refresh_epoch gauge"));
        assert!(body.contains("localsky_last_refresh_epoch 1782000000"));
    }

    #[test]
    fn the_radar_cache_has_no_size_until_it_is_measured() {
        let name = "localsky_radar_tile_cache_bytes";
        let mut gauges = BTreeMap::new();
        let mut out = String::new();
        render_gauges(&mut out, &gauges);
        assert!(!out.contains(name), "{out}");
        assert!(out.contains("\nlocalsky_last_refresh_epoch 0\n"), "{out}");

        // An empty folder is a measured 0.
        gauges.insert(name, 0.0);
        let mut out = String::new();
        render_gauges(&mut out, &gauges);
        assert!(out.contains(&format!("\n{name} 0\n")), "{out}");
    }

    #[test]
    fn label_values_are_escaped() {
        assert_eq!(label("op", "run\"zone"), "op=\"run\\\"zone\"");
    }
}
