// A saved secret goes only to the address it was saved with.
//
// The settings never show a secret again: a read gives the placeholder
// SECRET_REDACTED_SENTINEL, and a write that brings the placeholder back
// keeps the saved value. Without a second rule, a write could change the
// address beside it, and LocalSky would then send the saved secret to a
// server the caller chose. So every write that puts secrets back runs through
// `restore`: where the address moved, the secret is not put back, nothing is
// saved, and the answer names what to enter again (`refuse`).
//
// A user name and password inside an address (`https://user:password@host`)
// follow the same rule: a read shows `https://***redacted***@host`, and a
// write gets them back only at that address.

use std::collections::HashMap;
use std::ops::Range;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use serde_json::{Map, Value};

use crate::api::config::SECRET_REDACTED_SENTINEL as PLACEHOLDER;
use crate::config::schema::Config;
use crate::failure::{Failure, FailureCode, FailureRecord};
use crate::net::address::login;

/// The secrets of one object of the configuration, and the fields beside
/// them that say which server receives them.
struct Pair {
    /// The object: `sources[mqtt].config` is the `config` of a source of
    /// kind `mqtt`, `llm[ollama].config` that of the provider `ollama`.
    at: &'static str,
    secrets: &'static [&'static str],
    address: &'static [&'static str],
}

const fn pair(
    at: &'static str,
    secrets: &'static [&'static str],
    address: &'static [&'static str],
) -> Pair {
    Pair {
        at,
        secrets,
        address,
    }
}

/// Every pair in `config::schema`.
///
/// Why a table and not a rule by field name: a name does not say which port
/// or TLS switch belongs to a password, and a key that goes to the vendor's
/// own service has no address beside it at all.
///
/// - Scheme, host and port are the address, and `tls` is the scheme of an
///   MQTT broker. A path or a query is not: the same server reads it.
/// - No address means that no field of the entry can send the secret
///   elsewhere: the vendor's address is in the adapter, or the secret is one
///   that a caller sends to LocalSky (`ecowitt_local`, `http_webhook`), a
///   path on this disk (`web_push`), or the address itself (`slack`). There
///   the `kind` of the entry decides who receives it, so it may not change.
/// - No secret means that the address is listed for the login it may hold.
///   In a list, each address is compared on its own.
///
/// The tests below walk the schema and fail when a secret or an address in it
/// has no place here.
const PAIRS: &[Pair] = &[
    pair("sources[tempest_ws].config", &["access_token"], &[]),
    pair("sources[open_meteo].config", &[], &["endpoint"]),
    pair("sources[ecowitt_local].config", &["shared_secret"], &[]),
    pair(
        "sources[ecowitt_gw_poll].config",
        &["username", "password"],
        &["host"],
    ),
    pair("sources[davis_wll].config", &[], &["host"]),
    pair("sources[openweather].config", &["api_key"], &[]),
    pair("sources[pirate_weather].config", &["api_key"], &[]),
    pair("sources[synoptic].config", &["token"], &[]),
    pair(
        "sources[ambient_weather].config",
        &["app_key", "api_key"],
        &[],
    ),
    pair(
        "sources[netatmo].config",
        &["client_id", "client_secret", "refresh_token"],
        &[],
    ),
    pair(
        "sources[yolink].config",
        &["client_id", "client_secret"],
        &["base_url"],
    ),
    pair("sources[lacrosse].config", &["email", "password"], &[]),
    pair(
        "sources[tuya_cloud].config",
        &["client_id", "client_secret"],
        &["base_url"],
    ),
    pair(
        "sources[ha_passthrough].config",
        &["bearer_token"],
        &["base_url"],
    ),
    pair(
        "sources[mqtt].config",
        &["username", "password"],
        &["broker_host", "broker_port", "tls"],
    ),
    pair("sources[http_webhook].config", &["token"], &[]),
    pair(
        "sources[rest_poll].config",
        &["url", "headers", "body"],
        &["url"],
    ),
    pair(
        "sources[prometheus].config",
        &["url", "username", "password"],
        &["url"],
    ),
    pair(
        "sources[influxdb].config",
        &["url", "token", "username", "password"],
        &["url"],
    ),
    pair("sources[weatherkit].config", &["private_key_pem"], &[]),
    pair("sources[blitzortung].config", &[], &["hosts"]),
    pair(
        "sources[blitzortung].config.mqtt",
        &["username", "password"],
        &["host", "port"],
    ),
    pair(
        "controllers[opensprinkler_direct].config",
        &["password_md5"],
        &["host", "port"],
    ),
    pair(
        "controllers[ha_service_call].config",
        &["bearer_token"],
        &["base_url"],
    ),
    pair(
        "controllers[esphome_native].config",
        &["encryption_key"],
        &["host", "port"],
    ),
    pair("controllers[rachio].config", &["api_token"], &["base_url"]),
    pair("controllers[hydrawise].config", &["api_key"], &[]),
    pair("controllers[bhyve].config", &["email", "password"], &[]),
    pair(
        "controllers[rainbird].config",
        &["email", "password"],
        &["base_url"],
    ),
    pair(
        "controllers[mqtt_command].config",
        &["username", "password"],
        &["broker_host", "broker_port", "tls"],
    ),
    pair(
        "controllers[http_generic].config",
        &["bearer_token"],
        &["base_url"],
    ),
    pair("llm[auto].config", &[], &["probe_order"]),
    pair("llm[ollama].config", &[], &["base_url"]),
    pair("llm[llamacpp].config", &[], &["base_url"]),
    pair("llm[openai_compat].config", &["api_key"], &["base_url"]),
    pair("notifications.web_push", &["vapid_private_path"], &[]),
    pair(
        "notifications.mqtt",
        &["username", "password"],
        &["host", "port", "tls"],
    ),
    pair("notifications.ntfy", &["auth_token"], &["base_url"]),
    pair("notifications.slack", &["webhook_url"], &[]),
];

fn row(at: &str) -> Option<&'static Pair> {
    PAIRS.iter().find(|p| p.at == at)
}

/// Whether a field holds an address. Only there may a login stand in a text
/// without a scheme (`user:password@10.0.0.5`).
fn holds_address(field: &str) -> bool {
    PAIRS.iter().any(|p| p.address.contains(&field))
}

/// What a read shows for a text with a login in it, or None when it has none.
pub fn without_login(field: &str, text: &str) -> Option<String> {
    let mut shown = text.to_string();
    shown.replace_range(login(text, holds_address(field))?, PLACEHOLDER);
    Some(shown)
}

/// Where the login of an address is still the placeholder a read gave.
fn placeholder_login(field: &str, text: &str) -> Option<Range<usize>> {
    login(text, holds_address(field)).filter(|at| &text[at.clone()] == PLACEHOLDER)
}

/// Whether a text still holds a placeholder. Saving it would make the
/// placeholder the secret.
pub fn holds_placeholder(text: &str) -> bool {
    text == PLACEHOLDER || login(text, true).is_some_and(|at| text[at].contains(PLACEHOLDER))
}

/// A secret that was not put back because its address moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    /// `source "ha"`, `ntfy`.
    entry: String,
    /// The fields that changed.
    address: Vec<String>,
    secret: String,
}

/// Put the saved secrets back into a whole configuration sent by a client.
/// `renames` is its hint of new ids to old ones.
///
/// What comes back is empty, or the write must be refused.
#[must_use]
pub fn restore_config(
    candidate: &mut Value,
    saved: &Value,
    renames: &HashMap<String, String>,
) -> Vec<Moved> {
    // A port or a switch the client left out is saved with its default, so
    // the default is what must be compared. What does not decode is compared
    // as it was sent: a field left out then counts as changed, which refuses
    // more and never less.
    if let Some(typed) = serde_json::from_value::<Config>(candidate.clone())
        .ok()
        .and_then(|c| serde_json::to_value(c).ok())
    {
        *candidate = typed;
    }
    restore("", candidate, saved, renames)
}

/// `restore_config` for one part of the configuration, as the table writes
/// it: `controllers` for one controller, `notifications.ntfy`. Empty for all.
#[must_use]
pub fn restore(
    at: &str,
    candidate: &mut Value,
    saved: &Value,
    renames: &HashMap<String, String>,
) -> Vec<Moved> {
    let mut walk = Walk {
        renames,
        moved: Vec::new(),
    };
    let entry = saved
        .get("id")
        .and_then(Value::as_str)
        .map(|id| entry_name(at, id));
    let place = Place {
        at: at.to_string(),
        saved_at: at.to_string(),
        entry,
    };
    if let (Value::Object(candidate), Value::Object(saved)) = (candidate, saved) {
        walk.object(candidate, saved, &place, &[]);
    }
    walk.moved
}

/// `source "ha"` for an entry of `sources`.
fn entry_name(list: &str, id: &str) -> String {
    format!("{} \"{id}\"", list.trim_end_matches('s'))
}

/// Where the walk is, in the words of the table: the object as the client
/// sent it, and as it is saved. They differ when the kind changed.
struct Place {
    at: String,
    saved_at: String,
    entry: Option<String>,
}

impl Place {
    fn within(&self, field: &str) -> Self {
        let join = |at: &str| match at {
            "" => field.to_string(),
            at => format!("{at}.{field}"),
        };
        Self {
            at: join(&self.at),
            saved_at: join(&self.saved_at),
            entry: self.entry.clone(),
        }
    }

    fn of_kind(&self, candidate: &Map<String, Value>, saved: &Map<String, Value>) -> Self {
        let kind = |at: &str, object: &Map<String, Value>| match object
            .get("kind")
            .or_else(|| object.get("provider"))
        {
            Some(Value::String(kind)) => format!("{at}[{kind}]"),
            _ => at.to_string(),
        };
        Self {
            at: kind(&self.at, candidate),
            saved_at: kind(&self.saved_at, saved),
            entry: self.entry.clone(),
        }
    }

    fn name(&self) -> String {
        match (&self.entry, self.at.as_str()) {
            (Some(entry), _) => entry.clone(),
            (None, "notifications.ntfy") => "ntfy".into(),
            (None, "notifications.mqtt") => "Home Assistant over MQTT".into(),
            (None, at) if at.starts_with("llm") => "AI explanations".into(),
            (None, at) => at.to_string(),
        }
    }
}

struct Walk<'a> {
    renames: &'a HashMap<String, String>,
    moved: Vec<Moved>,
}

impl Walk<'_> {
    /// `above`: the address fields that changed in the objects around this one.
    fn object(
        &mut self,
        candidate: &mut Map<String, Value>,
        saved: &Map<String, Value>,
        place: &Place,
        above: &[String],
    ) {
        let place = place.of_kind(candidate, saved);
        let rows: Vec<&Pair> = [row(&place.at), row(&place.saved_at)]
            .into_iter()
            .flatten()
            .collect();
        let mut moved = above.to_vec();
        for field in rows.iter().flat_map(|r| r.address) {
            if changed(candidate.get(*field), saved.get(*field))
                && !moved.iter().any(|m| m == field)
            {
                moved.push(field.to_string());
            }
        }
        // Without a saved address the kind alone said who receives the secret.
        if !rows.is_empty()
            && place.at != place.saved_at
            && rows
                .iter()
                .flat_map(|r| r.address)
                .all(|field| is_empty(saved.get(*field)))
        {
            moved.push("kind".into());
        }
        for (field, value) in candidate.iter_mut() {
            let Some(from) = saved.get(field) else {
                continue;
            };
            match value {
                Value::String(text) if text == PLACEHOLDER => {
                    // The client name of an MQTT session is hidden like a
                    // cloud account's `client_id`, but opens nothing. It is
                    // not in the table, and the broker may change beside it.
                    let because = if rows.iter().any(|r| r.secrets.contains(&field.as_str())) {
                        moved.as_slice()
                    } else {
                        above
                    };
                    if because.is_empty() || is_empty(Some(from)) {
                        *value = from.clone();
                    } else {
                        let secret = if place.at.ends_with(".headers") {
                            format!("{field} header")
                        } else {
                            field.clone()
                        };
                        self.refuse(&place, because, secret);
                    }
                }
                Value::String(text) => {
                    let (Some(at), Some(from)) = (placeholder_login(field, text), from.as_str())
                    else {
                        continue;
                    };
                    let Some(kept) = login(from, holds_address(field)) else {
                        continue;
                    };
                    let mut because = moved.clone();
                    if !same_address(text, from) && !because.contains(field) {
                        because.push(field.clone());
                    }
                    if because.is_empty() {
                        text.replace_range(at, &from[kept]);
                    } else {
                        self.refuse(&place, &because, format!("login in {field}"));
                    }
                }
                Value::Object(object) => {
                    if let Value::Object(from) = from {
                        self.object(object, from, &place.within(field), &moved);
                    }
                }
                Value::Array(list) => {
                    if let Value::Array(from) = from {
                        self.list(list, from, field, &place.within(field), &moved);
                    }
                }
                _ => {}
            }
        }
    }

    fn list(
        &mut self,
        candidate: &mut [Value],
        saved: &[Value],
        field: &str,
        place: &Place,
        above: &[String],
    ) {
        // The saved side decides how entries are matched: the server wrote
        // it, so sources and controllers reliably carry their ids there.
        let by_id = !saved.is_empty() && saved.iter().all(|v| id_of(v).is_some());
        let ids: Vec<String> = candidate
            .iter()
            .filter_map(|v| id_of(v).map(str::to_string))
            .collect();
        let as_long = candidate.len() == saved.len();
        for (i, value) in candidate.iter_mut().enumerate() {
            if by_id {
                // By id and never by position: a reorder or a deletion must
                // not hand one entry the secret of another. A renamed entry
                // is found under its old id when the client names it, and
                // then keeps its secrets under the same rule. A new entry,
                // or a rename without the hint, finds nothing here; its
                // placeholder stays and the caller refuses it as unmatched.
                let Some(id) = id_of(value).map(str::to_string) else {
                    continue;
                };
                let entry = |id: &str| saved.iter().find(|v| id_of(v) == Some(id));
                // The hint covers sources and controllers in one map. An old
                // id that is still in this list was renamed in the other one.
                let renamed = self
                    .renames
                    .get(&id)
                    .filter(|old| !ids.contains(old) || self.renames.contains_key(*old))
                    .and_then(|old| entry(old));
                let Some(from) = renamed.or_else(|| entry(&id)) else {
                    continue;
                };
                if let (Value::Object(value), Value::Object(from)) = (value, from) {
                    let place = Place {
                        entry: Some(entry_name(field, &id)),
                        at: place.at.clone(),
                        saved_at: place.saved_at.clone(),
                    };
                    self.object(value, from, &place, above);
                }
            } else if let Value::String(text) = value {
                let Some(at) = placeholder_login(field, text) else {
                    continue;
                };
                match login_in_list(text, as_long.then_some(i), field, saved) {
                    Some(kept) if above.is_empty() => text.replace_range(at, kept),
                    _ => self.refuse(place, &[field.to_string()], format!("login in {field}")),
                }
            } else if let (Value::Object(value), Some(Value::Object(from))) = (value, saved.get(i))
            {
                self.object(value, from, place, above);
            }
        }
    }

    fn refuse(&mut self, place: &Place, address: &[String], secret: String) {
        self.moved.push(Moved {
            entry: place.name(),
            address: address.to_vec(),
            secret,
        });
    }
}

fn id_of(entry: &Value) -> Option<&str> {
    entry.get("id").and_then(Value::as_str)
}

/// The saved login for an address in a list: that of the same text, else that
/// of the same address. Two logins for one address are told apart by their
/// place, as long as the list kept its length.
fn login_in_list<'a>(
    text: &str,
    place: Option<usize>,
    field: &str,
    saved: &'a [Value],
) -> Option<&'a str> {
    let all: Vec<(usize, &str, &str)> = saved
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            let from = v.as_str()?;
            Some((i, from, &from[login(from, holds_address(field))?]))
        })
        .collect();
    let find = |same: &dyn Fn(&str) -> bool| {
        let hits: Vec<_> = all.iter().filter(|(_, from, _)| same(from)).collect();
        let (_, _, first) = hits.first()?;
        if hits.iter().all(|(_, _, kept)| kept == first) {
            return Some(*first);
        }
        hits.iter()
            .find(|(i, _, _)| Some(*i) == place)
            .map(|(_, _, kept)| *kept)
    };
    find(&|from| without_login(field, from).as_deref() == Some(text))
        .or_else(|| find(&|from| same_address(text, from)))
}

fn is_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        _ => false,
    }
}

fn changed(candidate: Option<&Value>, saved: Option<&Value>) -> bool {
    match (candidate, saved) {
        (a, b) if is_empty(a) && is_empty(b) => false,
        (Some(Value::Array(_)), _) | (_, Some(Value::Array(_))) => false,
        (Some(Value::String(a)), Some(Value::String(b))) => !same_address(a, b),
        (a, b) => a != b,
    }
}

/// Whether two texts name one server: scheme, host and port, as the network
/// library reads them. A text it cannot read is only the same as itself.
///
/// The settings file expands `${VAR}` when it is loaded; a test, the setup
/// draft and the running parts take the text as it stands. The two readings
/// can name two servers (`https://home${VAR}@elsewhere`), so both must name
/// the saved one. An address that is only a reference therefore counts as
/// changed, also when its value is the saved address.
fn same_address(candidate: &str, saved: &str) -> bool {
    let saved = saved.trim();
    let shown = login(saved, true).map(|at| {
        let mut shown = saved.to_string();
        shown.replace_range(at, PLACEHOLDER);
        shown
    });
    let text = candidate.trim();
    if text == PLACEHOLDER || text.eq_ignore_ascii_case(saved) || shown.as_deref() == Some(text) {
        return true;
    }
    let names_saved = |text: &str| server(text).is_some_and(|to| Some(to) == server(saved));
    names_saved(text)
        && crate::config::loader::interpolate_env(text).is_ok_and(|loaded| names_saved(&loaded))
}

fn server(text: &str) -> Option<(String, String, Option<u16>)> {
    let (scheme, url) = if text.contains("://") {
        let url = reqwest::Url::parse(text).ok()?;
        (url.scheme().to_string(), url)
    } else if text.contains(['/', '\\', '?', '#']) {
        // The adapter adds a port to a host field. It would end up in the path.
        return None;
    } else {
        let url = reqwest::Url::parse(&format!("http://{text}")).ok()?;
        (String::new(), url)
    };
    let host = url.host_str()?.to_ascii_lowercase();
    Some((scheme, host, url.port_or_known_default()))
}

/// The answer to a write that would send a saved secret to another address.
pub fn refuse(moved: &[Moved]) -> Response {
    let failure = Failure::new(FailureCode::SecretAddress, "configuration save");
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({
            "error": "secret_address_changed",
            "detail": explain(moved),
            "diagnostic": FailureRecord::now(failure),
        })),
    )
        .into_response()
}

/// What changed, what to enter again and that nothing was saved, for a person
/// who sees this sentence alone.
fn explain(moved: &[Moved]) -> String {
    let mut out = String::from("Nothing was saved.");
    let mut rest = moved;
    while let Some(first) = rest.first() {
        let alike = rest
            .iter()
            .take_while(|m| m.entry == first.entry && m.address == first.address)
            .count();
        let secrets: Vec<&str> = rest[..alike].iter().map(|m| m.secret.as_str()).collect();
        out.push_str(&format!(
            " The {} of {} changed, and a saved secret goes only to the address it was saved with. Enter the {} again, or undo the change.",
            listed(&first.address),
            first.entry,
            listed(&secrets),
        ));
        rest = &rest[alike..];
    }
    out
}

/// The fields that changed, for an answer in other words.
pub fn moved_fields(moved: &[Moved]) -> String {
    let mut fields: Vec<&str> = moved
        .iter()
        .flat_map(|m| &m.address)
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    fields.dedup();
    listed(&fields)
}

/// `a`, `a and b`, `a, b and c`.
fn listed<S: AsRef<str>>(items: &[S]) -> String {
    let items: Vec<&str> = items.iter().map(AsRef::as_ref).collect();
    match items.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, before)) => format!("{} and {last}", before.join(", ")),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::config::{redact_secrets, remaining_sentinels};
    use serde_json::json;
    use std::collections::BTreeSet;

    const SECRET: &str = "saved-s3cret";

    /// An address that holds a key, so that every way to hide a field counts.
    const TEXT: &str = "https://h.example/?api_key=k";

    /// One field of the schema: the path of its object as the table writes
    /// it, its name, and an example of its value.
    type Field = (String, String, Value);

    /// Every field of the schema that holds a value.
    fn fields(schema: &Value, root: &Value, at: &str, name: &str, out: &mut Vec<Field>) {
        let schema = match schema["$ref"].as_str() {
            Some(to) => root.pointer(&to[1..]).unwrap(),
            None => schema,
        };
        let inside = match (at, name) {
            ("", name) => name.to_string(),
            (at, "") => at.to_string(),
            (at, name) => format!("{at}.{name}"),
        };
        if inside.matches('.').count() > 8 {
            return; // a type that holds itself
        }
        let is = |kind: &str| {
            schema["type"] == kind
                || schema["type"]
                    .as_array()
                    .is_some_and(|all| all.iter().any(|t| t == kind))
        };
        if is("string") && schema["const"].is_null() && schema["enum"].is_null() {
            out.push((at.into(), name.into(), json!(TEXT)));
        }
        if is("integer") || is("number") || is("boolean") {
            out.push((at.into(), name.into(), json!(1)));
        }
        for one_of in ["oneOf", "anyOf", "allOf"] {
            for part in schema[one_of].as_array().into_iter().flatten() {
                fields(part, root, at, name, out);
            }
        }
        // A list or a map of values is a field of its own.
        for key in ["items", "additionalProperties"] {
            if !schema[key].is_object() {
                continue;
            }
            let before = out.len();
            fields(&schema[key], root, at, name, out);
            for (_, _, one) in out[before..]
                .iter_mut()
                .filter(|(a, n, _)| a == at && n == name)
            {
                *one = match key {
                    "items" => json!([one.take()]),
                    _ => json!({ "Authorization": one.take() }),
                };
            }
        }
        if let Some(properties) = schema["properties"].as_object() {
            let kind = ["kind", "provider"]
                .iter()
                .find_map(|tag| schema["properties"][*tag]["const"].as_str());
            let object = kind.map_or(inside.clone(), |kind| format!("{inside}[{kind}]"));
            for (name, field) in properties {
                fields(field, root, &object, name, out);
            }
        }
    }

    fn schema_fields() -> Vec<Field> {
        let schema = serde_json::to_value(schemars::schema_for!(Config)).unwrap();
        let mut out = Vec::new();
        fields(&schema, &schema, "", "", &mut out);
        out
    }

    fn hidden((_, name, example): &Field) -> bool {
        let mut v = json!({ name.as_str(): example });
        redact_secrets(&mut v);
        v.to_string().contains(PLACEHOLDER)
    }

    /// The page takes a login and the address it was typed for as one. It has
    /// its own list of the fields, because this table is not in the browser.
    #[test]
    fn the_page_knows_every_login_that_goes_to_an_address() {
        use crate::components::config_client::LOGIN;
        let beside = PAIRS.iter().filter(|p| !p.address.is_empty());
        let missing: Vec<String> = beside
            .flat_map(|p| p.secrets.iter().map(move |s| (p, *s)))
            .filter(|(p, s)| !p.address.contains(s) && !LOGIN.contains(s))
            .map(|(p, s)| format!("{}.{s}", p.at))
            .collect();
        assert!(missing.is_empty(), "add to LOGIN: {missing:?}");
    }

    /// A new secret in the schema must be placed in the table: this fails
    /// until it is, and until the read hides it.
    #[test]
    fn every_secret_in_the_schema_is_in_the_table() {
        // Hidden on a read, but no credential.
        const SESSION_NAMES: [&str; 2] = [
            "sources[mqtt].config.client_id",
            "controllers[mqtt_command].config.client_id",
        ];
        // Named like a secret, and shown on purpose.
        const NO_SECRETS: [&str; 5] = [
            "auth.proxy_auth_allow",
            "auth.proxy_auth_header",
            "sources[met_norway].config.user_agent",
            "sources[nws].config.user_agent",
            // Printed in the token's own header; the PEM is the secret.
            "sources[weatherkit].config.key_id",
        ];
        const SOUNDS_SECRET: [&str; 12] = [
            "pass", "token", "secret", "key", "cred", "pem", "auth", "login", "user", "mail",
            "cert", "priv",
        ];
        let fields = schema_fields();
        let path = |(at, name, _): &Field| format!("{at}.{name}");
        let found: BTreeSet<String> = fields.iter().filter(|f| hidden(f)).map(path).collect();
        let listed: BTreeSet<String> = PAIRS
            .iter()
            .flat_map(|p| p.secrets.iter().map(move |s| format!("{}.{s}", p.at)))
            .chain(SESSION_NAMES.map(String::from))
            .collect();
        assert_eq!(found, listed, "hidden by a read, and in the table");
        let shown: BTreeSet<String> = fields
            .iter()
            .filter(|f| f.2 != json!(1) && !hidden(f))
            .filter(|f| SOUNDS_SECRET.iter().any(|s| f.1.contains(s)))
            .map(path)
            .collect();
        assert_eq!(
            shown,
            BTreeSet::from(NO_SECRETS.map(String::from)),
            "sounds like a secret: hide it in redact_secrets and place it in the table, or say here why not"
        );
    }

    /// Every address in an entry stands in the table, so a port or a TLS
    /// switch added later counts too.
    #[test]
    fn every_address_in_the_schema_is_in_the_table() {
        const NO_ADDRESS: [&str; 2] = [
            "notifications.slack.webhook_url", // the secret itself
            "sources[ambient_weather].config.mac_address",
        ];
        const SOUNDS_ADDRESS: [&str; 13] = [
            "address", "broker", "domain", "endpoint", "host", "hosts", "port", "scheme", "server",
            "ssl", "tls", "url", "urls",
        ];
        let fields = schema_fields();
        for (at, name, example) in &fields {
            let part_of_an_entry = ["sources[", "controllers[", "llm", "notifications"]
                .iter()
                .any(|part| at.starts_with(part));
            let sounds = name.split('_').any(|word| SOUNDS_ADDRESS.contains(&word));
            let path = format!("{at}.{name}");
            let listed = row(at).is_some_and(|r| r.address.contains(&name.as_str()));
            if part_of_an_entry && sounds && !NO_ADDRESS.contains(&path.as_str()) {
                assert!(listed, "{path} is no address in the table");
            }
            // A list is compared address by address, so no secret beside it
            // would be held back.
            if listed && example.is_array() {
                assert!(row(at).unwrap().secrets.is_empty(), "{path}");
            }
        }
        for pair in PAIRS {
            for address in pair.address {
                assert!(
                    fields
                        .iter()
                        .any(|(at, name, _)| at == pair.at && name == address),
                    "{}.{address} is not in the schema",
                    pair.at
                );
            }
        }
    }

    /// A configuration that holds one object of the table.
    fn config(at: &str, object: Value) -> Value {
        at.split('.').rev().fold(object, |mut value, part| {
            let Some((name, kind)) = part.split_once('[') else {
                return json!({ part: value });
            };
            let kind = json!(kind.trim_end_matches(']'));
            if name == "llm" {
                value["provider"] = kind;
                return json!({ name: value });
            }
            value["id"] = json!("one");
            value["kind"] = kind;
            json!({ name: [value] })
        })
    }

    /// The object of the table in it.
    fn object<'a>(config: &'a mut Value, at: &str) -> &'a mut Value {
        at.split('.')
            .fold(config, |value, part| match part.split_once('[') {
                Some((name, _)) if name != "llm" => &mut value[name][0],
                Some((name, _)) => &mut value[name],
                None => &mut value[part],
            })
    }

    fn kept(field: &str) -> Value {
        match field {
            "base_url" | "url" | "endpoint" => json!("https://old.example:8443/a"),
            "hosts" | "probe_order" => json!(["https://old.example:8443/a"]),
            "host" | "broker_host" => json!("old.example"),
            "port" | "broker_port" => json!(1883),
            "tls" => json!(true),
            "headers" => json!({ "Authorization": SECRET }),
            _ => json!(SECRET),
        }
    }

    /// Other servers, and texts made to look like the saved one.
    fn elsewhere(field: &str) -> Vec<Value> {
        match field {
            "base_url" | "url" | "endpoint" => [
                "http://old.example:8443/a",
                "https://new.example:8443/a",
                "https://old.example:9443/a",
                "https://old.example/a",
                "https://old.example:8443@new.example/a",
                "https://new.example\\@old.example:8443/a",
                "https://new.example:/@old.example:8443/a",
                "https://new.example?@old.example:8443/a",
                "old.example:8443/a",
                "",
            ]
            .map(|v| json!(v))
            .to_vec(),
            "host" | "broker_host" => [
                "new.example",
                "old.example:81",
                "old.example/x",
                "old.example?",
                "new.example/@old.example",
                "new.example:/@old.example",
                "old.example@new.example",
            ]
            .map(|v| json!(v))
            .to_vec(),
            "port" | "broker_port" => vec![json!(1884)],
            "tls" => vec![json!(false)],
            _ => panic!("{field} is no address"),
        }
    }

    /// The same server, written another way.
    fn same(field: &str) -> Vec<Value> {
        match field {
            "base_url" | "url" | "endpoint" => [
                "https://old.example:8443/b?units=us",
                "https://OLD.example:8443",
                " https://old.example:8443/a ",
                "https://me:typed@old.example:8443/a",
            ]
            .map(|v| json!(v))
            .to_vec(),
            "host" | "broker_host" => vec![json!("OLD.example"), json!("me:typed@old.example")],
            _ => vec![kept(field)],
        }
    }

    fn put_back(sent: &mut Value, saved: &Value) -> Vec<Moved> {
        restore("", sent, saved, &HashMap::new())
    }

    /// Every secret is back.
    fn accepted(sent: &mut Value, saved: &Value) {
        let moved = put_back(sent, saved);
        assert!(moved.is_empty(), "{moved:?}");
    }

    fn read(saved: &Value) -> Value {
        let mut shown = saved.clone();
        redact_secrets(&mut shown);
        assert!(!shown.to_string().contains(SECRET), "{shown}");
        shown
    }

    /// The table, pair by pair: a secret comes back to the address it was
    /// saved with, whatever else changed, and to no other.
    #[test]
    fn every_secret_stays_with_its_address() {
        for pair in PAIRS {
            let all: Map<String, Value> = pair
                .address
                .iter()
                .chain(pair.secrets)
                .map(|f| (f.to_string(), kept(f)))
                .collect();
            let saved = config(pair.at, Value::Object(all));
            let shown = read(&saved);
            let mut back = shown.clone();
            accepted(&mut back, &saved);
            assert_eq!(back, saved, "{}", pair.at);

            for secret in pair.secrets.iter().filter(|s| !pair.address.contains(s)) {
                let named = match *secret {
                    "headers" => "Authorization header",
                    secret => secret,
                };
                for field in pair.address {
                    let asked = |value: &Value| {
                        let mut sent = shown.clone();
                        object(&mut sent, pair.at)[*field] = value.clone();
                        sent
                    };
                    for value in elsewhere(field) {
                        let case = format!("{} {secret} {field} {value}", pair.at);
                        let mut sent = asked(&value);
                        let moved = put_back(&mut sent, &saved);
                        assert!(!sent.to_string().contains(SECRET), "{case}");
                        assert!(
                            moved
                                .iter()
                                .any(|m| m.secret == named && m.address == [*field]),
                            "{case}: {moved:?}"
                        );
                        let text = explain(&moved);
                        for part in ["Nothing was saved.", named, *field] {
                            assert!(text.contains(part), "{case}: {text}");
                        }
                        // With the secrets entered again the write goes on.
                        let mut typed = asked(&value);
                        for secret in pair.secrets.iter().filter(|s| !pair.address.contains(s)) {
                            object(&mut typed, pair.at)[*secret] = json!("typed");
                        }
                        let wanted = typed.clone();
                        accepted(&mut typed, &saved);
                        assert_eq!(typed, wanted, "{case}");
                    }
                    for value in same(field) {
                        let mut sent = asked(&value);
                        accepted(&mut sent, &saved);
                        assert_eq!(object(&mut sent, pair.at)[*field], value);
                        assert_eq!(object(&mut sent, pair.at)[*secret], kept(secret));
                    }
                }
            }
        }
    }

    /// A login in any address field is hidden, comes back unchanged, and goes
    /// nowhere else.
    #[test]
    fn a_login_stays_with_its_address() {
        for pair in PAIRS {
            for field in pair.address {
                let plain = kept(field).to_string();
                if !plain.contains("old.example") {
                    continue;
                }
                let with = |address: &str| -> Value {
                    serde_json::from_str(&plain.replace("old.example", address)).unwrap()
                };
                let mut all: Map<String, Value> = pair
                    .address
                    .iter()
                    .map(|f| (f.to_string(), kept(f)))
                    .collect();
                all.insert(field.to_string(), with(&format!("me:{SECRET}@old.example")));
                let saved = config(pair.at, Value::Object(all));
                let case = format!("{}.{field}", pair.at);
                let mut shown = read(&saved);
                assert_eq!(
                    object(&mut shown, pair.at)[*field],
                    with("***redacted***@old.example"),
                    "{case}: host and port stay readable"
                );
                let mut back = shown.clone();
                accepted(&mut back, &saved);
                assert_eq!(back, saved, "{case}");

                let mut sent = shown.clone();
                object(&mut sent, pair.at)[*field] = with("***redacted***@new.example");
                let moved = put_back(&mut sent, &saved);
                assert!(!sent.to_string().contains(SECRET), "{case}");
                assert_eq!(moved.len(), 1, "{case}");
                assert_eq!(moved[0].secret, format!("login in {field}"));

                // A port field beside the address is part of it.
                for port in pair.address.iter().filter(|f| f.contains("port")) {
                    let mut sent = shown.clone();
                    object(&mut sent, pair.at)[*port] = json!(1884);
                    let moved = put_back(&mut sent, &saved);
                    assert!(!sent.to_string().contains(SECRET), "{case}");
                    assert_eq!(moved.len(), 1, "{case}");
                }

                // A login typed over the placeholder, or taken out, is kept.
                for typed in ["you:typed@new.example", "old.example"] {
                    let mut sent = shown.clone();
                    object(&mut sent, pair.at)[*field] = with(typed);
                    accepted(&mut sent, &saved);
                    assert_eq!(object(&mut sent, pair.at)[*field], with(typed));
                }
            }
        }
    }

    #[test]
    fn a_login_in_a_plain_text_field_is_held_the_same_way() {
        let saved = json!({ "zones": { "lawn": {
            "display_name": "me@home", "photo_url": format!("https://me:{SECRET}@pics.example/lawn.jpg"),
        } } });
        let shown = read(&saved);
        assert_eq!(shown["zones"]["lawn"]["display_name"], "me@home");
        assert_eq!(
            shown["zones"]["lawn"]["photo_url"],
            "https://***redacted***@pics.example/lawn.jpg"
        );
        let mut sent = shown.clone();
        sent["zones"]["lawn"]["photo_url"] = json!("https://***redacted***@pics.example/other.jpg");
        accepted(&mut sent, &saved);
        assert_eq!(
            sent["zones"]["lawn"]["photo_url"],
            format!("https://me:{SECRET}@pics.example/other.jpg")
        );
        sent["zones"]["lawn"]["photo_url"] = json!("https://***redacted***@new.example/lawn.jpg");
        assert_eq!(put_back(&mut sent, &saved).len(), 1);
    }

    /// A placeholder that is only part of a login is not a login to save.
    #[test]
    fn a_leftover_placeholder_is_found_in_an_address() {
        let config = json!({ "llm": { "provider": "ollama", "config": {
            "base_url": "http://***redacted***:typed@h:11434", "model": "m" } } });
        let mut left = Vec::new();
        remaining_sentinels(&config, "$", &mut left);
        assert_eq!(left, ["$.llm.config.base_url"]);
    }

    /// A password with a bare slash makes an address no library can read. It
    /// is still saved back as it was.
    #[test]
    fn an_address_that_cannot_be_read_comes_back_unchanged() {
        let saved = json!({ "sources": [{ "id": "ha", "kind": "ha_passthrough", "config": {
            "base_url": format!("http://me:a/{SECRET}@ha.example:8123"), "bearer_token": SECRET } }] });
        let mut sent = read(&saved);
        assert_eq!(
            sent["sources"][0]["config"]["base_url"],
            "http://***redacted***@ha.example:8123"
        );
        accepted(&mut sent, &saved);
        assert_eq!(sent, saved);
    }

    /// Addresses in a list are matched by what they say, never by place.
    #[test]
    fn a_login_in_a_list_follows_its_address() {
        let probe = |order: Value| json!({ "llm": { "provider": "auto", "config": { "probe_order": order } } });
        let saved = probe(json!([
            format!("http://a:1{SECRET}@one.example:8080"),
            "http://two.example:8080",
            format!("http://b:2{SECRET}@three.example:8080"),
        ]));
        read(&saved);
        let mut sent = probe(json!([
            "http://***redacted***@three.example:8080",
            "http://***redacted***@one.example:8080",
        ]));
        accepted(&mut sent, &saved);
        assert_eq!(
            sent,
            probe(json!([
                format!("http://b:2{SECRET}@three.example:8080"),
                format!("http://a:1{SECRET}@one.example:8080"),
            ]))
        );
        let mut sent = probe(json!(["http://***redacted***@two.example:8080"]));
        assert_eq!(put_back(&mut sent, &saved).len(), 1);

        // Two logins for one address: their place decides, and only while
        // nothing was added or removed.
        let twice = probe(json!([
            format!("http://a:1{SECRET}@one.example:8080"),
            format!("http://b:2{SECRET}@one.example:8080"),
        ]));
        let mut sent = read(&twice);
        accepted(&mut sent, &twice);
        assert_eq!(sent, twice);
        let mut sent = probe(json!(["http://***redacted***@one.example:8080"]));
        assert_eq!(put_back(&mut sent, &twice).len(), 1);
    }

    fn two_brokers() -> Value {
        let broker = |id: &str, host: &str, password: &str| {
            json!({ "id": id, "kind": "mqtt", "config": {
                "broker_host": host, "broker_port": 1883, "tls": false,
                "client_id": "localsky", "username": "me", "password": password } })
        };
        json!({ "sources": [
            broker("one", "one.example", &format!("1{SECRET}")),
            broker("two", "two.example", &format!("2{SECRET}")),
        ] })
    }

    /// Entries are matched by id. A renamed one takes its secrets along when
    /// the client says what it was called, and only at its old address. One
    /// without a hint, and a new one, have nothing saved.
    #[test]
    fn renamed_and_new_entries_get_only_their_own_secret() {
        let saved = two_brokers();
        let renamed = |hint: &[(&str, &str)], host: &str| {
            let mut sent = read(&saved);
            sent["sources"][1]["id"] = json!("three");
            sent["sources"][1]["config"]["broker_host"] = json!(host);
            sent["sources"].as_array_mut().unwrap().swap(0, 1);
            let hint = hint
                .iter()
                .map(|(new, old)| (new.to_string(), old.to_string()))
                .collect();
            let moved = restore("", &mut sent, &saved, &hint);
            let mut left = Vec::new();
            remaining_sentinels(&sent, "$", &mut left);
            (
                sent["sources"][0]["config"]["password"].clone(),
                moved,
                left.len(),
            )
        };
        let (password, moved, left) = renamed(&[("three", "two")], "two.example");
        assert_eq!((password, left), (json!(format!("2{SECRET}")), 0));
        assert!(moved.is_empty());

        let (password, moved, _) = renamed(&[("three", "two")], "new.example");
        assert_eq!(password, PLACEHOLDER);
        assert_eq!(moved.len(), 2);
        let text = explain(&moved);
        assert!(
            text.starts_with(
                "Nothing was saved. The broker_host of source \"three\" changed, and a saved \
                 secret goes only to the address it was saved with. Enter the "
            ) && text.ends_with(" again, or undo the change."),
            "{text}"
        );

        // No hint, and a hint that belongs to a controller of that name.
        for hint in [vec![], vec![("three", "one")]] {
            let (password, moved, left) = renamed(&hint, "two.example");
            assert_eq!(password, PLACEHOLDER);
            assert!(moved.is_empty());
            assert_eq!(left, 3, "client name, user name and password");
        }
    }

    /// The name of an MQTT session is no credential, so a broker without a
    /// login can move without entering anything again.
    #[test]
    fn an_mqtt_client_name_moves_with_its_entry() {
        let mut saved = two_brokers();
        for field in ["username", "password"] {
            saved["sources"][0]["config"][field] = Value::Null;
        }
        let mut sent = read(&saved);
        sent["sources"][0]["config"]["broker_host"] = json!("new.example");
        accepted(&mut sent, &saved);
        assert_eq!(sent["sources"][0]["config"]["client_id"], "localsky");
    }

    /// Where the vendor's address is in the adapter, the kind is the address.
    #[test]
    fn a_vendor_key_does_not_move_to_another_kind() {
        let entry = |kind: &str, config: Value| json!({ "sources": [{ "id": "one", "kind": kind, "config": config }] });
        let saved = entry("pirate_weather", json!({ "api_key": SECRET }));
        for other in [
            entry("openweather", json!({ "api_key": PLACEHOLDER })),
            entry(
                "influxdb",
                json!({ "url": "http://h", "api_key": PLACEHOLDER }),
            ),
        ] {
            let mut sent = other;
            let moved = put_back(&mut sent, &saved);
            assert!(
                explain(&moved).contains("kind of source \"one\" changed"),
                "{moved:?}"
            );
            assert!(!sent.to_string().contains(SECRET));
        }
        // Two kinds that ask one server: nothing moved.
        let login = |url: &str, password: &str| json!({ "url": url, "password": password });
        let saved = entry("prometheus", login("http://h:9090", SECRET));
        let mut sent = entry("influxdb", login("http://h:9090", PLACEHOLDER));
        accepted(&mut sent, &saved);
        assert_eq!(sent["sources"][0]["config"]["password"], SECRET);
    }

    /// The file expands `${VAR}` and a test takes the text as it stands, so
    /// a secret goes along only where both readings name its server.
    #[test]
    fn a_reference_in_an_address_must_name_the_saved_server_both_ways() {
        std::env::set_var("LOCALSKY_TEST_SECRET_ADDRESS", "http://ha.example:8123");
        std::env::set_var("LOCALSKY_TEST_SECRET_PATH", "/x");
        let named = |address: &str| {
            json!({ "sources": [{ "id": "ha", "kind": "ha_passthrough", "config": {
                "base_url": address, "bearer_token": PLACEHOLDER } }] })
        };
        let mut saved = named("http://ha.example:8123");
        saved["sources"][0]["config"]["bearer_token"] = json!(SECRET);
        for (address, refused) in [
            (
                "http://ha.example:8123${LOCALSKY_TEST_SECRET_PATH}@other.example",
                1,
            ),
            (
                "http://other.example${LOCALSKY_TEST_SECRET_PATH}@ha.example:8123",
                1,
            ),
            ("${LOCALSKY_TEST_SECRET_ADDRESS}", 1),
            ("http://ha.example:8123/${LOCALSKY_NEVER_SET_43}", 1),
            ("http://ha.example:8123/${LOCALSKY_TEST_SECRET_PATH}", 0),
        ] {
            let mut sent = named(address);
            assert_eq!(put_back(&mut sent, &saved).len(), refused, "{address}");
            let token = if refused == 0 { SECRET } else { PLACEHOLDER };
            assert_eq!(sent["sources"][0]["config"]["bearer_token"], token);
        }
    }

    /// A field the client leaves out is saved with its default, so a port it
    /// drops is a port it changes.
    #[test]
    fn a_field_left_out_counts_as_its_default() {
        let with_port = |port: u16| {
            let mut saved = serde_json::to_value(Config::default()).unwrap();
            saved["sources"] = json!([{ "id": "one", "kind": "mqtt", "config": {
                "broker_host": "one.example", "broker_port": port,
                "password": SECRET, "subscriptions": [] } }]);
            let typed: Config = serde_json::from_value(saved).unwrap();
            serde_json::to_value(typed).unwrap()
        };
        for (port, refused) in [(1883, 0), (1884, 1)] {
            let saved = with_port(port);
            let mut sent = read(&saved);
            for field in ["broker_port", "tls"] {
                let config = sent["sources"][0]["config"].as_object_mut().unwrap();
                assert!(config.remove(field).is_some());
            }
            let moved = restore_config(&mut sent, &saved, &HashMap::new());
            assert_eq!(moved.len(), refused, "port {port}: {moved:?}");
        }
    }
}
