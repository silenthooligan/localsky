// The browser's one client for the config document. Every settings page
// used to carry its own fetch_config / save_config pair (about thirty
// copies), and they disagreed on the details that matter: whether a
// non-2xx JSON error body was mistaken for the config, whether the PUT
// response's restart reasons were read, how an error was worded. These
// functions are the whole surface.
//
// Every copy of the settings keeps the revision it was read at (`REVISION`),
// and a save names it, so the server refuses one that was made from an older
// copy. `change` and `save_change` then make the same change in the settings as
// they are now, unless somebody else changed the very same thing: that save
// ends in `voice::CHANGED_ELSEWHERE`, and the page keeps what was typed.

use serde_json::Value;

/// Where a copy keeps the revision it was read at, beside the settings. Only
/// the browser has it there: it goes to the server and comes back as a header.
pub const REVISION: &str = "__revision";

/// What a successful save reports back: the restart reasons the server
/// attached when the change needs a boot-wired connection rebuilt (a new
/// listener, a new poll loop). Empty means the change hot-reloaded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveOutcome {
    pub restart_reasons: Vec<String>,
}

impl SaveOutcome {
    pub fn restart_required(&self) -> bool {
        !self.restart_reasons.is_empty()
    }

    pub fn save_confirmation(&self) -> &'static str {
        if self.restart_required() {
            crate::voice::SAVED_NEEDS_RESTART
        } else {
            crate::voice::SAVED_LIVE
        }
    }

    /// Keep the save confirmation consistent with the server's source-wiring
    /// outcome. Saving config does not necessarily activate a connection.
    pub fn confirmation(&self, action: &str) -> String {
        if self.restart_required() {
            format!("{action} Restart LocalSky to finish applying this change.")
        } else {
            action.to_string()
        }
    }
}

/// Read `restart_required` / `restart_reasons` off a PUT or PATCH response
/// body. A missing or old field reads as "no restart", the safe default.
pub fn outcome_from_body(body: &serde_json::Value) -> SaveOutcome {
    let required = body
        .get("restart_required")
        .and_then(|r| r.as_bool())
        .unwrap_or(false);
    if !required {
        return SaveOutcome::default();
    }
    SaveOutcome {
        restart_reasons: body
            .get("restart_reasons")
            .and_then(|r| r.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// `mine` was made from `base`, and the settings are at `now`: what I changed,
/// made in `now` instead. `None` when somebody else changed the same thing in
/// another way, unless `mine_wins`.
///
/// Fields go by their name and the rows of a list by their id, so two people
/// can work on two devices, and each keeps what they changed. With `mine_wins`
/// that holds inside every block too: what I did not touch is the current
/// value, and fields that belong together (`TOGETHER`) go together.
///
/// The placeholder of a saved secret stays beside an address that I changed.
/// The server puts a secret back only at the address it was saved with, so it
/// refuses such a save and says what to enter again (`api::secret_address`).
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
pub fn rebased(base: &Value, mine: &Value, now: &Value, mine_wins: bool) -> Option<Value> {
    one(Some(base), Some(mine), Some(now), mine_wins).flatten()
}

/// `rebased` for something that need not be there. The outer `None` says that
/// both sides changed it, the inner one that it is gone.
fn one(
    base: Option<&Value>,
    mine: Option<&Value>,
    now: Option<&Value>,
    mine_wins: bool,
) -> Option<Option<Value>> {
    if same(base, mine) || same(mine, now) {
        return Some(now.cloned());
    }
    if same(base, now) {
        return Some(mine.cloned());
    }
    let inside = match (base, mine, now) {
        (Some(Value::Object(base)), Some(Value::Object(mine)), Some(Value::Object(now)))
            if mine_wins || ![base, mine, now].into_iter().any(is_one_thing) =>
        {
            fields(base, mine, now, mine_wins).map(Value::Object)
        }
        (Some(Value::Array(base)), Some(Value::Array(mine)), Some(Value::Array(now))) => {
            rows(base, mine, now, mine_wins).map(Value::Array)
        }
        _ => None,
    };
    match inside {
        Some(value) => Some(Some(value)),
        None => mine_wins.then(|| mine.cloned()),
    }
}

/// Whether two values say the same. A form stores an empty field as nothing or
/// as an empty text, and a whole number with or without its point.
fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    let empty = |v: Option<&Value>| v.is_none_or(|v| v.is_null() || v == "");
    match (a, b) {
        _ if empty(a) || empty(b) => empty(a) && empty(b),
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            a.keys().chain(b.keys()).all(|k| same(a.get(k), b.get(k)))
        }
        (Some(Value::Array(a)), Some(Value::Array(b))) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(Some(a), Some(b)))
        }
        (Some(Value::Number(a)), Some(Value::Number(b))) => a.as_f64() == b.as_f64(),
        _ => a == b,
    }
}

type Fields = serde_json::Map<String, Value>;

/// Fields that go together, and what goes along with them.
type Group = (&'static [&'static str], &'static [&'static str]);

/// Half of these from each side would be a third thing: a place nobody chose,
/// an address with the port of another one, a station of the wrong controller.
/// `secret_address` has the parts of an address for each kind of device.
const TOGETHER: [Group; 3] = [
    (&["lat", "lon"], &[]),
    (
        &[
            "base_url",
            "url",
            "endpoint",
            "host",
            "hosts",
            "port",
            "broker_host",
            "broker_port",
            "tls",
        ],
        &[],
    ),
    (
        &["controller_id", "controller_station"],
        &["controller_zone_name"],
    ),
];

/// What a login is made of, in every connection that has an address
/// (`secret_address` checks that none is missing). A login typed here is meant
/// for the address that was shown beside it, so it brings that address along:
/// it never goes to a server that somebody else chose in the meantime.
pub(crate) const LOGIN: &[&str] = &[
    "api_key",
    "api_token",
    "auth_token",
    "bearer_token",
    "body",
    "client_id",
    "client_secret",
    "email",
    "encryption_key",
    "headers",
    "password",
    "password_md5",
    "token",
    "username",
];

/// Whether a login was typed here: not the placeholder of a saved one, and not
/// one that was taken out.
fn typed_login(base: &Fields, mine: &Fields) -> bool {
    use crate::components::settings::notification_test::SAVED_SECRET;
    LOGIN.iter().any(|key| {
        let typed = mine.get(*key);
        !same(base.get(*key), typed)
            && !same(None, typed)
            && typed.is_some_and(|v| v != SAVED_SECRET)
    })
}

/// `one` for the fields of a block.
fn fields(base: &Fields, mine: &Fields, now: &Fields, mine_wins: bool) -> Option<Fields> {
    let mut groups = TOGETHER.to_vec();
    if [mine, now]
        .iter()
        .any(|s| s.get("kind") != base.get("kind"))
    {
        // Another kind has other fields. They are in `config`, or beside it.
        if ![base, mine, now].iter().all(|s| s.contains_key("config")) {
            return None;
        }
        groups.push((&["kind", "config"], &[]));
    }
    let mut merged = now.clone();
    let mut put = |key: &str, value: Option<Value>| {
        match value {
            Some(value) => merged.insert(key.to_string(), value),
            None => merged.remove(key),
        };
    };
    let mut alone: std::collections::BTreeSet<&str> =
        base.keys().chain(mine.keys()).map(String::as_str).collect();
    for (keys, along) in groups {
        let differ = |a: &Fields, b: &Fields| keys.iter().any(|k| !same(a.get(*k), b.get(*k)));
        let login = keys.contains(&"host") && typed_login(base, mine);
        let (by_me, by_them) = (login || differ(base, mine), differ(base, now));
        if !by_me && !by_them {
            continue;
        }
        if by_me && by_them && !mine_wins && differ(mine, now) {
            return None;
        }
        let side = if by_me { mine } else { now };
        let along = if login { LOGIN } else { along };
        for key in keys.iter().chain(along) {
            alone.remove(key);
            put(key, side.get(*key).cloned());
        }
    }
    for key in alone {
        put(
            key,
            one(base.get(key), mine.get(key), now.get(key), mine_wins)?,
        );
    }
    Some(merged)
}

/// A block that two people may not both change without a word: a connection,
/// where half of each side's would send a password to an address it was never
/// meant for, and a place.
fn is_one_thing(entry: &Fields) -> bool {
    let whole = ["base_url", "url", "host", "broker_host", "endpoint", "lat"];
    whole.iter().any(|key| entry.contains_key(*key))
        || entry
            .values()
            .any(|v| v == crate::components::settings::notification_test::SAVED_SECRET)
}

/// `rebased` for a list whose rows have an id each. `None` for any other list,
/// and when both sides put the rows in another order, unless `mine_wins`.
fn rows(base: &[Value], mine: &[Value], now: &[Value], mine_wins: bool) -> Option<Vec<Value>> {
    fn ids(rows: &[Value]) -> Option<Vec<&str>> {
        let ids: Vec<&str> = rows
            .iter()
            .map(|row| row.get("id")?.as_str())
            .collect::<Option<_>>()?;
        let distinct: std::collections::BTreeSet<_> = ids.iter().collect();
        (distinct.len() == ids.len()).then_some(ids)
    }
    let (in_base, in_mine, in_now) = (ids(base)?, ids(mine)?, ids(now)?);
    let shared = |of: &[&str], with: &[&str]| -> Vec<String> {
        of.iter()
            .filter(|id| with.contains(id))
            .map(|id| id.to_string())
            .collect()
    };
    let mut order = in_now.clone();
    if shared(&in_mine, &in_base) == shared(&in_base, &in_mine) && in_base != in_now {
        // I did not move a row, so theirs stay where they are.
        order.extend(in_mine.iter().filter(|id| !in_now.contains(id)));
    } else if in_base == in_now || mine_wins {
        order = in_mine.clone();
    } else {
        return None;
    }
    // A row that is gone on one side is asked about too: the other side may
    // have changed it.
    for id in in_base.iter().chain(&in_now) {
        if !order.contains(id) {
            order.push(id);
        }
    }
    let row = |rows: &'_ [Value], ids: &[&str], id: &str| {
        ids.iter().position(|i| *i == id).map(|i| rows[i].clone())
    };
    let mut merged = Vec::new();
    for id in order {
        merged.extend(one(
            row(base, &in_base, id).as_ref(),
            row(mine, &in_mine, id).as_ref(),
            row(now, &in_now, id).as_ref(),
            mine_wins,
        )?);
    }
    Some(merged)
}

/// What an editor says about a save that did not go through. It is still open,
/// and its Save is the way on when somebody else was faster.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
pub fn or_save_again(why: String) -> String {
    if why == crate::voice::CHANGED_ELSEWHERE {
        format!("{why} What you typed is still here. Save again to use it instead.")
    } else {
        why
    }
}

/// Take over what the server stored, for a page that draws from its copy.
/// `sent` is the copy that was saved. False when the page has changed since:
/// its next save then starts from the copy it has, and the server says what
/// else is new.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
pub fn adopt(held: leptos::prelude::RwSignal<Value>, sent: &Value, stored: Value) -> bool {
    use leptos::prelude::*;
    if held.try_with_untracked(|now| now == sent) != Some(true) {
        return false;
    }
    let revision = |doc: &Value| doc.get(REVISION).cloned();
    let mut at_stored = sent.clone();
    if let Some((doc, revision)) = at_stored.as_object_mut().zip(revision(&stored)) {
        doc.insert(REVISION.into(), revision);
    }
    if at_stored == stored {
        // Nothing to draw again, so the focus stays where it is.
        held.update_untracked(|doc| *doc = stored);
    } else {
        held.set(stored);
    }
    true
}

/// GET /api/config as JSON, with its revision. A non-2xx answer is an error
/// even when its body is valid JSON: an auth or error body must never poison
/// the config signal (the failure-path refetch would then "restore" garbage).
#[cfg(feature = "hydrate")]
pub async fn get_config() -> Result<Value, String> {
    use gloo_net::http::Request;
    let resp = Request::get("/api/config").send().await.map_err(|_| {
        crate::components::request_error::RequestError::network("configuration request").to_string()
    })?;
    if !resp.ok() {
        let body = resp.text().await.unwrap_or_default();
        return Err(crate::components::settings_ui::load_error_message(
            resp.status(),
            &body,
        ));
    }
    let revision = revision_of(&resp);
    let doc = resp.json::<Value>().await.map_err(|e| e.to_string())?;
    Ok(at(doc, revision))
}

/// The revision an answer about the settings names.
#[cfg(feature = "hydrate")]
pub fn revision_of(answer: &gloo_net::http::Response) -> Option<String> {
    answer.headers().get(crate::config::REVISION_HEADER)
}

/// The copy with its revision.
#[cfg(feature = "hydrate")]
fn at(mut doc: Value, revision: Option<String>) -> Value {
    if let Some((doc, revision)) = doc.as_object_mut().zip(revision) {
        doc.insert(REVISION.into(), revision.into());
    }
    doc
}

/// Change the settings as they are now and hand back what was stored. `edit`
/// makes the change in a fresh copy, and once more in a newer one when somebody
/// else saves in between.
#[cfg(feature = "hydrate")]
pub async fn change(
    mut edit: impl FnMut(&mut Value) -> Result<(), String>,
) -> Result<(Value, SaveOutcome), String> {
    // More saves than this in between, and the person hears about it.
    for _ in 0..3 {
        let mut cfg = get_config().await?;
        edit(&mut cfg)?;
        let answer = put_config(&cfg).await;
        if !matches!(&answer, Err(why) if why == crate::voice::CHANGED_ELSEWHERE) {
            return answer;
        }
    }
    Err(crate::voice::CHANGED_ELSEWHERE.into())
}

/// Save `mine`, which a page made from its copy `base`, and hand back what was
/// stored. What somebody else changed since stays.
#[cfg(feature = "hydrate")]
pub async fn save_change(base: &Value, mine: &Value) -> Result<(Value, SaveOutcome), String> {
    let answer = put_config(mine).await;
    if !matches!(&answer, Err(why) if why == crate::voice::CHANGED_ELSEWHERE) {
        return answer;
    }
    save_over(base, mine, false).await
}

/// Make the change from `base` to `mine` in the settings as they are now.
/// `mine_wins` is for a person who was told that somebody else changed the
/// same thing, and saved again.
#[cfg(feature = "hydrate")]
pub async fn save_over(
    base: &Value,
    mine: &Value,
    mine_wins: bool,
) -> Result<(Value, SaveOutcome), String> {
    change(|now| {
        *now = rebased(base, mine, now, mine_wins).ok_or(crate::voice::CHANGED_ELSEWHERE)?;
        Ok(())
    })
    .await
}

/// PUT the whole document and name the revision it was made from.
#[cfg(feature = "hydrate")]
async fn put_config(cfg: &Value) -> Result<(Value, SaveOutcome), String> {
    use gloo_net::http::Request;
    let mut stored = cfg.clone();
    let made_from = stored.as_object_mut().and_then(|doc| doc.remove(REVISION));
    let mut req = Request::put("/api/config");
    if let Some(revision) = made_from.as_ref().and_then(Value::as_str) {
        req = req.header(crate::config::REVISION_HEADER, revision);
    }
    let req = req.json(&stored).map_err(|_| {
        crate::components::request_error::RequestError::network("configuration request").to_string()
    })?;
    let (mut answer, revision) = send(req).await?;
    // The server fills some values in, so its copy is the one to go on from.
    match answer.get_mut("config").map(Value::take) {
        Some(doc) if doc.is_object() => stored = doc,
        _ => {
            if let Some(doc) = stored.as_object_mut() {
                doc.remove("__renames");
            }
        }
    }
    let stored = at(stored, revision);
    #[cfg(not(feature = "ssr"))]
    crate::components::radar::config_saved(&stored);
    Ok((stored, outcome_from_body(&answer)))
}

/// Make a kept version the configuration again. The server puts the present
/// one away first and applies the other like any save. `revision` is where the
/// settings were when the list of versions was read.
#[cfg(feature = "hydrate")]
pub async fn go_back_to(ts: u32, revision: Option<String>) -> Result<SaveOutcome, String> {
    let ask = serde_json::json!({ "ts": ts });
    change_on_server("/api/v1/config/rollback", &ask, revision).await
}

/// Put a removed source, zone or soil probe back. The server has it whole, a
/// password too; this only names it.
#[cfg(feature = "hydrate")]
pub async fn put_back(
    kind: crate::config::put_back::Removable,
    id: &str,
) -> Result<SaveOutcome, String> {
    change_on_server(
        "/api/v1/config/put_back",
        &serde_json::json!({ "kind": kind, "id": id }),
        None,
    )
    .await
}

/// A change the server makes from the versions it keeps.
#[cfg(feature = "hydrate")]
async fn change_on_server(
    path: &str,
    ask: &Value,
    revision: Option<String>,
) -> Result<SaveOutcome, String> {
    use gloo_net::http::Request;
    let mut req = Request::post(path);
    if let Some(revision) = revision {
        req = req.header(crate::config::REVISION_HEADER, &revision);
    }
    let req = req.json(ask).map_err(|_| {
        crate::components::request_error::RequestError::network("configuration request").to_string()
    })?;
    let outcome = outcome_from_body(&send(req).await?.0);
    #[cfg(not(feature = "ssr"))]
    if let Ok(cfg) = get_config().await {
        crate::components::radar::config_saved(&cfg);
    }
    Ok(outcome)
}

/// Take a soil probe off its zone and out of the lists. The answer is what to
/// say about the gateway it is on, empty when there is nothing to say.
#[cfg(feature = "hydrate")]
pub async fn remove_soil_probe(id: &str) -> Result<String, String> {
    use gloo_net::http::Request;
    let ask = serde_json::json!({ "probe_id": id, "also_gateway": true });
    let req = Request::post("/api/v1/sensors/soil/remove")
        .json(&ask)
        .map_err(|_| {
            crate::components::request_error::RequestError::network("configuration request")
                .to_string()
        })?;
    let (answer, _) = send(req).await?;
    Ok(answer["detail"].as_str().unwrap_or_default().to_string())
}

/// The answer to a change, and the revision it names.
#[cfg(feature = "hydrate")]
async fn send(req: gloo_net::http::Request) -> Result<(Value, Option<String>), String> {
    let resp = req.send().await.map_err(|_| {
        crate::components::request_error::RequestError::network("configuration request").to_string()
    })?;
    if !resp.ok() {
        let body = resp.text().await.unwrap_or_default();
        return Err(crate::components::settings_ui::save_error_message(
            resp.status(),
            &body,
        ));
    }
    // LocalSky answers every change with JSON. Anything else came from
    // something in between, and nothing says that the change was made.
    let revision = revision_of(&resp);
    let answer = resp.json().await.map_err(|_| {
        crate::components::request_error::RequestError::network("configuration request").to_string()
    })?;
    Ok((answer, revision))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::settings::notification_test::SAVED_SECRET;
    use serde_json::json;

    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// The config document and the wizard draft have one client each;
    /// no page carries its own fetch/save pair or talks to the endpoint
    /// directly.
    #[test]
    fn no_component_talks_to_the_config_or_draft_endpoint_on_its_own() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/components");
        let mut files = Vec::new();
        walk(&root, &mut files);
        let mut offenders = Vec::new();
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            let owner = f.ends_with("components/config_client.rs") || f.ends_with("setup/draft.rs");
            if owner {
                continue;
            }
            let src = std::fs::read_to_string(&f).unwrap();
            let src = crate::engine::clock::without_tests(&src);
            let code = crate::engine::clock::code_only(&src);
            for needle in [
                "fn fetch_config(",
                "fn save_config(",
                "fn load_config(",
                "fn fetch_draft(",
                "fn save_draft(",
                "fn fetch_draft_value(",
            ] {
                if code.contains(needle) {
                    offenders.push(format!("{name}: {needle}"));
                }
            }
            // These name their endpoint in a string, which code_only blanks.
            for needle in [
                "Request::get(\"/api/config\")",
                "Request::put(\"/api/config\")",
                "Request::get(\"/api/wizard/draft\")",
                "Request::put(\"/api/wizard/draft\")",
            ] {
                if src.contains(needle) {
                    offenders.push(format!("{name}: {needle}"));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "use config_client / setup::draft:
{}",
            offenders.join(
                "
"
            )
        );
    }

    fn settings() -> Value {
        json!({
            "__revision": "n",
            "deployment": { "units": "imperial", "display_name": "Home",
                "location": { "lat": 1.0, "lon": 2.0 } },
            "sources": [
                { "id": "a", "enabled": true, "config": { "host": "one", "token": SAVED_SECRET } },
                { "id": "b", "enabled": true, "config": {} },
            ],
            "zones": { "lawn": { "display_name": "Lawn", "max_run_minutes": 20,
                "controller_id": "c", "controller_station": "1" } },
        })
    }

    /// The settings after somebody changed one place in them.
    fn with(place: &str, value: Value) -> Value {
        let mut doc = settings();
        *doc.pointer_mut(place).unwrap() = value;
        doc
    }

    /// Two people at two different things: both changes stay, whichever way
    /// round they are saved.
    #[test]
    fn changes_to_different_things_go_together() {
        let changes = [
            ("/deployment/units", json!("metric")),
            ("/deployment/display_name", json!("House")),
            ("/sources/0/enabled", json!(false)),
            ("/sources/1/enabled", json!(false)),
            (
                "/sources/0/config",
                json!({ "host": "two", "token": "new" }),
            ),
            ("/zones/lawn/max_run_minutes", json!(30)),
            ("/zones/lawn/controller_station", json!("2")),
        ];
        for (mine, my_value) in &changes {
            for (theirs, their_value) in &changes {
                if mine == theirs {
                    continue;
                }
                let my_doc = with(mine, my_value.clone());
                let mut now = with(theirs, their_value.clone());
                now[REVISION] = "n+1".into();
                let joined = rebased(&settings(), &my_doc, &now, false)
                    .unwrap_or_else(|| panic!("{mine} beside {theirs}"));
                assert_eq!(joined.pointer(mine), Some(my_value));
                assert_eq!(joined.pointer(theirs), Some(their_value));
                assert_eq!(joined[REVISION], "n+1", "it is made from the newer ones");
            }
        }
    }

    /// The same thing in two ways is for the person to decide. When they have,
    /// only what they changed goes over the other one's.
    #[test]
    fn the_same_thing_changed_twice_is_not_decided_here() {
        let base = settings();
        let mut mine = with("/zones/lawn/display_name", json!("Mine"));
        mine["zones"]["lawn"]["max_run_minutes"] = json!(5);
        let mut now = with("/zones/lawn/display_name", json!("Theirs"));
        now["deployment"]["units"] = json!("metric");
        assert_eq!(rebased(&base, &mine, &now, false), None);
        let decided = rebased(&base, &mine, &now, true).unwrap();
        assert_eq!(decided["zones"]["lawn"]["display_name"], "Mine");
        assert_eq!(decided["zones"]["lawn"]["max_run_minutes"], 5);
        assert_eq!(decided["deployment"]["units"], "metric");
        // The same change made twice is no question at all.
        assert_eq!(rebased(&base, &mine, &mine, false), Some(mine.clone()));
    }

    /// Half of one side's and half of the other's would be a third thing: a
    /// password for an address it was never typed for, a place nobody chose, a
    /// valve on the wrong controller.
    #[test]
    fn what_belongs_together_is_never_mixed() {
        for (mine, theirs) in [
            ("/sources/0/config/host", "/sources/0/config/token"),
            ("/deployment/location/lat", "/deployment/location/lon"),
            (
                "/zones/lawn/controller_id",
                "/zones/lawn/controller_station",
            ),
        ] {
            let (my_doc, now) = (with(mine, json!("mine")), with(theirs, json!("theirs")));
            let joined = rebased(&settings(), &my_doc, &now, false);
            assert_eq!(joined, None, "{mine} beside {theirs}");
        }
    }

    /// What a person asked to put over somebody else's change: `mine` and
    /// `theirs` name what each side changed, by its place in the settings.
    fn over(base: &Value, mine: &[(&str, Value)], theirs: &[(&str, Value)]) -> Value {
        let side = |changes: &[(&str, Value)]| {
            let mut doc = base.clone();
            for (place, value) in changes {
                let (block, field) = place.rsplit_once('/').unwrap();
                doc.pointer_mut(block).unwrap()[field] = value.clone();
            }
            doc
        };
        rebased(base, &side(mine), &side(theirs), true).unwrap()
    }

    /// A place, moved by somebody else, with the elevation typed here. The
    /// place this page still showed must not come back with it.
    #[test]
    fn an_elevation_typed_over_a_moved_place_leaves_the_new_place() {
        let base = json!({ "deployment": { "timezone": "Etc/UTC",
            "location": { "lat": 1.0, "lon": 2.0, "elevation_m": 10.0 } } });
        let moved = [
            ("/deployment/location/lat", json!(5.0)),
            ("/deployment/location/lon", json!(6.0)),
            ("/deployment/location/elevation_m", json!(50.0)),
            ("/deployment/timezone", json!("Etc/GMT+5")),
        ];
        let typed = ("/deployment/location/elevation_m", json!(70.0));
        let place = json!({ "lat": 5.0, "lon": 6.0, "elevation_m": 70.0 });
        let joined = over(&base, &[typed], &moved);
        assert_eq!(joined["deployment"]["location"], place);
        assert_eq!(joined["deployment"]["timezone"], "Etc/GMT+5");

        // One half of a place typed here is a place typed here.
        let typed = ("/deployment/location/lon", json!(3.0));
        let place = json!({ "lat": 1.0, "lon": 3.0, "elevation_m": 50.0 });
        let joined = over(&base, &[typed], &moved);
        assert_eq!(joined["deployment"]["location"], place);
    }

    fn ntfy(base_url: &str, topic: &str, auth_token: &str) -> Value {
        json!({ "notifications": { "ntfy":
            { "base_url": base_url, "topic": topic, "auth_token": auth_token } } })
    }

    /// A token typed for the server that was shown, over another server: it
    /// does not go to that one.
    #[test]
    fn a_login_typed_here_stays_with_the_address_it_was_typed_for() {
        let base = ntfy("https://old.example", "yard", SAVED_SECRET);
        let mine = ntfy("https://old.example", "yard", "tk_typed");
        let now = ntfy("https://new.example", "pool", SAVED_SECRET);
        assert_eq!(rebased(&base, &mine, &now, false), None);
        let joined = rebased(&base, &mine, &now, true).unwrap();
        assert_eq!(joined, ntfy("https://old.example", "pool", "tk_typed"));

        // The user name and the port come along with a password.
        let base = json!({ "sources": [{ "id": "a", "kind": "mqtt", "config": {
            "broker_host": "one", "broker_port": 1883, "username": "me", "password": SAVED_SECRET } }] });
        let theirs = [
            ("/sources/0/config/broker_host", json!("two")),
            ("/sources/0/config/broker_port", json!(8883)),
            ("/sources/0/config/username", json!("them")),
        ];
        let typed = ("/sources/0/config/password", json!("typed"));
        let config = json!({ "broker_host": "one", "broker_port": 1883, "username": "me", "password": "typed" });
        let joined = over(&base, &[typed], &theirs);
        assert_eq!(joined["sources"][0]["config"], config);

        // One that was taken out says nothing about the address.
        let removed = ("/sources/0/config/password", Value::Null);
        let joined = over(&base, &[removed], &theirs);
        let config = &joined["sources"][0]["config"];
        assert_eq!(config["broker_host"], "two");
        assert!(config["password"].is_null());
    }

    /// An address goes with its port and its TLS switch, and the rest of the
    /// connection by itself.
    #[test]
    fn a_port_typed_here_keeps_the_address_it_was_typed_for() {
        let base = json!({ "sources": [{ "id": "a", "kind": "mqtt", "enabled": true, "config": {
            "broker_host": "one", "broker_port": 1883, "tls": false, "poll_s": 10 } }] });
        let theirs = [
            ("/sources/0/config/broker_host", json!("two")),
            ("/sources/0/config/tls", json!(true)),
            ("/sources/0/config/poll_s", json!(60)),
        ];
        let typed = ("/sources/0/config/broker_port", json!(8883));
        let config =
            json!({ "broker_host": "one", "broker_port": 8883, "tls": false, "poll_s": 60 });
        let joined = over(&base, &[typed], &theirs);
        assert_eq!(joined["sources"][0]["config"], config);

        let typed = ("/sources/0/config/poll_s", json!(30));
        let config =
            json!({ "broker_host": "two", "broker_port": 1883, "tls": true, "poll_s": 30 });
        let joined = over(&base, &[typed], &theirs);
        assert_eq!(joined["sources"][0]["config"], config);
    }

    /// A zone that somebody else put on another valve, with the name typed
    /// here: watering must not go back to the old valve.
    #[test]
    fn a_name_typed_over_a_new_valve_leaves_the_new_valve() {
        let base = settings();
        let theirs = [
            ("/zones/lawn/controller_id", json!("d")),
            ("/zones/lawn/controller_station", json!("7")),
            ("/zones/lawn/controller_zone_name", json!("Back")),
            ("/zones/lawn/display_name", json!("Theirs")),
        ];
        let mine = [("/zones/lawn/display_name", json!("Mine"))];
        let zone = json!({ "display_name": "Mine", "max_run_minutes": 20,
            "controller_id": "d", "controller_station": "7", "controller_zone_name": "Back" });
        assert_eq!(over(&base, &mine, &theirs)["zones"]["lawn"], zone);

        // The station typed here is one of the controller shown here.
        let mine = [("/zones/lawn/controller_station", json!("3"))];
        let zone = json!({ "display_name": "Theirs", "max_run_minutes": 20,
            "controller_id": "c", "controller_station": "3" });
        assert_eq!(over(&base, &mine, &theirs)["zones"]["lawn"], zone);
    }

    /// Another kind of device or of season has other fields, and a mix of two
    /// would be neither.
    #[test]
    fn a_kind_keeps_its_own_fields() {
        let base = json!({
            "sources": [{ "id": "a", "enabled": true, "kind": "one", "config": { "x": 1 } }],
            "rules": [{ "id": "r", "name": "Odd", "effective": { "kind": "all_year" } }],
        });
        let theirs = [
            ("/sources/0/kind", json!("two")),
            ("/sources/0/config", json!({ "y": 2 })),
            ("/rules/0/name", json!("Even")),
            (
                "/rules/0/effective",
                json!({ "kind": "range", "from": 3, "to": 5 }),
            ),
        ];
        let mine = [
            ("/sources/0/enabled", json!(false)),
            ("/rules/0/effective", json!({ "kind": "dst_only" })),
        ];
        let joined = over(&base, &mine, &theirs);
        assert_eq!(
            joined["sources"][0],
            json!({ "id": "a", "enabled": false, "kind": "two", "config": { "y": 2 } })
        );
        assert_eq!(
            joined["rules"][0],
            json!({ "id": "r", "name": "Even", "effective": { "kind": "dst_only" } })
        );
    }

    /// A form writes an empty field as an empty text, and a whole number with
    /// a point. Neither is a change.
    #[test]
    fn a_value_the_form_wrote_in_another_way_is_not_a_change() {
        let base = json!({ "a": { "note": null, "area": 500, "tags": [] } });
        let mine = json!({ "a": { "note": "", "area": 500.0, "tags": [], "name": "Mine" } });
        let now = json!({ "a": { "note": "Theirs", "area": 900, "tags": ["x"], "name": "B" } });
        assert_eq!(rebased(&base, &mine, &now, false), None);
        assert_eq!(
            rebased(&base, &mine, &now, true).unwrap(),
            json!({ "a": { "note": "Theirs", "area": 900, "tags": ["x"], "name": "Mine" } })
        );
    }

    /// Rows go by their id: one that somebody else added, removed or moved
    /// does not turn my change into a change of another.
    #[test]
    fn a_list_is_joined_row_by_row() {
        let ids = |doc: &Value| {
            let rows = doc["sources"].as_array().unwrap().iter();
            rows.map(|r| r["id"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        let base = settings();
        let mine = with("/sources/1/enabled", json!(false));
        let mut now = settings();
        let rows = now["sources"].as_array_mut().unwrap();
        rows.remove(0);
        rows.insert(0, json!({ "id": "new" }));
        let joined = rebased(&base, &mine, &now, false).unwrap();
        assert_eq!(ids(&joined), ["new", "b"]);
        assert_eq!(joined["sources"][1]["enabled"], false);

        // Two people each add one, and each removes another.
        let mut mine = settings();
        mine["sources"] = json!([base["sources"][1], { "id": "mine" }]);
        let mut now = settings();
        now["sources"] = json!([base["sources"][0], { "id": "theirs" }]);
        let joined = rebased(&base, &mine, &now, false).unwrap();
        assert_eq!(ids(&joined), ["theirs", "mine"]);

        // Gone on one side and changed on the other.
        let removed = with("/sources", json!([base["sources"][0]]));
        let changed = with("/sources/1/enabled", json!(false));
        assert_eq!(rebased(&base, &removed, &changed, false), None);
        assert_eq!(rebased(&base, &changed, &removed, false), None);

        // Both put the rows in another order: mine, with their rows as they
        // are now.
        let mut mine = settings();
        mine["sources"] = json!([base["sources"][1], base["sources"][0]]);
        let mut now = settings();
        now["sources"] = json!([{ "id": "b", "enabled": false }, { "id": "new" },
            { "id": "a", "enabled": false }]);
        assert_eq!(rebased(&base, &mine, &now, false), None);
        let joined = rebased(&base, &mine, &now, true).unwrap();
        assert_eq!(ids(&joined), ["b", "a", "new"]);
        assert_eq!(joined["sources"][0], now["sources"][0]);
        assert_eq!(joined["sources"][1], now["sources"][2]);
    }

    /// The pages tell this refusal from any other by its sentence, so the one
    /// the server sends has to arrive as it is.
    #[test]
    fn the_refusal_of_an_old_copy_reaches_the_page_as_it_is() {
        let body = json!({ "error": "config_changed", "detail": crate::voice::CHANGED_ELSEWHERE });
        let why = crate::components::settings_ui::save_error_message(409, &body.to_string());
        assert_eq!(why, crate::voice::CHANGED_ELSEWHERE);
        assert!(or_save_again(why.clone()).starts_with(&why));
        assert_eq!(or_save_again("Another reason.".into()), "Another reason.");
    }

    #[test]
    fn restart_reasons_are_read_only_when_required() {
        let none = outcome_from_body(&serde_json::json!({ "ok": true }));
        assert!(!none.restart_required());
        let off = outcome_from_body(&serde_json::json!({
            "restart_required": false, "restart_reasons": ["ignored"]
        }));
        assert!(off.restart_reasons.is_empty());
        let on = outcome_from_body(&serde_json::json!({
            "restart_required": true, "restart_reasons": ["tempest listener", 7, "poll loop"]
        }));
        assert_eq!(on.restart_reasons, vec!["tempest listener", "poll loop"]);
        assert!(on.restart_required());
    }
}
