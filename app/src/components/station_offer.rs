// The last card of a home without a weather station: what a station would add,
// said once, with the way to connect one. The other cards show only what
// LocalSky knows, so none of them has to explain an empty row.

use crate::components::ui::Button;
use crate::tempest::state::Snapshot;
use leptos::prelude::*;

#[component]
pub fn StationOffer(snap: ReadSignal<Snapshot>) -> impl IntoView {
    let has_irrigation = use_context::<crate::app::HasIrrigation>();
    view! {
        <Show when=move || !snap.with(Snapshot::has_station)>
            <section class="panel station-offer">
                <h2 class="panel-title">"What a weather station adds"</h2>
                <p>"Lightning near you, rain minute by minute, daylight brightness and the pressure trend, all measured at your place."</p>
                <Show when=move || has_irrigation.is_some_and(|h| !h.0.get())>
                    <p>"A sprinkler controller lets LocalSky water by this weather. You add both under Devices."</p>
                </Show>
                <Button variant="secondary" size="sm" href="/settings?section=devices">"Connect a station"</Button>
            </section>
        </Show>
    }
}
