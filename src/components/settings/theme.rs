// SettingsTheme. Picks the active theme from a preset list and writes
// the choice to localStorage. The boot script in app.rs reads
// localStorage.theme synchronously on the next page load and applies
// the data-theme attribute before first paint.
//
// Lives client-side: this is a per-device preference, not a per-
// deployment config field, so no /api/config call is made.

use leptos::prelude::*;

use super::page::SettingsPage;
use crate::components::ui::{with_move, Button, Move};
use crate::config::schema::UiStyle;

/// One browser preference shared by the header and Settings. A header choice
/// must update an already-open Settings card without a reload (and vice versa).
#[derive(Clone, Copy)]
pub struct ThemePreference(pub RwSignal<String>);

#[derive(Clone, Copy)]
pub struct StylePreference(pub RwSignal<String>);

#[derive(Clone, Copy)]
pub struct ThemeUpgrade(pub RwSignal<bool>);

pub fn provide_theme() {
    let current = RwSignal::new("dark".to_string());
    provide_context(ThemePreference(current));
    let style = RwSignal::new("field".to_string());
    provide_context(StylePreference(style));
    provide_context(ThemeUpgrade(RwSignal::new(false)));
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let theme = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.document_element())
            .and_then(|h| h.get_attribute("data-theme"))
            .unwrap_or_else(|| "dark".to_string());
        current.set(theme);
        style.set(
            web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.document_element())
                .and_then(|h| h.get_attribute("data-style"))
                .unwrap_or_else(|| "field".to_string()),
        );
    });
}

/// Keep a choice in this browser. At once, not with the change of the colors: a
/// page that is reloaded or closed while they change must not lose it.
#[cfg(feature = "hydrate")]
fn remember(key: &str, id: &str) {
    if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(key, id);
    }
}

impl StylePreference {
    /// The owner's choice: the new colors open from the card that was picked.
    pub fn pick(self, id: &str) {
        if !matches!(id, "field" | "slate" | "classic") {
            return;
        }
        #[cfg(feature = "hydrate")]
        remember("style", id);
        if self.0.get_untracked() != id {
            let id = id.to_string();
            with_move(Move::Theme, move || self.show(&id));
        }
    }

    fn show(self, id: &str) {
        #[cfg(feature = "hydrate")]
        if let Some(html) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.document_element())
        {
            let _ = html.set_attribute("data-style", id);
        }
        self.0.set(id.to_string());
    }
}

/// The style of a browser that has not chosen one: what setup stamped into the
/// configuration (`ui.default_style`). A configured installation without the
/// stamp predates the theme picker, and its blue palette stays until the owner
/// chooses. A new install gets Field Green, and so does a demo, which isn't an
/// upgrade.
pub fn default_style(stamped: Option<UiStyle>, configured: bool, demo: bool) -> UiStyle {
    match stamped {
        Some(style) => style,
        None if configured && !demo => UiStyle::Classic,
        None => UiStyle::Field,
    }
}

/// `default_style` for the page being drawn. The shell writes it on `<html>`, so
/// the page starts in the style the program would give it.
#[cfg(feature = "ssr")]
pub fn page_style() -> &'static str {
    let cfg = use_context::<crate::first_frame::PageConfig>().and_then(|page| page.0);
    let stamped = cfg.as_ref().and_then(|cfg| cfg.ui.default_style);
    let configured = cfg.is_some_and(|cfg| cfg.deployment.location.is_set());
    let demo = crate::install_facts::InstallFacts::current().demo;
    default_style(stamped, configured, demo).id()
}

#[cfg(not(feature = "ssr"))]
pub fn page_style() -> &'static str {
    default_style(None, false, false).id()
}

impl ThemeUpgrade {
    /// Settle this browser's style once the installation is known. A stored
    /// choice (including one from the local 0.9.4 preview) always wins.
    /// True when this visit asks the owner to choose, so that nothing else does.
    #[cfg(feature = "hydrate")]
    pub fn resolve(
        self,
        style: StylePreference,
        stamped: Option<UiStyle>,
        configured: bool,
        demo: bool,
    ) -> bool {
        let storage = web_sys::window().and_then(|w| w.local_storage().ok().flatten());
        let saved = storage
            .as_ref()
            .and_then(|s| s.get_item("style").ok().flatten());
        if matches!(saved.as_deref(), Some("field" | "slate" | "classic")) {
            return false;
        }
        let default = default_style(stamped, configured, demo).id();
        style.show(default);
        if !configured {
            remember("style", default);
            return false;
        }
        // Not stored: nobody chose it. Only an installation from before the
        // new theme is asked.
        let asks = stamped.is_none() && !demo;
        if asks {
            self.0.set(true);
        }
        asks
    }
}

/// Inline, non-blocking upgrade choice, after the content of the Weather page.
/// A selection is explicit; merely opening the app never opts an existing
/// installation into the new appearance. "Decide later" asks again on the next
/// visit.
#[component]
pub fn ThemeUpgradeChoice() -> impl IntoView {
    let upgrade = expect_context::<ThemeUpgrade>();
    let style = expect_context::<StylePreference>();
    view! {
        <Show when=move || upgrade.0.get()>
            <section class="theme-upgrade" aria-labelledby="theme-upgrade-title">
                <div>
                    <h2 id="theme-upgrade-title">"Make yourself at home"</h2>
                    <p>"Keep the familiar blue theme or try Field Green, the new default. Your light or dark mode stays the same."</p>
                </div>
                <div class="theme-upgrade__choices">
                    {[("classic", "Keep Classic Blue", "Familiar navy and blue."),
                      ("field", "Use Field Green", "Paper, forest green, and serif headings.")].into_iter().map(|(id, label, detail)| view! {
                        <button type="button" class="theme-upgrade__option" on:click=move |_| {
                            style.pick(id);
                            upgrade.0.set(false);
                        }>
                            <span class="theme-upgrade__swatch" data-preview=id aria-hidden="true"></span>
                            <strong>{label}</strong><small>{detail}</small>
                        </button>
                    }).collect_view()}
                </div>
                <div class="theme-upgrade__footer">
                    <span>"You can change this at any time in Settings, Theme."</span>
                    <Button variant="ghost" on_click=Callback::new(move |_| upgrade.0.set(false))>"Decide later"</Button>
                </div>
            </section>
        </Show>
    }
}

pub fn use_theme() -> ThemePreference {
    use_context::<ThemePreference>()
        .unwrap_or_else(|| ThemePreference(RwSignal::new("dark".to_string())))
}

impl ThemePreference {
    /// The owner's choice: the new colors open from the control in use.
    pub fn pick(self, id: String) {
        if !matches!(id.as_str(), "dark" | "light" | "auto" | "hc") {
            return;
        }
        #[cfg(feature = "hydrate")]
        remember("theme", &id);
        if self.0.get_untracked() != id {
            with_move(Move::Theme, move || self.show(id));
        }
    }

    fn show(self, id: String) {
        #[cfg(feature = "hydrate")]
        if let Some(html) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.document_element())
        {
            if id == "dark" {
                let _ = html.remove_attribute("data-theme");
            } else {
                let _ = html.set_attribute("data-theme", &id);
            }
        }
        self.0.set(id);
    }
}

struct ThemePreset {
    id: &'static str,
    label: &'static str,
    helptext: &'static str,
    swatch_bg: &'static str,
    swatch_accent: &'static str,
    swatch_text: &'static str,
}

const PRESETS: &[ThemePreset] = &[
    ThemePreset {
        id: "dark",
        label: "Dark",
        helptext: "Dark surfaces, bright text.",
        swatch_bg: "#0d1413",
        swatch_accent: "#126089",
        swatch_text: "#e4e9df",
    },
    ThemePreset {
        id: "light",
        label: "Light",
        helptext: "Light surfaces, dark text.",
        swatch_bg: "#eeefe5",
        swatch_accent: "#126089",
        swatch_text: "#091a17",
    },
    ThemePreset {
        id: "auto",
        label: "Auto",
        helptext: "Follow OS preference.",
        swatch_bg: "linear-gradient(135deg, #0d1413 50%, #eeefe5 50%)",
        swatch_accent: "#126089",
        swatch_text: "#e4e9df",
    },
    ThemePreset {
        id: "hc",
        label: "High contrast",
        helptext: "Black and white with strong borders.",
        swatch_bg: "#000000",
        swatch_accent: "#5fb4ff",
        swatch_text: "#ffffff",
    },
];

/// Compact appearance choices for setup. Uses the same browser preferences as
/// Settings and the app header, including the pre-paint bootstrap on reload.
#[component]
pub fn AppearancePicker() -> impl IntoView {
    let theme = use_theme();
    let upgrade = use_context::<ThemeUpgrade>();
    let style = use_context::<StylePreference>()
        .unwrap_or_else(|| StylePreference(RwSignal::new("field".to_string())));
    view! {
        <div class="appearance-picker" role="group" aria-label="Appearance">
            <label>
                <span>"Theme"</span>
                <select class="ui-input" prop:value=move || style.0.get()
                    on:change=move |ev| {
                        style.pick(&event_target_value(&ev));
                        if let Some(upgrade) = upgrade { upgrade.0.set(false); }
                    }>
                    <option value="field">"Field Green"</option>
                    <option value="slate">"Slate"</option>
                    <option value="classic">"Classic Blue"</option>
                </select>
            </label>
            <label>
                <span>"Display mode"</span>
                <select class="ui-input" prop:value=move || theme.0.get()
                    on:change=move |ev| theme.pick(event_target_value(&ev))>
                    {PRESETS.iter().map(|p| view! {
                        <option value=p.id>{p.label}</option>
                    }).collect_view()}
                </select>
            </label>
        </div>
    }
}

#[component]
pub fn SettingsTheme() -> impl IntoView {
    let theme = use_theme();
    let upgrade = use_context::<ThemeUpgrade>();
    let current = theme.0;
    let style = use_context::<StylePreference>()
        .unwrap_or_else(|| StylePreference(RwSignal::new("field".to_string())));

    view! {
        <SettingsPage
            title="Theme"
            help="theme"
            intro="A theme and a display mode, saved on this browser."
        >

            <section aria-label="Theme">
            <h2 class="theme-section-title">"Theme"</h2>
            <div class="theme-grid theme-styles">
                {[("field", "Field Green", "The new default. Paper, forest green, and serif headings."),
                  ("slate", "Slate", "Blue and teal, cool surfaces, and sans-serif headings."),
                  ("classic", "Classic Blue", "The familiar navy and blue palette from earlier releases.")]
                    .into_iter().map(|(id, label, description)| view! {
                        <button type="button" class="theme-card" class:theme-card--active=move || style.0.get() == id
                            aria-pressed=move || style.0.get() == id on:click=move |_| {
                                style.pick(id);
                                if let Some(upgrade) = upgrade { upgrade.0.set(false); }
                            }>
                            <div class="theme-style-preview" data-preview=id aria-hidden="true">
                                <span>"LocalSky"</span><strong>"A good day to grow."</strong>
                                <div><i></i><i></i><i></i></div>
                            </div>
                            <div class="theme-card__label">{label}</div>
                            <div class="theme-card__helptext">{description}</div>
                        </button>
                    }).collect_view()}
            </div>
            </section>
            <section aria-label="Display mode">
            <h2 class="theme-section-title">"Display mode"</h2>
            <div class="theme-grid theme-color-modes">
                {PRESETS.iter().map(|p| {
                    let id = p.id;
                    let label = p.label;
                    let helptext = p.helptext;
                    let bg = p.swatch_bg;
                    let accent = p.swatch_accent;
                    let text = p.swatch_text;
                    view! {
                        <button
                            type="button"
                            class="theme-card"
                            aria-pressed=move || if current.get() == id { "true" } else { "false" }
                            class:theme-card--active=move || current.get() == id
                            on:click=move |_| theme.pick(id.to_string())
                        >
                            <div class="theme-card__swatch" aria-hidden="true" style=move || {
                                let bg = if style.0.get() == "slate" {
                                    match id {
                                        "dark" => "#0f131a",
                                        "light" => "#edf2f8",
                                        "auto" => "linear-gradient(135deg, #0f131a 50%, #edf2f8 50%)",
                                        _ => bg,
                                    }
                                } else if style.0.get() == "classic" {
                                    match id {
                                        "dark" => "#0e121b",
                                        "light" => "#f6f9ff",
                                        "auto" => "linear-gradient(135deg, #0e121b 50%, #f6f9ff 50%)",
                                        _ => bg,
                                    }
                                } else { bg };
                                format!("background: {bg}")
                            }>
                                <span
                                    class="theme-card__swatch-accent"
                                    style=format!("background: {accent}")
                                ></span>
                                <span
                                    class="theme-card__swatch-text"
                                    style=format!("color: {text}")
                                >"Aa"</span>
                            </div>
                            <div class="theme-card__label">{label}</div>
                            <div class="theme-card__helptext">{helptext}</div>
                        </button>
                    }
                }).collect_view()}
            </div>
            </section>
        </SettingsPage>
    }
}

#[cfg(test)]
mod tests {
    use super::{default_style, UiStyle};

    #[test]
    fn only_an_upgraded_installation_starts_blue() {
        let of = |configured, demo| default_style(None, configured, demo).id();
        assert_eq!(of(true, false), "classic");
        assert_eq!(of(true, true), "field", "a demo");
        assert_eq!(of(false, false), "field", "a new install");
        assert_eq!(of(false, true), "field");
        // Set up by the wizard of this release: the theme setup was drawn in.
        let stamped = default_style(Some(UiStyle::Field), true, false);
        assert_eq!(stamped.id(), "field");
    }
}
