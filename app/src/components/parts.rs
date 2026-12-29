// /parts. Every shared part (`ui/`) in each of its states, on one page. The
// browser suite photographs it in both themes at phone and desktop width
// (`smoke.spec.ts`), so a part that drifts is seen before a page is.
//
// It is in no menu, and only the demo and a development build have it: an
// ordinary installation answers that there is no such page. What an
// installation pays is a few kB in the second file of the program, which comes
// after the page has settled. Leaving it out of the program would take a second
// image for the demo, and the demo would then no longer show what is released.
//
// Nothing here is stored. Only a photo put on the photo field would be sent, and
// the demo takes none.

use leptos::prelude::*;

use crate::components::settings_ui::{BadgeTone, SettingsBadge};
use crate::components::ui::line_chart::SoilProjectionChart;
use crate::components::ui::{
    fixed, use_toast, Button, ChartKey, Checks, Choice, ConfirmSheet, Days, Disclosure, EmptyState,
    Fact, FormActions, FormField, FormPart, FormRow, HelpHint, Icon, LineChart, LinkRow,
    NumberInput, Opt, PageHead, Panel, PhotoField, SaveBar, SecretInput, SegmentedControl, Series,
    Sheet, SheetVariant, Skeleton, SkeletonRows, Slider, Sparkline, StatTile, Stepper, Switch,
    TemperatureValue, Toggle, ViewSwitch,
};
use crate::components::units_fmt::Dimension;
use crate::docs::doc_url;
use crate::install_facts::InstallFacts;

/// The icon set, in the order of `ui/icon.rs`.
const ICONS: &[&str] = &[
    "brand",
    "weather",
    "droplet",
    "check-circle",
    "clock",
    "sprinkler",
    "sprinkler-off",
    "zones",
    "budget",
    "history",
    "simulator",
    "rule-lab",
    "rules",
    "more",
    "sources",
    "controllers",
    "location",
    "ban",
    "calendar",
    "llm",
    "bell",
    "settings",
    "units",
    "theme",
    "advanced",
    "wizard",
    "external",
    "info",
    "play",
    "stop",
    "pause",
    "plus",
    "minus",
    "check",
    "x",
    "chevron-right",
    "chevron-down",
    "chevron-up",
    "arrow-up",
    "arrow-down",
    "refresh",
    "download",
    "print",
    "sun",
    "cloud",
    "cloud-sun",
    "cloud-rain",
    "cloud-snow",
    "cloud-lightning",
    "cloud-fog",
    "wind",
    "thermometer",
    "gauge",
    "moon",
    "cloud-moon",
    "activity",
    "hail",
    "cloud-drizzle",
    "snowflake",
    "sunrise",
    "sunset",
    "chevron-left",
    "smartphone",
    "share",
    "home",
    "wifi-off",
    "alert-triangle",
    "zap",
    "search",
    "eye",
    "eye-off",
    "leaf",
];

#[component]
pub fn PartsPage() -> impl IntoView {
    let served = InstallFacts::current().demo || cfg!(debug_assertions);
    if !served {
        return view! { <crate::app::NotFound/> }.into_any();
    }
    let bar = RwSignal::new("none".to_string());
    view! {
        <div class="parts-page">
            <PageHead title="Parts" intro="Every shared part of LocalSky in each of its states. Nothing here changes a setting."/>
            <div class="parts-page__sheet">
                <Buttons/>
                <Switches/>
                <Fields/>
            <LongForm/>
                <Readings/>
                <Charts/>
                <Sections/>
                <Waiting/>
                <OnTop bar/>
                <Icons/>
            </div>
            <SaveBar
                visible=Signal::derive(move || bar.get() != "none")
                saving=Signal::derive(move || bar.get() == "saving")
                edits=Signal::stored(0)
                problem=Signal::derive(move || if bar.get() == "problem" {
                    "Not saved: the server did not answer. What you typed is still here.".to_string()
                } else {
                    String::new()
                })
                behind=Signal::derive(move || bar.get() == "behind")
                on_save=Callback::new(move |()| bar.set("none".into()))
                on_discard=Callback::new(move |()| bar.set("none".into()))
            />
        </div>
    }
    .into_any()
}

/// One state or group of states, under its name.
#[component]
fn Sample(name: &'static str, children: Children) -> impl IntoView {
    view! {
        <div class="parts-state">
            <h3 class="parts-state__name">{name}</h3>
            {children()}
        </div>
    }
}

#[component]
fn Buttons() -> impl IntoView {
    let kinds = [
        ("primary", "The main action"),
        ("secondary", "Any other action"),
        ("ghost", "A quiet action"),
        ("danger", "Cannot be undone"),
    ];
    view! {
        <Panel title="Buttons">
            {kinds.into_iter().map(|(variant, name)| view! {
                <Sample name=name>
                    <div class="u-wrap-row">
                        <Button variant=variant>"Save"</Button>
                        <Button variant=variant icon="plus">"Add"</Button>
                        <Button variant=variant loading=true>"Busy"</Button>
                        <Button variant=variant disabled=true>"Disabled"</Button>
                    </div>
                </Sample>
            }).collect_view()}
            <Sample name="Sizes, a link, full width">
                <div class="u-wrap-row u-mb3-only">
                    <Button variant="secondary" size="sm">"Small"</Button>
                    <Button variant="secondary">"Medium"</Button>
                    <Button variant="secondary" size="lg">"Large"</Button>
                    <Button variant="secondary" href="/">"A link"</Button>
                </div>
                <Button variant="secondary" block=true>"Full width"</Button>
            </Sample>
        </Panel>
    }
}

#[component]
fn Switches() -> impl IntoView {
    let on = RwSignal::new(true);
    let level = RwSignal::new("auto".to_string());
    let shown = RwSignal::new("week".to_string());
    let sets = [("auto", "Auto"), ("skip", "Skip"), ("run", "Run")];
    let sets = sets.map(|(value, label)| (value.to_string(), label.to_string()));
    view! {
        <Panel title="Switches and choices">
            <div class="settings-rows">
                <Toggle id="parts-toggle-on" checked=RwSignal::new(true) label="On"/>
                <Toggle id="parts-toggle-off" checked=RwSignal::new(false) label="Off"
                    helptext="A line that says what it does."/>
                <Toggle id="parts-toggle-on-disabled" checked=RwSignal::new(true) label="On, not to be changed" disabled=true/>
                <Toggle id="parts-toggle-off-disabled" checked=RwSignal::new(false) label="Off, not to be changed" disabled=true/>
            </div>
            <Sample name="A switch alone in a row">
                <Switch on=on name="A switch alone" on_press=Callback::new(move |()| on.update(|on| *on = !*on))/>
            </Sample>
            <Sample name="One of a few">
                <SegmentedControl value=level options=Vec::from(sets) aria_label="One of a few"/>
            </Sample>
            <Sample name="Views of the same thing">
                <ViewSwitch shown=shown aria_label="Views"
                    options=vec![("day", "Day"), ("week", "Week"), ("month", "Month")]
                    go=Callback::new(move |view: String| shown.set(view))/>
            </Sample>
        </Panel>
    }
}

#[component]
fn Fields() -> impl IntoView {
    let secret = RwSignal::new("a-secret-key".to_string());
    view! {
        <Panel title="Form fields">
            <div class="parts-fields">
                <FormField label="Text">
                    <input class="ui-input" type="text" value="Front lawn"/>
                </FormField>
                <FormField label="With a hint" helptext="Says what the label does not.">
                    <input class="ui-input" type="text" placeholder="For example Back yard"/>
                </FormField>
                <FormField label="With a mistake" error=Signal::derive(|| Some("Enter a number from 1 to 60.".to_string()))>
                    <input class="ui-input" type="text" value="ninety"/>
                </FormField>
                <FormField label="Not to be changed">
                    <input class="ui-input" type="text" value="Set by the controller" disabled/>
                </FormField>
                <FormField label="A list">
                    <select class="ui-input">
                        <option>"Clay loam"</option>
                        <option>"Sand"</option>
                    </select>
                </FormField>
                <FormField label="A secret">
                    <SecretInput value=secret on_input=Callback::new(move |v: String| secret.set(v))/>
                </FormField>
                <FormField label="A number">
                    <Stepper value=RwSignal::new(12.0) min=0.0 max=60.0 suffix=" min" aria_label="A number"/>
                </FormField>
                <FormField label="A share">
                    <Slider value=RwSignal::new(40.0) min=0.0 max=100.0 step=5.0 suffix="%" aria_label="A share"/>
                </FormField>
                <FormField label="A photo, none yet">
                    <PhotoField value=RwSignal::new(String::new())/>
                </FormField>
                <FormField label="A photo">
                    <PhotoField value=RwSignal::new(crate::base::url("/brand-mark.svg"))/>
                </FormField>
            </div>
        </Panel>
    }
}

/// A form as the side panels have it: fields under headings, no boxes.
#[component]
fn LongForm() -> impl IntoView {
    let plant = RwSignal::new("fescue".to_string());
    let unknown = RwSignal::new("clover".to_string());
    let depth = RwSignal::new(Some(1.0));
    let unit = RwSignal::new("mm".to_string());
    view! {
        <Panel title="A long form">
            <FormField label="One out of a list">
                <Choice
                    value=plant
                    options=Signal::stored(vec![
                        Opt::of("Lawns", "bermuda", "Bermuda"),
                        Opt::of("Lawns", "fescue", "Tall fescue"),
                        Opt::of("Beds", "shrubs", "Shrubs"),
                    ])
                />
            </FormField>
            <FormPart title="A part of it" intro="A line under the heading, when the fields need one.">
                <FormField label="A stored word the list does not have">
                    <Choice value=unknown options=fixed(&[("fescue", "Tall fescue")])/>
                </FormField>
                <FormField label="A number in the viewer's unit">
                    <NumberInput value=depth on_input=Callback::new(move |v| depth.set(v)) dim=Dimension::Depth/>
                </FormField>
                <p class="form-effect">"What the setting above does."</p>
            </FormPart>
            <FormPart title="More than one">
                <FormField label="Days">
                    <Days value=RwSignal::new(vec![1, 4]) name="Days"/>
                </FormField>
                <Checks
                    value=RwSignal::new(vec!["front".to_string()])
                    options=fixed(&[("front", "Front lawn"), ("back", "Back lawn"), ("beds", "Flower beds")])
                    name="Zones"
                />
            </FormPart>
            <FormPart title="Several of a kind">
                <FormRow name="Rain today" on_remove=Callback::new(|()| {})>
                    <FormField label="Topic">
                        <input class="ui-input" type="text" value="yard/gauge/rain"/>
                    </FormField>
                    <FormField label="The device reports it in">
                        <Choice value=unit options=fixed(&[("in", "in"), ("mm", "mm")])/>
                    </FormField>
                </FormRow>
                <FormRow name="Soil moisture" on_remove=Callback::new(|()| {})>
                    <FormField label="Topic">
                        <input class="ui-input" type="text" value="yard/soil/bed"/>
                    </FormField>
                </FormRow>
            </FormPart>
            <FormActions why=Signal::stored("Choose at least one day.".to_string())>
                <Button variant="secondary">"Cancel"</Button>
                <Button variant="primary">"Add schedule"</Button>
            </FormActions>
        </Panel>
    }
}

#[component]
fn Readings() -> impl IntoView {
    view! {
        <Panel title="Readings and facts">
            <Sample name="Measured now">
                <div class="panel-substats">
                    <StatTile label="Humidity" value="54" unit="%"/>
                    <StatTile label="Dew point" temperature_f=Signal::derive(|| 57.0)/>
                    <StatTile label="Soil" value="31" unit="%" detail="Dry" accent="var(--accent-warm)"/>
                </div>
            </Sample>
            <Sample name="Beside its name">
                <StatTile layout="inline" label="Wind" value="6" unit="mph"/>
            </Sample>
            <Sample name="A temperature, and one that is missing">
                <div class="u-wrap-row">
                    <TemperatureValue value=Signal::derive(|| 72.0)/>
                    <TemperatureValue value=Signal::derive(|| f64::NAN)/>
                </div>
            </Sample>
            <Sample name="Everything else with a name and a value">
                <dl class="facts">
                    <Fact label="Watered" value="18 min"/>
                    <Fact label="Rain" value="0.42 in" note="since Monday"/>
                    <Fact label="Soil" value="Wet enough" tone="is-good"/>
                    <Fact label="Needs" value="0.3 in" tone="is-need"/>
                    <Fact label="Battery" value="Low" tone="is-warn"/>
                    <Fact label="Last seen" value="-"/>
                </dl>
            </Sample>
        </Panel>
    }
}

#[component]
fn Charts() -> impl IntoView {
    let line = |start: f64, step: f64| {
        (0..8).map(move |day| (f64::from(day), start - step * f64::from(day)))
    };
    let days = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun", "Mon"];
    view! {
        <Panel title="Charts">
            <Sample name="Two lines">
                <LineChart
                    series=vec![
                        Series::new("Measured", "var(--chart-soil)", line(41.0, 1.5).collect()),
                        Series::new("Expected", "var(--chart-water)", line(38.0, 0.6).collect()).dashed(),
                    ]
                    height=160
                    y_unit="%"
                    x_labels=days.map(String::from).into()
                />
            </Sample>
            <Sample name="A projection">
                <SoilProjectionChart points=vec![34.0, 31.5, 29.0, 27.5]/>
            </Sample>
            <Sample name="A trend in a row">
                <Sparkline points=vec![4.0, 7.0, 5.0, 9.0, 12.0, 8.0, 10.0]/>
            </Sample>
            <Sample name="The key">
                <div class="chart-key">
                    <ChartKey label="Temperature" color="var(--chart-temperature)"/>
                    <ChartKey label="Rain" color="var(--chart-rain)" bars=true/>
                    <ChartKey label="Wind" color="var(--chart-wind)"/>
                </div>
            </Sample>
        </Panel>
    }
}

#[component]
fn Sections() -> impl IntoView {
    let state = view! { <SettingsBadge label="On".to_string() tone=BadgeTone::Good/> }.into_any();
    view! {
        <Panel title="A panel with its state and help" badge=state help_topic="history">
            <Sample name="Every state">
                <div class="u-wrap-row">
                    <SettingsBadge label="Default".to_string() tone=BadgeTone::Accent/>
                    <SettingsBadge label="Connected".to_string() tone=BadgeTone::Good/>
                    <SettingsBadge label="Off".to_string()/>
                    <SettingsBadge label="Stale".to_string() tone=BadgeTone::Warm/>
                    <SettingsBadge label="Not reachable".to_string() tone=BadgeTone::Danger/>
                </div>
            </Sample>
            <Sample name="Help beside a word">
                <HelpHint topic="water-budget"/>
            </Sample>
            <Sample name="Sections that open">
                <Disclosure label="Closed" meta="3 days">
                    <p>"An explanation, the evidence behind a decision, or one day of a log."</p>
                </Disclosure>
                <Disclosure label="Open" open=true>
                    <p>"An explanation, the evidence behind a decision, or one day of a log."</p>
                </Disclosure>
                <Disclosure label="Inside a panel" quiet=true>
                    <p>"A line of text with its arrow."</p>
                </Disclosure>
            </Sample>
            <Sample name="Rows that lead somewhere">
                <div class="link-rows">
                    <LinkRow href="/settings" icon="settings" title="Settings" subtitle="A page of the app"/>
                    <LinkRow href=doc_url("index") icon="info" title="Guide" subtitle="Opens in a new tab" outside=true/>
                </div>
            </Sample>
        </Panel>
    }
}

#[component]
fn Waiting() -> impl IntoView {
    view! {
        <Panel title="Nothing yet, and on its way">
            <EmptyState icon="sprinkler" title="No zones yet" body="Add the first part of your yard, and LocalSky plans its water."
                cta_label="Go to Zones" cta_href="/zones"/>
            <Sample name="Where nothing is to be pressed">
                <p class="empty-note">"No watering in this period. The next morning run is shown here."</p>
            </Sample>
            <Sample name="A line, a block, a tile, a chart and rows on their way">
                <div class="parts-fields">
                    <Skeleton width="60%"/>
                    <Skeleton variant="block"/>
                    <Skeleton variant="tile"/>
                    <Skeleton variant="chart"/>
                    <SkeletonRows count=2/>
                </div>
            </Sample>
        </Panel>
    }
}

/// What comes over the page: one press each.
#[component]
fn OnTop(bar: RwSignal<String>) -> impl IntoView {
    let toast = use_toast();
    let (sheet, drawer) = (RwSignal::new(false), RwSignal::new(false));
    let (question, danger) = (RwSignal::new(false), RwSignal::new(false));
    let inside = RwSignal::new(false);
    let bars = [
        ("none", "None"),
        ("unsaved", "Unsaved"),
        ("saving", "Saving"),
        ("problem", "Not saved"),
        ("behind", "Out of date"),
    ];
    let bars = bars.map(|(value, label)| (value.to_string(), label.to_string()));
    let notices = Callback::new(move |_: leptos::ev::MouseEvent| {
        toast.info("Something to know.");
        toast.warn("Something to look at.");
        toast.undo(crate::voice::SAVED_LIVE, || {});
        let record = serde_json::json!({ "failure": { "code": "example" } });
        toast.error_details("It did not work, and this says why.", Some(record));
    });
    view! {
        <Panel title="What comes over the page">
            <div class="u-wrap-row u-mb3-only">
                <Button variant="secondary" on_click=Callback::new(move |_| sheet.set(true))>"Open a sheet"</Button>
                <Button variant="secondary" on_click=Callback::new(move |_| drawer.set(true))>"Open a side panel"</Button>
                <Button variant="secondary" on_click=Callback::new(move |_| question.set(true))>"Ask a question"</Button>
                <Button variant="secondary" on_click=Callback::new(move |_| danger.set(true))>"Ask before deleting"</Button>
                <Button variant="secondary" on_click=notices>"Show the notices"</Button>
            </div>
            <Sample name="The save bar">
                <SegmentedControl value=bar options=Vec::from(bars) aria_label="The save bar"/>
            </Sample>
            <Sheet open=sheet title="A sheet">
                <p>"One thing to read or decide, over the page it belongs to."</p>
            </Sheet>
            <Sheet open=drawer title="A side panel" variant=SheetVariant::Drawer>
                <FormField label="Name">
                    <input class="ui-input" type="text" value="Front lawn"/>
                </FormField>
                <Button variant="danger" on_click=Callback::new(move |_| inside.set(true))>"Remove"</Button>
                <ConfirmSheet visible=inside title="Remove it?" body="A question over the panel that asks it."
                    confirm_label="Remove it" danger=true on_confirm=Callback::new(|()| {})/>
            </Sheet>
            <ConfirmSheet visible=question title="Water now?" body="The front lawn runs for 18 minutes."
                confirm_label="Water now" on_confirm=Callback::new(|()| {})/>
            <ConfirmSheet visible=danger title="Delete the zone?" body="Its history stays. Its schedule and settings go."
                confirm_label="Delete the zone" danger=true on_confirm=Callback::new(|()| {})/>
        </Panel>
    }
}

#[component]
fn Icons() -> impl IntoView {
    view! {
        <Panel title="Icons">
            <ul class="parts-icons">
                {ICONS.iter().map(|name| view! {
                    <li><Icon name=*name size=24/>{*name}</li>
                }).collect_view()}
            </ul>
        </Panel>
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use std::path::Path;

    const THIS: &str = include_str!("parts.rs");

    /// Parts that stand on the page inside another one, or have nothing to see.
    const INSIDE: [(&str, &str); 3] = [
        (
            "ToastViewport",
            "the frame of the app holds it, and a press here fills it",
        ),
        ("DiagnosticDetails", "the notice of an error holds it"),
        ("LiveTab", "the browser tab shows it, not the page"),
    ];

    #[test]
    fn every_shared_part_is_on_the_page() {
        let mut seen = 0;
        let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/components/ui");
        for entry in std::fs::read_dir(ui).unwrap() {
            let path = entry.unwrap().path();
            let source = std::fs::read_to_string(&path).unwrap();
            for part in source.split("#[component]\npub fn ").skip(1) {
                let name = part.split('(').next().unwrap();
                seen += 1;
                assert!(
                    THIS.contains(&format!("<{name}"))
                        || INSIDE.iter().any(|(inside, _)| *inside == name),
                    "{name} ({}) is not on /parts",
                    path.display()
                );
            }
        }
        assert!(seen > 25, "only {seen} parts found");
    }

    #[test]
    fn every_icon_is_on_the_page() {
        let source = include_str!("ui/icon.rs");
        let arms: Vec<&str> = source
            .lines()
            .filter_map(|line| line.strip_prefix("        \"")?.split_once("\" => "))
            .map(|(name, _)| name)
            .collect();
        assert_eq!(ICONS, arms, "the icon set and its page differ");
    }
}
