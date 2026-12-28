// SettingsHelp. How to read the charts, and the guides by subject. The guide
// ships inside the image and is served from this installation, so every guide
// row opens without the internet and matches the running version.

use leptos::prelude::*;

use super::page::SettingsPage;
use crate::components::ui::{ChartKey, LinkRow, Panel};
use crate::docs::{doc_url, ISSUES_URL, README_URL};

#[component]
pub fn SettingsHelp() -> impl IntoView {
    view! {
        <SettingsPage
            title="Help & documentation"
            intro="How to read the charts, and the guide by subject."
        >
            <Panel title="Reading your dashboard">
                <p>"The key beside each plot names its measurement and units. Trend charts keep the same colors across screens."</p>
                <div class="chart-key">
                    <ChartKey label="Watering" color="var(--chart-water)"/>
                    <ChartKey label="Rain" color="var(--chart-rain)"/>
                    <ChartKey label="Temperature" color="var(--chart-temperature)"/>
                    <ChartKey label="Soil moisture" color="var(--chart-soil)"/>
                    <ChartKey label="Wind speed" color="var(--chart-wind)"/>
                    <ChartKey label="Pressure" color="var(--chart-pressure)"/>
                    <ChartKey label="Plant water use (ET)" color="var(--chart-et)"/>
                </div>
                <p>"Rain is teal before the threshold and amber beyond it. Rain beyond the ET goal is green. The watering status explains the final decision."</p>
                <p>"Blue: watering. Green: completed. Amber: skipped or paused. Gray: off or unknown. Red: a device fault."</p>
                <p>"Forecasts and projections are estimates. A missing reading is not zero. Radar and UV use their own labeled weather scales."</p>
                <p>"Explore History charts with a pointer or focus the plot and use the arrow keys. Home and End jump to the first and last day."</p>
            </Panel>
            <Panel title="The guide">
                <div class="link-rows">
                    <LinkRow
                        href=doc_url("getting-started")
                        icon="download"
                        title="Install and first start"
                        subtitle="Docker, the first start and the setup wizard."
                        outside=true
                    />
                    <LinkRow
                        href=doc_url("irrigation-engine")
                        icon="gauge"
                        title="How watering is decided"
                        subtitle="Plant water use, the weekly water budget and your rules."
                        outside=true
                    />
                    <LinkRow
                        href=doc_url("migrating-from-ha")
                        icon="home"
                        title="Moving from Home Assistant"
                        subtitle="Take over the watering from Home Assistant step by step."
                        outside=true
                    />
                    <LinkRow
                        href=doc_url("faq")
                        icon="info"
                        title="Questions and words"
                        subtitle="Short answers, and what the words in the app mean."
                        outside=true
                    />
                    <LinkRow
                        href=doc_url("index")
                        icon="search"
                        title="The whole guide"
                        subtitle="Every page. This copy came with your installation."
                        outside=true
                    />
                </div>
            </Panel>
            <Panel title="For developers and problems">
                <div class="link-rows">
                    <LinkRow
                        href=doc_url("api")
                        icon="advanced"
                        title="API reference"
                        subtitle="Read LocalSky's data and control it from your own programs."
                        outside=true
                    />
                    <LinkRow
                        href=ISSUES_URL
                        icon="alert-triangle"
                        title="Report a problem"
                        subtitle="Opens LocalSky's list of known problems on GitHub."
                        outside=true
                    />
                    <LinkRow
                        href=README_URL
                        icon="external"
                        title="Source code"
                        subtitle="Apache-2.0, on GitHub."
                        outside=true
                    />
                </div>
            </Panel>
        </SettingsPage>
    }
}
