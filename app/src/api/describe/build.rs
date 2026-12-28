//! The description, built from the route table and the types.

use std::collections::BTreeSet;

use schemars::generate::{SchemaGenerator, SchemaSettings};
use schemars::{JsonSchema, Schema};
use serde_json::{json, Map, Value};

use super::routes::{Access, Content, Revision, Route, GROUPS};

/// How a type is asked for its schema.
pub type SchemaOf = fn(&mut SchemaGenerator) -> Schema;

pub fn schema_of<T: JsonSchema>(types: &mut SchemaGenerator) -> Schema {
    types.subschema_for::<T>()
}

const ANSWERS: &str = "#/components/schemas/";
const REQUESTS: &str = "#/components/requests/";
const REVISION: &str = "X-LocalSky-Config-Revision";

fn settings(names: &'static str) -> SchemaSettings {
    SchemaSettings::draft2020_12().with(|s| {
        s.meta_schema = None;
        s.definitions_path = names.trim_start_matches('#').trim_end_matches('/').into();
    })
}

/// The whole document.
pub fn description() -> Value {
    let mut answers = settings(ANSWERS).for_serialize().into_generator();
    let mut requests = settings(REQUESTS).for_deserialize().into_generator();
    let mut paths = Map::new();
    for route in super::routes::all() {
        let operation = operation(&route, &mut answers, &mut requests);
        let methods = paths.entry(route.path).or_insert_with(|| json!({}));
        let earlier = std::mem::replace(&mut methods[route.method], operation);
        assert!(earlier.is_null(), "{} {} twice", route.method, route.path);
    }
    let error = Value::from(schema_of::<super::answers::Error>(&mut answers));
    let mut schemas = answers.take_definitions(true);
    schemas.values_mut().for_each(|s| tidy(s, true));
    let mut sent = requests.take_definitions(true);
    sent.values_mut().for_each(|s| tidy(s, false));
    let renamed = add_requests(&mut schemas, sent);
    super::words::correct(&mut schemas);

    let mut document = json!({
        "openapi": "3.1.0",
        "info": {
            "title": "LocalSky API",
            "version": crate::api::info::API_VERSION,
            "summary": "Weather and watering on your own server.",
            "description": "Every address below starts with `/api/v1`. An answer can gain fields \
                in a later version, so ignore what you do not know. A reading nobody has is \
                `null`, never 0. The unit stands in the name of a field and does not follow the \
                units chosen for the screen.",
            "license": { "name": "Apache-2.0", "identifier": "Apache-2.0" },
        },
        "servers": [{ "url": "/api/v1", "description": "The server this file came from." }],
        "security": [{ "LocalSkyToken": [] }, { "session": [] }],
        "tags": GROUPS.iter().map(|g| json!({ "name": g.name, "description": g.words })).collect::<Vec<_>>(),
        "paths": paths,
        "components": {
            "securitySchemes": {
                "LocalSkyToken": {
                    "type": "http",
                    "scheme": "bearer",
                    "description": "An API token from Settings, Account. It can do what its owner can; there is no token for reading only.",
                },
                "session": {
                    "type": "apiKey",
                    "in": "cookie",
                    "name": crate::auth::SESSION_COOKIE,
                    "description": "A browser that has signed in.",
                },
            },
            "responses": {
                "Error": {
                    "description": "The request failed. A proxy in front of LocalSky can answer in its own form.",
                    "headers": { "X-LocalSky-Request-Id": {
                        "description": "Names this request in the server's log.",
                        "schema": { "type": "string" },
                    } },
                    "content": { "application/json": { "schema": error } },
                },
            },
            "schemas": schemas,
        },
    });
    point(&mut document["paths"], REQUESTS, &|name| {
        let own = renamed.contains(name).then_some("Request");
        format!("{ANSWERS}{name}{}", own.unwrap_or_default())
    });
    document
}

fn operation(
    route: &Route,
    answers: &mut SchemaGenerator,
    requests: &mut SchemaGenerator,
) -> Value {
    let mut words = route.text.to_string();
    if let Some(rule) = route.access.words() {
        words = format!("{words}\n\n{rule}").trim_start().to_string();
    }
    let names_revision = |response: &mut Value| {
        if route.revision != Revision::None {
            response["headers"] = json!({ REVISION: {
                "description": "The revision the configuration has now.",
                "schema": { "type": "string" },
            }});
        }
    };
    let mut operation = json!({
        "operationId": route.id,
        "tags": [route.group],
        "summary": route.summary,
        "x-localsky-access": route.access.name(),
        "responses": { "default": { "$ref": "#/components/responses/Error" } },
    });
    if !words.is_empty() {
        operation["description"] = words.into();
    }
    if route.old {
        operation["deprecated"] = true.into();
    }
    if route.access == Access::Open {
        operation["security"] = json!([]);
    }
    let parameters = parameters(route);
    if !parameters.is_empty() {
        operation["parameters"] = parameters.into();
    }
    if let Some((words, content)) = &route.body {
        operation["requestBody"] = json!({
            "description": words,
            "required": route.body_required,
            "content": described(content, requests, false),
        });
    }
    let responses = operation["responses"].as_object_mut().expect("just made");
    for answer in &route.answers {
        let mut response = json!({ "description": answer.words });
        let content = described(&answer.content, answers, true);
        if !content.is_null() {
            response["content"] = content;
        }
        if let Some(kind) = answer.or_file {
            response["content"][kind] = json!({});
        }
        if let Content::Events(events) = &answer.content {
            let events = events.iter().map(|(name, schema)| {
                let schema = Value::from(schema(answers));
                (name.to_string(), schema)
            });
            response["x-localsky-events"] = Value::Object(events.collect());
        }
        names_revision(&mut response);
        responses.insert(answer.status.to_string(), response);
    }
    for (status, words) in &route.failures {
        let mut response = json!({
            "description": words,
            "content": { "application/json": { "schema": { "$ref": format!("{ANSWERS}Error") } } },
        });
        if *status == 409 && route.revision == Revision::Checked {
            names_revision(&mut response);
        }
        let earlier = responses.insert(status.to_string(), response);
        assert!(
            earlier.is_none(),
            "{} {} says {status} twice",
            route.method,
            route.path
        );
    }
    operation
}

fn described(content: &Content, types: &mut SchemaGenerator, answer: bool) -> Value {
    match content {
        Content::Json(schema) => {
            let mut schema = Value::from(schema(types));
            tidy(&mut schema, answer);
            json!({ "application/json": { "schema": schema } })
        }
        Content::Events(_) => json!({ "text/event-stream": { "schema": { "type": "string" } } }),
        Content::File(kinds) => kinds
            .iter()
            .map(|kind| (kind.to_string(), json!({})))
            .collect::<Map<_, _>>()
            .into(),
        Content::Nothing => Value::Null,
    }
}

/// The parts of the address in braces, then the fields of the type the handler
/// reads the query into.
fn parameters(route: &Route) -> Vec<Value> {
    let mut parameters: Vec<Value> = route
        .places
        .iter()
        .map(|(name, words)| {
            json!({ "name": name, "in": "path", "required": true, "description": words, "schema": { "type": "string" } })
        })
        .collect();
    if route.revision == Revision::Checked {
        parameters.push(json!({
            "name": REVISION,
            "in": "header",
            "required": false,
            "description": "A header with the revision this was made from. Without it nothing is compared.",
            "schema": { "type": "string" },
        }));
    }
    let Some(query) = route.query else {
        return parameters;
    };
    let mut types = SchemaSettings::draft2020_12()
        .with(|s| {
            s.meta_schema = None;
            s.inline_subschemas = true;
        })
        .for_deserialize()
        .into_generator();
    let mut query = Value::from(query(&mut types));
    tidy(&mut query, false);
    let required: Vec<&Value> = query["required"].as_array().into_iter().flatten().collect();
    for (name, schema) in query["properties"].as_object().into_iter().flatten() {
        let mut schema = schema.clone();
        let object = schema.as_object_mut().expect("a described field");
        let words = object.remove("description").unwrap_or_default();
        // Leaving a parameter out is how it is not given; no query says null.
        if let Some(Value::Array(kinds)) = object.get_mut("type") {
            kinds.retain(|kind| kind != "null");
            if let [kind] = kinds.as_slice() {
                let kind = kind.clone();
                object.insert("type".into(), kind);
            }
        }
        if object.get("default") == Some(&Value::Null) {
            object.remove("default");
        }
        if let Some((_, least, most)) = route.limits.iter().find(|limit| limit.0 == name) {
            object.insert("minimum".into(), (*least).into());
            if let Some(most) = most {
                object.insert("maximum".into(), (*most).into());
            }
        }
        parameters.push(json!({
            "name": name,
            "in": "query",
            "required": required.iter().any(|r| *r == name),
            "description": words,
            "schema": schema,
        }));
    }
    for (name, ..) in &route.limits {
        let known = parameters.iter().any(|p| p["name"] == *name);
        assert!(known, "{} has no parameter {name}", route.path);
    }
    parameters
}

/// The first sentence of a comment. The rest of it says why the code is as it
/// is, which a reader of the API did not ask.
fn brief(comment: &str) -> String {
    let paragraph = comment.split("\n\n").next().unwrap_or_default();
    let words = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut from = 0;
    while let Some(found) = words[from..].find(". ") {
        let end = from + found;
        let last = words[..end].rsplit([' ', '(']).next().unwrap_or_default();
        let next = words[end + 2..].chars().next();
        let ends = !matches!(last, "e.g" | "i.e" | "vs");
        if ends && next.is_some_and(|c| !c.is_lowercase()) {
            return words[..=end].to_string();
        }
        from = end + 2;
    }
    words
}

fn capital(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

/// Leave in a schema what tells a reader something.
fn tidy(schema: &mut Value, answer: bool) {
    let object = match schema {
        Value::Object(object) => object,
        Value::Array(items) => return items.iter_mut().for_each(|s| tidy(s, answer)),
        _ => return,
    };
    if let Some(Value::String(comment)) = object.get("description") {
        const OLD: &str = "DEPRECATED (0.9.0): ";
        let old = comment
            .find(OLD)
            .map(|at| capital(&comment[at + OLD.len()..]));
        let words = brief(old.as_deref().unwrap_or(comment));
        if old.is_some() {
            object.insert("deprecated".into(), true.into());
        }
        object.insert("description".into(), words.into());
    }
    // The width of a number in the program is not the reader's business; that a
    // count cannot be negative is said by its minimum.
    if object.get("format").and_then(Value::as_str) != Some("int64") {
        object.remove("format");
    }
    let most = object.get("maximum").and_then(Value::as_u64);
    if matches!(most, Some(0xff | 0xffff)) {
        object.remove("maximum");
    }
    if answer {
        object.remove("default");
    }
    for (name, below) in object.iter_mut() {
        match (name.as_str(), below) {
            // A field can have the name of a keyword, such as `default`.
            ("properties", Value::Object(fields)) => {
                fields.values_mut().for_each(|s| tidy(s, answer))
            }
            ("default" | "const" | "enum", _) => {}
            (_, below) => tidy(below, answer),
        }
    }
}

/// Rename what `$ref` points to, everywhere below `value`.
fn point(value: &mut Value, prefix: &str, to: &dyn Fn(&str) -> String) {
    match value {
        Value::Object(object) => {
            if let Some(Value::String(target)) = object.get_mut("$ref") {
                if let Some(name) = target.strip_prefix(prefix) {
                    *target = to(name);
                }
            }
            object.values_mut().for_each(|v| point(v, prefix, to));
        }
        Value::Array(items) => items.iter_mut().for_each(|v| point(v, prefix, to)),
        _ => {}
    }
}

/// Put the types of the request bodies beside those of the answers. A type
/// that is both is described once when it reads the same both ways; when it
/// does not (a field may be left out of a request that every answer has), the
/// request's form gets a name of its own. Returns those names.
fn add_requests(schemas: &mut Map<String, Value>, sent: Map<String, Value>) -> BTreeSet<String> {
    let mut own = BTreeSet::new();
    let named = |schema: &Value, own: &BTreeSet<String>| {
        let mut schema = schema.clone();
        point(&mut schema, REQUESTS, &|name| {
            let own = own.contains(name).then_some("Request");
            format!("{ANSWERS}{name}{}", own.unwrap_or_default())
        });
        schema
    };
    // One that differs makes those that hold it differ too.
    loop {
        let before = own.len();
        for (name, schema) in &sent {
            if schemas.get(name).is_some_and(|a| *a != named(schema, &own)) {
                own.insert(name.clone());
            }
        }
        if own.len() == before {
            break;
        }
    }
    for (name, schema) in &sent {
        let schema = named(schema, &own);
        if own.contains(name) {
            schemas.insert(format!("{name}Request"), schema);
        } else {
            schemas.entry(name.clone()).or_insert(schema);
        }
    }
    own
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use std::io::Write;

    const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/src/openapi-full.json");
    const REFRESH: &str = "LOCALSKY_WRITE_API_DESCRIPTION";

    /// The checked-in file is what the guide, the clients and the Home
    /// Assistant integration read, and what the server sends.
    #[test]
    fn the_checked_in_description_says_what_the_code_says() {
        let built = description();
        let checked_in: Value = serde_json::from_str(super::super::DESCRIPTION).unwrap_or_default();
        if built == checked_in {
            return;
        }
        let text = serde_json::to_string_pretty(&built).unwrap() + "\n";
        if std::env::var_os(REFRESH).is_some() {
            std::fs::write(FILE, text).unwrap();
            return;
        }
        let mut differs = Vec::new();
        compare(&checked_in, &built, String::new(), &mut differs);
        // For whoever has only this log: the script unpacks the file from it.
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        packed.write_all(text.as_bytes()).unwrap();
        let packed = base64::engine::general_purpose::STANDARD.encode(packed.finish().unwrap());
        for (n, line) in packed.as_bytes().chunks(160).enumerate() {
            println!("API-DESCRIPTION {n} {}", std::str::from_utf8(line).unwrap());
        }
        differs.truncate(20);
        panic!(
            "docs/src/openapi-full.json is not what the code says. It differs at:\n  {}\n\
             If the change of the API is meant, refresh the file: run this test with \
             {REFRESH}=1, or take it out of this log with \
             `python3 .github/scripts/build-doc-assets.py --api-from <log>`. Then run that \
             script without arguments, which rebuilds the guide's reference pages.",
            differs.join("\n  ")
        );
    }

    /// Where two documents differ, by address.
    fn compare(old: &Value, new: &Value, at: String, differs: &mut Vec<String>) {
        match (old, new) {
            (Value::Object(a), Value::Object(b)) => {
                for key in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
                    let (old, new) = (a.get(key), b.get(key));
                    let at = format!("{at}/{key}");
                    match (old, new) {
                        (Some(old), Some(new)) => compare(old, new, at, differs),
                        (Some(_), None) => differs.push(format!("{at}: only in the file")),
                        _ => differs.push(format!("{at}: only in the code")),
                    }
                }
            }
            _ if old == new => {}
            _ => differs.push(at),
        }
    }

    #[test]
    fn a_description_is_the_first_sentence_of_the_comment() {
        for (comment, words) in [
            ("One line.", "One line."),
            ("Two\nlines. And why.", "Two lines."),
            (
                "Depth, e.g. 0.5 in. Null when\nunknown.",
                "Depth, e.g. 0.5 in.",
            ),
            ("Said (see i.e. X). More", "Said (see i.e. X)."),
            ("No end\n\nAnother paragraph.", "No end"),
        ] {
            assert_eq!(brief(comment), words);
        }
    }

    /// A type that reads the same both ways keeps one name; one with a field a
    /// request may leave out does not, nor does what holds it.
    #[test]
    fn a_request_gets_a_name_of_its_own_only_when_it_differs() {
        #[derive(serde::Serialize, serde::Deserialize, JsonSchema)]
        struct Same {
            a: i64,
        }
        #[derive(serde::Serialize, serde::Deserialize, JsonSchema)]
        struct Differs {
            #[serde(default)]
            b: i64,
        }
        #[derive(serde::Serialize, serde::Deserialize, JsonSchema)]
        struct Holds {
            same: Same,
            differs: Differs,
        }
        let mut answers = settings(ANSWERS).for_serialize().into_generator();
        let mut requests = settings(REQUESTS).for_deserialize().into_generator();
        answers.subschema_for::<Holds>();
        requests.subschema_for::<Holds>();
        let mut schemas = answers.take_definitions(true);
        schemas.values_mut().for_each(|s| tidy(s, true));
        let own = add_requests(&mut schemas, requests.take_definitions(true));
        assert_eq!(own.iter().collect::<Vec<_>>(), ["Differs", "Holds"]);
        let fields = &schemas["HoldsRequest"]["properties"];
        assert_eq!(fields["same"]["$ref"], "#/components/schemas/Same");
        assert_eq!(
            fields["differs"]["$ref"],
            "#/components/schemas/DiffersRequest"
        );
        assert!(schemas["Differs"]["required"].is_array());
        assert!(schemas["DiffersRequest"]["required"].is_null());
    }
}
