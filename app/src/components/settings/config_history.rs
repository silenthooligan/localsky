// Settings, Advanced: the versions LocalSky keeps of its own configuration.
// Every save puts the one before it away, and going back to one puts the
// present one away first, so a step back can be taken back the same way.

use leptos::prelude::*;

use crate::components::ui::{Button, ConfirmSheet, Panel, SkeletonRows};

/// One kept version: the configuration as it was until `until`.
#[derive(Clone, PartialEq)]
struct Version {
    ts: u32,
    until: i64,
}

impl Version {
    /// The day and the time, by the clock of whoever is looking.
    fn when(&self) -> String {
        format!(
            "{}, {}",
            crate::timefmt::format_md(self.until, ""),
            crate::timefmt::format_hm(self.until, "")
        )
    }
}

/// `on_restored` runs when another version has become the configuration,
/// `retry` reads the list again, and `seen` holds the revision it was read at.
#[component]
pub(super) fn ConfigHistory(
    on_restored: Callback<()>,
    retry: RwSignal<u32>,
    seen: RwSignal<Option<String>>,
) -> impl IntoView {
    // None until the list has been read.
    let versions = RwSignal::new(None::<Result<Vec<Version>, String>>);
    let chosen = RwSignal::new(None::<Version>);
    let confirm_open = RwSignal::new(false);
    let busy = RwSignal::new(false);
    #[cfg(feature = "hydrate")]
    let toast = crate::components::ui::use_toast();

    let read = move || {
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            let list = match fetch_versions().await {
                Ok((list, revision)) => {
                    seen.try_set(revision);
                    Ok(list)
                }
                Err(why) => Err(why),
            };
            versions.try_set(Some(list));
        });
    };
    Effect::new(move |_| {
        retry.track();
        read();
    });

    let go_back = Callback::new(move |()| {
        let Some(version) = chosen.get_untracked() else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        #[cfg(feature = "hydrate")]
        {
            busy.set(true);
            let seen = seen.get_untracked();
            leptos::task::spawn_local(async move {
                match crate::components::config_client::go_back_to(version.ts, seen).await {
                    Ok(outcome) => {
                        toast
                            .success(outcome.confirmation(&format!("Back to {}.", version.when())));
                        on_restored.try_run(());
                    }
                    Err(e) if e == crate::voice::CHANGED_ELSEWHERE => toast.error(
                        "Nothing was changed here, because the settings were changed somewhere else. The list is up to date now, so you can choose again.",
                    ),
                    Err(e) => toast.error(format!("Nothing was changed. {e}")),
                }
                read();
                busy.try_set(false);
            });
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = (version.ts, on_restored, seen);
    });

    let rows = move || {
        match versions.get() {
        None => view! { <SkeletonRows count=2/> }.into_any(),
        Some(Err(why)) => view! {
            <p class="settings-note" role="alert">{format!("The list could not be read: {why}")}</p>
            <Button variant="secondary" size="sm" on_click=Callback::new(move |_| {
                versions.set(None);
                read();
            })>"Retry"</Button>
        }
        .into_any(),
        Some(Ok(list)) if list.is_empty() => view! {
            <p class="empty-note">"No earlier version yet. The next save keeps the one before it."</p>
        }
        .into_any(),
        Some(Ok(list)) => view! {
            <p class="settings-note">
                "The configuration as it was until each of these times. The newest 20 are kept."
            </p>
            <ul class="quiet-list">
                {list.into_iter().map(|version| {
                    let when = version.when();
                    let label = format!("Go back to {when}");
                    view! {
                        <li class="quiet-list__row">
                            <span class="quiet-list__name">{when}</span>
                            <Button
                                variant="ghost"
                                size="sm"
                                aria_label=Signal::derive(move || label.clone())
                                disabled=Signal::derive(move || busy.get())
                                on_click=Callback::new(move |_| {
                                    chosen.set(Some(version.clone()));
                                    confirm_open.set(true);
                                })
                            >
                                "Go back"
                            </Button>
                        </li>
                    }
                }).collect_view()}
            </ul>
        }
        .into_any(),
    }
    };

    view! {
        <Panel title="Earlier versions">
            {rows}
            <ConfirmSheet
                visible=confirm_open
                title="Go back to this configuration?"
                body=Signal::derive(move || {
                    let when = chosen.get().map(|v| v.when()).unwrap_or_default();
                    format!(
                        "Zones, devices, schedules and rules become what they were until {when}. \
                         The present configuration is kept in this list, so you can return to it."
                    )
                })
                confirm_label=Signal::derive(|| "Go back".to_string())
                on_confirm=go_back
            />
        </Panel>
    }
}

/// The kept versions, newest first.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn versions_from(body: &serde_json::Value) -> Vec<Version> {
    let list = body.get("snapshots").and_then(|s| s.as_array());
    list.into_iter()
        .flatten()
        .filter_map(|s| {
            Some(Version {
                ts: u32::try_from(s.get("ts")?.as_u64()?).ok()?,
                until: s.get("applied_at_epoch")?.as_i64()?,
            })
        })
        .collect()
}

/// The list, and the revision of the settings it was read at.
#[cfg(feature = "hydrate")]
async fn fetch_versions() -> Result<(Vec<Version>, Option<String>), String> {
    let resp = gloo_net::http::Request::get("/api/v1/config/snapshots")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.ok() {
        let body = resp.text().await.unwrap_or_default();
        return Err(crate::components::settings_ui::load_error_message(
            resp.status(),
            &body,
        ));
    }
    let revision = crate::components::config_client::revision_of(&resp);
    let body = resp.json().await.map_err(|e| e.to_string())?;
    Ok((versions_from(&body), revision))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape `GET /api/v1/config/snapshots` answers with. This page showed
    /// an empty list for as long as nobody read it.
    #[test]
    fn the_servers_list_is_read_in_its_order() {
        let body = serde_json::json!({ "snapshots": [
            { "ts": 1_780_000_100_u32, "applied_at_epoch": 1_780_000_100_i64, "schema_version": 4, "note": null },
            { "ts": 1_780_000_000_u32, "applied_at_epoch": 1_780_000_000_i64, "schema_version": 4, "note": null },
        ]});
        let read = versions_from(&body);
        assert_eq!(
            read.iter().map(|v| v.ts).collect::<Vec<_>>(),
            [1_780_000_100, 1_780_000_000]
        );
        assert!(versions_from(&serde_json::json!({})).is_empty());
    }
}
