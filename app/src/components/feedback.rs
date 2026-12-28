// Feedback affordance. The last quiet row of a page, which opens a small
// composer: pick Bug or Idea, describe it, and "Open on GitHub" builds a
// prefilled issue with the instance's diagnostic context (version, build,
// API, mode, route, viewport) appended. Two more things are offered, both
// the reporter's choice: a settings summary, shown word for word before it
// is part of the issue, and the diagnostics file as a download. Nothing
// leaves the browser until the user submits the issue on GitHub themselves,
// which keeps the no-telemetry promise intact.

use leptos::prelude::*;

use crate::components::ui::{Button, Icon, Sheet, Toggle};
use crate::docs::REPO_URL;

/// The longest issue address the sheet opens. Browsers and GitHub both take
/// a little more; past it the summary is cut, never the reporter's words.
const ADDRESS_LIMIT: usize = 7_000;
const CUT_LINE: &str = "- (cut here: the issue address has no room for the rest)";

/// JavaScript's encodeURIComponent, so the length of an address is known
/// wherever this runs.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The prefilled GitHub issue.
fn issue_address(is_bug: bool, text: &str, environment: &str, summary: Option<&str>) -> String {
    let first_line: String = text.lines().next().unwrap_or("").chars().take(70).collect();
    let title = match (first_line.is_empty(), is_bug) {
        (false, _) => first_line.as_str(),
        (true, true) => "LocalSky feedback: bug",
        (true, false) => "LocalSky feedback: idea",
    };
    let label = if is_bug { "bug" } else { "enhancement" };
    let mut body = format!(
        "{text}\n\n---\n**Environment** (auto-filled by the in-app feedback button)\n{environment}\n"
    );
    if let Some(summary) = summary {
        body.push_str(&format!(
            "\n**Settings summary** (included by the reporter)\n{summary}\n"
        ));
    }
    format!(
        "{REPO_URL}/issues/new?title={}&body={}&labels={label}",
        encode(title),
        encode(&body),
    )
}

/// The summary as it goes into the issue: all of it, or cut at a line end
/// with a last line that says so when the address would grow too long.
fn fit_summary(is_bug: bool, text: &str, environment: &str, summary: &str) -> String {
    let fits = |s: &str| issue_address(is_bug, text, environment, Some(s)).len() < ADDRESS_LIMIT;
    if fits(summary) {
        return summary.to_string();
    }
    let lines: Vec<&str> = summary.lines().collect();
    (0..lines.len())
        .rev()
        .map(|keep| {
            let mut kept = lines[..keep].to_vec();
            kept.push(CUT_LINE);
            kept.join("\n")
        })
        .find(|cut| fits(cut))
        .unwrap_or_else(|| CUT_LINE.to_string())
}

/// GET a diagnostics route as text. The error is the sentence to show, and
/// whether the server refused this person rather than failed.
#[cfg(feature = "hydrate")]
async fn read(path: &str, what: &str) -> Result<String, (String, bool)> {
    let failed = |why: &str| format!("{what} could not be read: {why} Try again.");
    let resp = gloo_net::http::Request::get(path)
        .send()
        .await
        .map_err(|_| (failed("LocalSky did not answer."), false))?;
    match resp.status() {
        200..=299 => resp
            .text()
            .await
            .map_err(|_| (failed("the answer broke off."), false)),
        401 | 403 => Err((
            format!("{what} needs a sign-in. Sign in, then open Feedback again."),
            true,
        )),
        status => Err((failed(&format!("LocalSky answered HTTP {status}.")), false)),
    }
}

/// Hand a text to the browser as a file to save.
#[cfg(feature = "hydrate")]
fn save_file(name: &str, text: &str) -> Option<()> {
    use wasm_bindgen::{JsCast, JsValue};
    let parts = js_sys::Array::of1(&JsValue::from_str(text));
    let blob = web_sys::Blob::new_with_str_sequence(&parts).ok()?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).ok()?;
    let link: web_sys::HtmlAnchorElement = web_sys::window()?
        .document()?
        .create_element("a")
        .ok()?
        .dyn_into()
        .ok()?;
    link.set_href(&url);
    link.set_download(name);
    link.click();
    // The browser reads the address after the click; free it well after.
    let _ = set_timeout(
        move || {
            let _ = web_sys::Url::revoke_object_url(&url);
        },
        std::time::Duration::from_secs(60),
    );
    Some(())
}

#[component]
pub fn Feedback() -> impl IntoView {
    let open = RwSignal::new(false);
    let kind = RwSignal::new("bug".to_string());
    let text = RwSignal::new(String::new());
    // Diagnostic context, fetched once when the sheet first opens. Read
    // and written only inside hydrate-gated code; unused in SSR builds.
    let ctx = RwSignal::new(String::new());
    // Whether this person may read diagnostics at all. Asked each time the
    // sheet opens, with a HEAD that collects nothing.
    let allowed = RwSignal::new(false);
    let include = RwSignal::new(false);
    let summary = RwSignal::new(None::<String>);
    let summary_error = RwSignal::new(String::new());
    let saving = RwSignal::new(false);
    let save_error = RwSignal::new(String::new());
    let is_bug = move || kind.get() == "bug";
    // What the sheet shows and what the issue gets are this one text.
    let included = Memo::new(move |_| {
        let summary = summary.get().filter(|_| include.get())?;
        Some(text.with(|t| ctx.with(|c| fit_summary(is_bug(), t, c, &summary))))
    });

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if !open.get() {
            return;
        }
        leptos::task::spawn_local(async move {
            use gloo_net::http::{Method, RequestBuilder};
            let answer = RequestBuilder::new("/api/v1/diagnostics")
                .method(Method::HEAD)
                .send()
                .await;
            allowed.set(answer.is_ok_and(|r| r.ok()));
        });
    });

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if !open.get() || !ctx.get_untracked().is_empty() {
            return;
        }
        leptos::task::spawn_local(async move {
            let mut lines: Vec<String> = Vec::new();
            if let Ok(resp) = gloo_net::http::Request::get("/api/v1/info").send().await {
                if let Ok(v) = resp.json::<serde_json::Value>().await {
                    let g = |k: &str| {
                        v.get(k)
                            .and_then(|x| x.as_str().map(str::to_string).or(Some(x.to_string())))
                            .unwrap_or_default()
                    };
                    let build: String = g("build_revision").chars().take(7).collect();
                    lines.push(format!("- LocalSky: {} ({build})", g("service_version")));
                    lines.push(format!("- API: {}", g("api_version")));
                    lines.push(format!("- Demo mode: {}", g("demo")));
                }
            }
            if let Some(win) = web_sys::window() {
                if let Ok(path) = win.location().pathname() {
                    lines.push(format!("- Page: {path}"));
                }
                lines.push(format!(
                    "- Viewport: {}x{}",
                    win.inner_width()
                        .ok()
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0) as i32,
                    win.inner_height()
                        .ok()
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0) as i32,
                ));
                lines.push(format!(
                    "- Browser: {}",
                    win.navigator().user_agent().unwrap_or_default()
                ));
            }
            ctx.set(lines.join("\n"));
        });
    });

    let toggle_summary = move |on: bool| {
        summary.set(None);
        summary_error.set(String::new());
        #[cfg(not(feature = "hydrate"))]
        let _ = on;
        #[cfg(feature = "hydrate")]
        if on {
            leptos::task::spawn_local(async move {
                let answer = read("/api/v1/diagnostics/summary", "The settings summary")
                    .await
                    .and_then(|body| {
                        serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v["text"].as_str().map(str::to_string))
                            .ok_or((
                                "The settings summary could not be read. Try again.".to_string(),
                                false,
                            ))
                    });
                match answer {
                    // Switched off again while the request ran: keep nothing.
                    _ if !include.get_untracked() => {}
                    Ok(text) => summary.set(Some(text)),
                    Err((message, refused)) => {
                        include.set(false);
                        summary_error.set(message);
                        if refused {
                            allowed.set(false);
                        }
                    }
                }
            });
        }
    };

    let download = move |_| {
        saving.set(true);
        save_error.set(String::new());
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            match read("/api/v1/diagnostics", "The diagnostics file").await {
                Ok(body) => {
                    let now = String::from(js_sys::Date::new_0().to_iso_string());
                    let name = format!("localsky-diagnostics-{}.json", &now[..10]);
                    if save_file(&name, &body).is_none() {
                        save_error.set("The browser did not accept the file. Try again.".into());
                    }
                }
                Err((message, _)) => save_error.set(message),
            }
            saving.set(false);
        });
    };

    let submit = move |_| {
        #[cfg(feature = "hydrate")]
        {
            let url = issue_address(
                kind.get_untracked() == "bug",
                &text.get_untracked(),
                &ctx.get_untracked(),
                included.get_untracked().as_deref(),
            );
            if let Some(win) = web_sys::window() {
                let _ = win.open_with_url_and_target(&url, "_blank");
            }
        }
        open.set(false);
        text.set(String::new());
        include.set(false);
        summary.set(None);
    };

    view! {
        <div class="beta-fb">
            <button
                type="button"
                class="beta-fb__pill"
                on:click=move |_| open.update(|o| *o = !*o)
                aria-expanded=move || open.get().to_string()
                aria-controls="beta-fb-sheet"
            >
                <Icon name="zap" size=14/>
                "Feedback"
            </button>
        </div>
            <Sheet open title="Send feedback".to_string() id="beta-fb-sheet">
                    <p class="beta-fb__sub">
                        "Report a problem or suggest an improvement."
                    </p>
                    <div class="beta-fb__kind" role="group" aria-label="Feedback type">
                        <button
                            type="button"
                            class="beta-fb__kind-btn"
                            class:is-active=move || kind.get() == "bug"
                            aria-pressed=move || kind.get() == "bug"
                            on:click=move |_| kind.set("bug".into())
                        >"Something broke"</button>
                        <button
                            type="button"
                            class="beta-fb__kind-btn"
                            class:is-active=move || kind.get() == "idea"
                            aria-pressed=move || kind.get() == "idea"
                            on:click=move |_| kind.set("idea".into())
                        >"I have an idea"</button>
                    </div>
                    <textarea
                        class="beta-fb__text"
                        aria-label="Your feedback"
                        rows="4"
                        placeholder="What happened, or what would make this better? First line becomes the title."
                        prop:value=move || text.get()
                        on:input=move |ev| text.set(event_target_value(&ev))
                    ></textarea>
                    <Show when=move || allowed.get()>
                        <Toggle
                            id="beta-fb-include"
                            checked=include
                            label="Include a settings summary"
                            helptext="Adds device and service kinds and what is switched on. No names, addresses, keys, coordinates or log text."
                            on_change=Callback::new(toggle_summary)
                        />
                    </Show>
                    <Show when=move || include.get()>
                        <p class="beta-fb__note" role="status">
                            {move || if included.get().is_some() {
                                "These lines are added to the issue. The UTC offset and the regional services show your country or region."
                            } else {
                                "Reading your settings"
                            }}
                        </p>
                        <pre class="beta-fb__summary" role="region" tabindex="0" aria-label="Settings summary">
                            {move || included.get().unwrap_or_default()}
                        </pre>
                    </Show>
                    <Show when=move || !summary_error.with(String::is_empty)>
                        <p class="beta-fb__error" role="alert">{move || summary_error.get()}</p>
                    </Show>
                    <Button
                        variant="primary"
                        class="beta-fb__send"
                        loading=Signal::derive(move || include.get() && included.get().is_none())
                        on_click=Callback::new(submit)
                    >
                        <Icon name="external" size=14/>
                        "Open on GitHub"
                    </Button>
                    <p class="beta-fb__privacy">
                        "Opens a prefilled GitHub issue with your version and page attached. "
                        "Nothing is sent until you submit it there."
                    </p>
                    <Show when=move || allowed.get()>
                        <div class="beta-fb__file">
                            <Button
                                variant="secondary"
                                loading=saving
                                on_click=Callback::new(download)
                            >
                                "Download full diagnostics"
                            </Button>
                            <p class="beta-fb__note">
                                "Your settings, status, last watering decision and recent log. Passwords, keys, the ntfy topic and the sign-in allow list are removed. "
                                "Names, contact and network addresses, identifiers and your location are in it, so attach it to the issue only if they may be public. "
                                "Otherwise keep it for a maintainer who asks. LocalSky does not send it."
                            </p>
                            <Show when=move || !save_error.with(String::is_empty)>
                                <p class="beta-fb__error" role="alert">{move || save_error.get()}</p>
                            </Show>
                        </div>
                    </Show>
            </Sheet>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENVIRONMENT: &str = "- LocalSky: 1.1.3 (f090da6)\n- API: 2.7.0";

    fn long_summary() -> String {
        (0..30)
            .map(|i| format!("- Line {i}: open_meteo 1, nws 1, a value with some words in it"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_issue_holds_the_summary_only_when_there_is_one() {
        let without = issue_address(true, "Pump stuck\nIt hums.", ENVIRONMENT, None);
        assert!(without.contains("title=Pump%20stuck&body=Pump%20stuck%0AIt%20hums."));
        assert!(without.ends_with("&labels=bug"));
        assert!(without.contains("1.1.3%20(f090da6)"));
        assert!(!without.contains("Settings%20summary"));
        let with = issue_address(false, "", ENVIRONMENT, Some("- Zones: 4"));
        assert!(with.contains("title=LocalSky%20feedback%3A%20idea&"));
        assert!(with.contains(
            "**Settings%20summary**%20(included%20by%20the%20reporter)%0A-%20Zones%3A%204%0A"
        ));
    }

    /// The reporter's words stay whole; the summary gives way at a line end.
    #[test]
    fn a_long_report_cuts_the_summary_at_a_line_end_and_says_so() {
        let summary = long_summary();
        assert_eq!(
            fit_summary(true, "Short.", ENVIRONMENT, &summary),
            summary,
            "a short report leaves the summary alone"
        );
        let report = "The radar is empty. ".repeat(150);
        let cut = fit_summary(true, &report, ENVIRONMENT, &summary);
        let kept = cut.strip_suffix(CUT_LINE).expect("the last line says so");
        assert!(summary.starts_with(kept) && kept.ends_with('\n'));
        let address = issue_address(true, &report, ENVIRONMENT, Some(&cut));
        assert!(address.len() < ADDRESS_LIMIT);
        assert!(address.contains(&encode(&report)));
        // No room at all: the words still go whole, the summary is one line.
        let endless = "word ".repeat(2_000);
        assert_eq!(fit_summary(true, &endless, ENVIRONMENT, &summary), CUT_LINE);
    }
}
