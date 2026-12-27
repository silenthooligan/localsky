// Settings, Advanced: the backups LocalSky makes by itself. The switch, the
// hour and how many are kept belong to the page's one form (`BackupForm`); what
// became of them comes from GET /api/v1/backup/status.

use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;

#[cfg(feature = "hydrate")]
use super::page::{save_form, Refused, Stored};
use crate::components::ui::{Button, Fact, FormField, SkeletonRows, Toggle};
use crate::config::schema::BackupConfig;
use crate::model::backup::{BackupProblem, BackupStatus, BeforeUpdate};

/// The environment variables that decide in place of these settings.
const HOURS: &str = "LOCALSKY_AUTO_BACKUP_HOURS";
const KEEP: &str = "LOCALSKY_BACKUP_KEEP";

/// The three settings as the fields hold them.
#[derive(Clone, Copy)]
pub(super) struct BackupForm {
    enabled: RwSignal<bool>,
    hour: RwSignal<u32>,
    keep: RwSignal<u32>,
    /// None until they were read, then whether that worked.
    read: RwSignal<Option<Result<(), String>>>,
}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
impl BackupForm {
    pub fn new() -> Self {
        let BackupConfig {
            enabled,
            hour,
            keep,
        } = BackupConfig::default();
        Self {
            enabled: RwSignal::new(enabled),
            hour: RwSignal::new(hour),
            keep: RwSignal::new(keep),
            read: RwSignal::new(None),
        }
    }

    /// What a save stores. None while the settings are not read, so that a save
    /// of something else never puts these fields over the real ones.
    pub fn chosen(self) -> Option<BackupConfig> {
        matches!(self.read.get(), Some(Ok(()))).then(|| BackupConfig {
            enabled: self.enabled.get(),
            hour: self.hour.get(),
            keep: self.keep.get(),
        })
    }

    pub fn fill(self, backup: Option<BackupConfig>) {
        if let Some(backup) = backup {
            self.enabled.set(backup.enabled);
            self.hour.set(backup.hour);
            self.keep.set(backup.keep);
        }
    }

    /// The answer of `stored`.
    pub fn loaded(self, answer: Result<BackupConfig, String>) {
        let read = answer.map(|backup| self.fill(Some(backup)));
        self.read.set(Some(read));
    }
}

/// The settings the server has.
#[cfg(feature = "hydrate")]
pub(super) async fn stored() -> Result<BackupConfig, String> {
    let config = crate::components::config_client::get_config().await?;
    settings_in(&config)
}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn settings_in(config: &serde_json::Value) -> Result<BackupConfig, String> {
    match &config["persistence"]["backup"] {
        serde_json::Value::Null => Ok(BackupConfig::default()),
        backup => serde_json::from_value(backup.clone())
            .map_err(|_| "The answer could not be read. Reload and try again.".to_string()),
    }
}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn put_in(config: &mut serde_json::Value, backup: BackupConfig) -> Result<(), String> {
    config["persistence"]["backup"] = serde_json::json!(backup);
    Ok(())
}

/// Save what was changed in the fields: `seen` is what they were filled with.
#[cfg(feature = "hydrate")]
pub(super) async fn save(
    seen: &BackupConfig,
    chosen: &BackupConfig,
) -> Result<Stored<BackupConfig>, Refused<BackupConfig>> {
    let read = |config: &serde_json::Value| settings_in(config).unwrap_or_default();
    save_form(seen, chosen, read, put_in, None, || None).await
}

#[cfg(feature = "hydrate")]
async fn fetch_status() -> Result<BackupStatus, String> {
    let resp = gloo_net::http::Request::get("/api/v1/backup/status")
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
    resp.json().await.map_err(|e| e.to_string())
}

/// A moment by the household's clock, like the hour that is chosen above it.
fn when(epoch: i64, tz: &str) -> String {
    use crate::timefmt::{format_hm, format_md};
    format!("{}, {}", format_md(epoch, tz), format_hm(epoch, tz))
}

fn made(epoch: i64, bytes: u64, tz: &str) -> String {
    let size = crate::text::file_size(bytes);
    format!("{}, {size}", when(epoch, tz))
}

fn told(problem: &BackupProblem, tz: &str) -> String {
    format!("{}. {}", when(problem.at_epoch, tz), problem.reason)
}

/// What somebody has to know before going back with this copy, and its name in
/// the folder.
fn about(copy: &BeforeUpdate) -> String {
    let mut about = String::new();
    if !copy.update_finished {
        about.push_str("The update did not finish. ");
    }
    if !copy.checked {
        about.push_str("There was no time to check this copy. ");
    }
    about.push_str("File: ");
    about.push_str(&copy.file);
    about
}

const LAST: &str = "Last backup";

/// One thing to know about the backups.
#[derive(Default)]
struct Line {
    name: &'static str,
    value: String,
    note: String,
    /// Of a value that needs somebody.
    tone: &'static str,
}

fn line(name: &'static str, value: impl Into<String>) -> Line {
    Line {
        name,
        value: value.into(),
        ..Default::default()
    }
}

fn facts(status: &BackupStatus) -> Vec<Line> {
    let tz = status.timezone.as_deref().unwrap_or_default();
    let mut facts = Vec::new();
    // Where the fields are gone, their values stand here.
    if status.set_by.iter().any(|name| name == HOURS) {
        let every = match status.every_hours {
            Some(1.0) => "Every hour".to_string(),
            Some(hours) => format!("Every {hours} hours"),
            None => "Off".to_string(),
        };
        facts.push(line("Automatic backups", every));
        facts.push(line("Kept", status.keep.to_string()));
    }
    facts.push(match (&status.last, &status.folder_problem) {
        (Some(file), _) => line(LAST, made(file.made_epoch, file.bytes, tz)),
        (None, Some(why)) => Line {
            note: why.clone(),
            tone: "is-warn",
            ..line(LAST, "-")
        },
        (None, None) if status.enabled && status.tried_epoch.is_none() => line(
            LAST,
            "None yet. The first one is made about ten minutes after LocalSky starts.",
        ),
        (None, None) => line(LAST, "None"),
    });
    if let Some(problem) = &status.failure {
        facts.push(Line {
            tone: "is-warn",
            ..line("Last problem", told(problem, tz))
        });
    }
    facts.push(line("Folder", status.folder.clone()));
    const BEFORE: &str = "Before the last update";
    if let Some(problem) = &status.before_update_failure {
        facts.push(Line {
            tone: "is-warn",
            ..line(BEFORE, format!("No copy was made. {}", told(problem, tz)))
        });
    } else if let Some(copy) = &status.before_update {
        facts.push(Line {
            note: about(copy),
            ..line(BEFORE, made(copy.made_epoch, copy.bytes, tz))
        });
    }
    facts
}

/// The rows for the Backup panel. A change of `again` reads the state anew.
#[component]
pub(super) fn AutomaticBackups(form: BackupForm, again: RwSignal<u32>) -> impl IntoView {
    let status = RwSignal::new(None::<Result<BackupStatus, String>>);
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        again.track();
        leptos::task::spawn_local(async move {
            let answer = fetch_status().await;
            status.try_set(Some(answer));
        });
    });
    #[cfg(not(feature = "hydrate"))]
    let _ = again;

    // Without an answer the fields stay: they are what the settings say.
    let set_by = move |name: &'static str| {
        Memo::new(move |_| {
            status.with(|status| {
                matches!(status, Some(Ok(status)) if status.set_by.iter().any(|by| by == name))
            })
        })
    };
    let (hours_fixed, keep_fixed) = (set_by(HOURS), set_by(KEEP));
    let ready =
        Memo::new(move |_| matches!(form.read.get(), Some(Ok(()))) && status.with(Option::is_some));

    let fields = move || {
        view! {
            <Toggle
                checked=form.enabled
                id="backup-every-night"
                label="Make a backup every night"
                helptext="When a new one is complete, the oldest one goes."
            />
            <div class="grid settings-field-grid">
                <FormField label="Time">
                    <select class="ui-input" on:change=move |ev| {
                        if let Ok(hour) = event_target_value(&ev).parse() { form.hour.set(hour); }
                    }>
                        {(0..24u32).map(|hour| view! {
                            <option value=hour.to_string() prop:selected=move || form.hour.get() == hour>
                                {crate::timefmt::minute_label(hour * 60)}
                            </option>
                        }).collect_view()}
                    </select>
                </FormField>
                <Show when=move || !keep_fixed.get()>
                    <FormField label="How many to keep">
                        <select class="ui-input" on:change=move |ev| {
                            if let Ok(keep) = event_target_value(&ev).parse() { form.keep.set(keep); }
                        }>
                            {(1..=BackupConfig::MOST_KEPT).map(|keep| view! {
                                <option value=keep.to_string() prop:selected=move || form.keep.get() == keep>
                                    {keep}
                                </option>
                            }).collect_view()}
                        </select>
                    </FormField>
                </Show>
            </div>
            <Show when=move || keep_fixed.get()>
                <p class="settings-note">
                    {move || status.with(|status| match status {
                        Some(Ok(status)) => format!("{} are kept: this installation sets it with {KEEP}.", status.keep),
                        _ => String::new(),
                    })}
                </p>
            </Show>
        }
    };

    view! {
        <Show
            when=move || ready.get()
            fallback=move || match form.read.get() {
                Some(Err(why)) => view! {
                    <p class="settings-note" role="alert">
                        {format!("The settings for backups could not be read: {why}")}
                    </p>
                }.into_any(),
                _ => view! { <SkeletonRows count=2/> }.into_any(),
            }
        >
            <Show
                when=move || !hours_fixed.get()
                fallback=|| view! {
                    <p class="settings-note">
                        {format!("This installation sets its backups with {HOURS}, so there is nothing to choose here.")}
                    </p>
                }
            >
                {fields}
            </Show>
        </Show>
        {move || status.get().map(|answer| match answer {
            Ok(status) => {
                let there = status.last.is_some();
                let facts = facts(&status).into_iter().map(|line| {
                    if line.name == LAST && there {
                        view! {
                            <div class="backup-last">
                                <dt>{LAST}</dt>
                                <dd>
                                    {line.value}
                                    <Button variant="secondary" size="sm" href="/api/v1/backup/last" download=true
                                        aria_label="Download the last backup".to_string()>
                                        "Download"
                                    </Button>
                                </dd>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <Fact label=line.name value=line.value note=line.note tone=line.tone/>
                        }.into_any()
                    }
                });
                view! { <dl class="facts">{facts.collect_view()}</dl> }.into_any()
            }
            Err(why) => view! {
                <p class="settings-note" role="alert">
                    {format!("What became of the backups could not be read: {why}")}
                </p>
            }.into_any(),
        })}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::backup::BackupFile;

    fn labels(status: &BackupStatus) -> Vec<&'static str> {
        facts(status).into_iter().map(|line| line.name).collect()
    }

    fn found(status: &BackupStatus, name: &str) -> Line {
        let mut all = facts(status).into_iter();
        all.find(|line| line.name == name).unwrap_or_default()
    }

    fn value(status: &BackupStatus, name: &str) -> String {
        found(status, name).value
    }

    #[test]
    fn the_last_backup_the_folder_and_a_problem_are_named() {
        // One in the morning on December 26 in New York.
        const MADE: i64 = 1_766_728_800;
        let mut status = BackupStatus {
            enabled: true,
            hour: 1,
            timezone: Some("America/New_York".into()),
            keep: 3,
            folder: "/data/backups".into(),
            ..Default::default()
        };
        assert_eq!(labels(&status), ["Last backup", "Folder"]);
        assert!(value(&status, "Last backup").starts_with("None yet."));

        status.last = Some(BackupFile {
            file: "a.tar.gz".into(),
            made_epoch: MADE,
            bytes: 38_400_000,
        });
        let last = value(&status, "Last backup");
        assert!(last.starts_with("Dec 26, "), "{last}");
        assert!(last.contains("1:00") && last.ends_with(", 38 MB"), "{last}");
        status.before_update = Some(BeforeUpdate {
            file: "localsky-before-update-M0028.db".into(),
            made_epoch: MADE,
            bytes: 38_400_000,
            update_finished: true,
            checked: true,
        });
        let before = found(&status, "Before the last update");
        assert_eq!(before.value, last);
        assert_eq!(before.note, "File: localsky-before-update-M0028.db");

        let problem = BackupProblem {
            at_epoch: MADE + 86_400,
            reason: "The disk is full.".into(),
        };
        status.failure = Some(problem.clone());
        status.before_update_failure = Some(problem);
        assert_eq!(
            labels(&status),
            [
                "Last backup",
                "Last problem",
                "Folder",
                "Before the last update"
            ]
        );
        assert!(value(&status, "Last problem").ends_with(". The disk is full."));
        assert!(value(&status, "Before the last update").starts_with("No copy was made."));
    }

    #[test]
    fn no_backup_yet_none_left_and_a_folder_that_is_away_are_told_apart() {
        let mut status = BackupStatus {
            enabled: true,
            ..Default::default()
        };
        assert!(value(&status, "Last backup").starts_with("None yet."));
        status.tried_epoch = Some(1_766_728_800);
        assert_eq!(value(&status, "Last backup"), "None");
        status.folder_problem = Some("The folder is not there.".into());
        let last = found(&status, "Last backup");
        assert_eq!((last.value.as_str(), last.tone), ("-", "is-warn"));
        assert_eq!(last.note, "The folder is not there.");
    }

    #[test]
    fn a_copy_to_go_back_to_says_what_it_is() {
        let mut copy = BeforeUpdate {
            file: "a.db.new".into(),
            made_epoch: 0,
            bytes: 0,
            update_finished: false,
            checked: true,
        };
        assert_eq!(about(&copy), "The update did not finish. File: a.db.new");
        copy.checked = false;
        copy.update_finished = true;
        assert_eq!(
            about(&copy),
            "There was no time to check this copy. File: a.db.new"
        );
    }

    #[test]
    fn what_the_environment_decides_stands_in_place_of_the_fields() {
        let mut status = BackupStatus {
            enabled: true,
            every_hours: Some(24.0),
            keep: 7,
            set_by: vec![HOURS.into()],
            ..Default::default()
        };
        assert_eq!(value(&status, "Automatic backups"), "Every 24 hours");
        assert_eq!(value(&status, "Kept"), "7");
        status.every_hours = Some(1.0);
        assert_eq!(value(&status, "Automatic backups"), "Every hour");
        status.every_hours = None;
        status.enabled = false;
        assert_eq!(value(&status, "Automatic backups"), "Off");
        assert_eq!(value(&status, "Last backup"), "None");
    }

    #[test]
    fn a_configuration_without_the_section_has_the_ordinary_backups() {
        let config = serde_json::json!({ "persistence": { "retention_days": 30 } });
        assert_eq!(settings_in(&config), Ok(BackupConfig::default()));
        let config = serde_json::json!({ "persistence": { "backup": { "enabled": false } } });
        assert!(!settings_in(&config).unwrap().enabled);
        let config = serde_json::json!({ "persistence": { "backup": "no" } });
        assert!(settings_in(&config).is_err());
    }
}
