//! docs/src/openapi-full.json against the program: every route it has, and
//! what it answers. The unit test beside src/api/describe/build.rs holds the
//! file against the types; this one holds it against a server that runs.
#![cfg(feature = "ssr")]

use std::collections::{BTreeMap, BTreeSet};
use std::process::{Child, Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Routes the description does not have yet. A new route belongs in
/// src/api/describe/routes.rs, not here.
const NOT_DESCRIBED: &[&str] = &[];

/// Described routes this test gets no good answer from, and why.
const NOT_CALLED: &[(&str, &str)] = &[
    ("get /radar/windgrid", "asks Open-Meteo"),
    ("get /radar/precip", "asks Open-Meteo"),
    ("get /radar/tropical", "asks the hurricane centers"),
    ("get /radar/frames/{provider}", "asks a radar service"),
    ("get /radar/tiles/{provider}/{tile}", "asks a radar service"),
    ("get /location/elevation", "asks Open-Meteo"),
    ("get /wizard/geocode", "asks an address service"),
    ("get /devices/discover", "searches the network"),
    ("get /wizard/discover", "searches the network"),
    ("post /wizard/probe_soil", "needs a gateway"),
    ("post /wizard/test_llm", "needs an AI service"),
    ("post /push/test", "needs a push service"),
    ("post /config/zones/apply", "needs weeks of readings"),
    ("post /irrigation/notification-stop", "needs a notification"),
];

/// Statuses the description lists and `a_server_answers_what_is_described`
/// does not ask for everywhere, because something outside has to go wrong for
/// them: 424 a controller that refuses LocalSky's password, 429 the limit of
/// another service or two tests at once, 501 a controller that cannot do it,
/// 502 a service that does not answer, 503 a server without a database, a
/// controller or a key. 403 depends on who asks, which is the other test.
/// Every other refusal in the description has to be seen.
const FROM_OUTSIDE: &[&str] = &["403", "424", "429", "501", "502", "503"];

const REVISION: &str = "X-LocalSky-Config-Revision";

static DOCUMENT: LazyLock<Value> = LazyLock::new(|| {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/src/openapi-full.json");
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
});

/// "get /info" and what the file says about it.
fn operations() -> impl Iterator<Item = (String, &'static Value)> {
    let paths = DOCUMENT["paths"].as_object().unwrap();
    paths.iter().flat_map(|(path, methods)| {
        let methods = methods.as_object().unwrap();
        methods
            .iter()
            .map(move |(method, op)| (format!("{method} {path}"), op))
    })
}

/// The routes below /api/v1 of the router the program serves. Every test asks
/// for them first: listing them sets the environment, and no other thread may
/// read that at the same time.
static ROUTES: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
    // On a thread of its own, as a test may ask from inside a runtime, and one
    // with as much room as the program's first.
    let thread = std::thread::Builder::new().stack_size(8 << 20);
    thread.spawn(routes).unwrap().join().expect("the router")
});

fn routes() -> BTreeSet<String> {
    let dir = fresh_dir("routes");
    for (name, value) in environment(&dir, 0) {
        std::env::set_var(name, value);
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let app = runtime.block_on(async {
        use localsky::boot;
        let logging = boot::logging::init();
        let storage = boot::storage::open().unwrap();
        let config = boot::config::load(&storage).await.unwrap();
        let stores = boot::stores::build(&storage, &config).await;
        let control = boot::control::start(&storage, &config, &stores).await;
        let sources = boot::sources::start(&storage, &config, &stores).await;
        let served = boot::api::build(&storage, &config, &stores, &control, &sources, logging);
        format!("{:?}", served.unwrap().app)
    });
    runtime.shutdown_background();
    let _ = std::fs::remove_dir_all(dir);
    listed(&app)
}

/// The routes out of the router's debug form, which is
/// `routes: {RouteId(5): MethodRouter(MethodRouter { get: Route, post: None, ..`
/// and then `paths: {RouteId(5): "/api/v1/info", ..`.
fn listed(router: &str) -> BTreeSet<String> {
    let main = router.split(", fallback_router:").next().unwrap();
    let (routes, paths) = main.split_once("node: Node { paths: {").expect("the paths");
    let numbered = |text: &str| -> BTreeMap<String, String> {
        text.split("RouteId(")
            .skip(1)
            .filter_map(|entry| entry.split_once("): "))
            .map(|(id, rest)| (id.to_string(), rest.to_string()))
            .collect()
    };
    let paths = numbered(paths);
    let mut all = BTreeSet::new();
    for (id, methods) in numbered(routes) {
        let path = paths[&id].split('"').nth(1).expect("a path");
        let Some(path) = path.strip_prefix("/api/v1") else {
            continue;
        };
        // OpenAPI has no sign for a part that keeps its slashes.
        let path = path.replace("{*", "{");
        for method in ["get", "post", "put", "patch", "delete"] {
            let has = methods.split_once(&format!("{method}: "));
            if has.is_some_and(|(_, form)| !form.starts_with("None")) {
                all.insert(format!("{method} {path}"));
            }
        }
    }
    all
}

#[test]
fn every_route_is_described() {
    assert!(ROUTES.contains("get /info"), "read {} routes", ROUTES.len());
    let described: BTreeSet<String> = operations().map(|(route, _)| route).collect();
    let gone: Vec<_> = described.difference(&ROUTES).collect();
    assert!(
        gone.is_empty(),
        "described, and not in the router: {gone:#?}"
    );
    let missing: BTreeSet<&str> = ROUTES.difference(&described).map(|r| r.as_str()).collect();
    let known: BTreeSet<&str> = NOT_DESCRIBED.iter().copied().collect();
    assert_eq!(missing, known, "the routes without a description");
}

fn fresh_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("localsky-api-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn environment(dir: &std::path::Path, port: u16) -> [(&'static str, String); 6] {
    let file = |name: &str| dir.join(name).to_string_lossy().into_owned();
    [
        ("CONFIG_PATH", file("localsky.toml")),
        ("HISTORY_DB_PATH", file("irrigation.db")),
        ("LOCALSKY_PHOTOS_DIR", file("photos")),
        ("LEPTOS_SITE_ROOT", file("site")),
        ("LEPTOS_SITE_ADDR", format!("127.0.0.1:{port}")),
        ("LEPTOS_OUTPUT_NAME", "localsky".into()),
    ]
}

/// The program with a configuration of its own; it ends with the test.
struct Server {
    process: Child,
    address: String,
    dir: std::path::PathBuf,
    client: reqwest::Client,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// In a place where LocalSky adds no weather service by itself, with nothing
/// that is not on this machine.
const YARD: &str = r#"
schema_version = 2

[deployment]
timezone = "Africa/Kampala"

[deployment.location]
lat = 0.35
lon = 32.58

[auth]
trusted_proxies = ["127.0.0.1/32"]

[[sources]]
id = "gauge"
kind = "http_webhook"
[sources.config]
path = "/gauge"
[[sources.config.fields]]
field = "AirTempF"
json_path = "temp"
[[sources.config.fields]]
zone_slug = "lawn"
json_path = "soil"

[[sources]]
id = "station"
kind = "ecowitt_local"
[sources.config]

[[controllers]]
id = "valves"
default = true
kind = "dry_run"
[controllers.config]

[zones.lawn]
display_name = "Lawn"
area_sqft = 1000.0
species = "st_augustine"
soil_texture = "sandy_loam"
sprinkler_type = "spray"
controller_id = "valves"
controller_station = "1"
"#;

/// What an answer has in the place of a password.
const REDACTED: &str = "***redacted***";

/// A configuration with the mark of a secret in a source nobody saved.
fn marked_secret() -> Value {
    let source = json!({
        "id": "new",
        "kind": "ecowitt_local",
        "config": { "shared_secret": REDACTED },
    });
    json!({ "sources": [source] })
}

impl Server {
    async fn start(name: &str, config: Option<&str>, demo: bool) -> Self {
        LazyLock::force(&ROUTES);
        let dir = fresh_dir(name);
        if let Some(config) = config {
            std::fs::write(dir.join("localsky.toml"), config).unwrap();
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|socket| socket.local_addr())
            .unwrap()
            .port();
        let process = Command::new(env!("CARGO_BIN_EXE_localsky"))
            .envs(environment(&dir, port))
            .env("LOCALSKY_DEMO", if demo { "1" } else { "0" })
            .env_remove("SUPERVISOR_TOKEN")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let server = Self {
            process,
            address: format!("http://127.0.0.1:{port}"),
            dir,
            client: reqwest::Client::new(),
        };
        let deadline = Instant::now() + Duration::from_secs(90);
        while server.send("get", "/info").send().await.is_err() {
            assert!(Instant::now() < deadline, "the {name} server did not start");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        server
    }

    fn send(&self, method: &str, path: &str) -> reqwest::RequestBuilder {
        let method = method.to_uppercase().parse().unwrap();
        self.client
            .request(method, format!("{}/api/v1{path}", self.address))
            .timeout(Duration::from_secs(60))
    }
}

/// Holds one answer against what the description says about its route.
/// Returns the body of a good answer, and nothing for a refusal.
async fn check(
    answer: reqwest::Response,
    route: &str,
    op: &Value,
    demo: bool,
    problems: &mut Vec<String>,
) -> Option<Vec<u8>> {
    let status = answer.status();
    let mut say = |what: String| problems.push(format!("{route} {status}: {what}"));
    let responses = &op["responses"];
    let mut response = &responses[status.as_str()];
    if response.is_null() {
        // What many routes have in common stands under `default`: 401 for who
        // has not signed in, and 403 for who wants to change the demo.
        let common =
            (status == 401 && op["x-localsky-access"] != "open") || (demo && status == 403);
        if !common {
            say("this status is not described".into());
            return None;
        }
        response = &responses["default"];
    }
    if let Some(target) = response["$ref"].as_str() {
        response = DOCUMENT.pointer(&target[1..]).unwrap();
    }
    for header in response["headers"].as_object().into_iter().flatten() {
        if !answer.headers().contains_key(header.0) {
            say(format!("the header {} is missing", header.0));
        }
    }
    let kind = answer.headers().get("content-type");
    let kind = kind.map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string());
    let mut wrong = Vec::new();
    let mut body = Vec::new();
    match (kind, response["content"].as_object()) {
        (None, None) => {}
        (None, Some(_)) => wrong.push("no content, and the description has some".into()),
        (Some(kind), content) => match content.and_then(|c| c.get(&kind)) {
            None => wrong.push(format!("{kind} is not described")),
            Some(_) if kind == "text/event-stream" => {
                let events = response["x-localsky-events"].as_object().unwrap();
                check_events(answer, events, &mut wrong).await;
            }
            Some(content) => {
                body = answer.bytes().await.expect("the body").to_vec();
                if kind == "application/json" {
                    let value = serde_json::from_slice(&body).expect("JSON");
                    conforms(&value, &content["schema"], "", &mut wrong);
                }
            }
        },
    }
    wrong.into_iter().for_each(say);
    status.is_success().then_some(body)
}

/// The first event of each name, for as long as new ones come quickly.
async fn check_events(
    mut answer: reqwest::Response,
    events: &serde_json::Map<String, Value>,
    wrong: &mut Vec<String>,
) {
    let mut text = String::new();
    let mut seen = BTreeSet::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while seen.len() < events.len() && Instant::now() < deadline {
        let left = deadline - Instant::now();
        let Ok(Ok(Some(more))) = tokio::time::timeout(left, answer.chunk()).await else {
            break;
        };
        text.push_str(&String::from_utf8_lossy(&more));
        while let Some((event, rest)) = text.split_once("\n\n") {
            let field = |name: &str| {
                let lines = event.lines().filter_map(|l| l.strip_prefix(name));
                lines.map(|l| l.trim_start()).collect::<Vec<_>>().join("\n")
            };
            let (name, data) = (field("event:"), field("data:"));
            let name = if name.is_empty() {
                "message".into()
            } else {
                name
            };
            if !data.is_empty() && seen.insert(name.clone()) {
                match (events.get(&name), serde_json::from_str(&data)) {
                    (Some(schema), Ok(data)) => conforms(&data, schema, &name, wrong),
                    (None, _) => wrong.push(format!("the event {name} is not described")),
                    (_, Err(e)) => wrong.push(format!("{name}: {e}")),
                }
            }
            text = rest.to_string();
        }
    }
    if seen.is_empty() {
        wrong.push("no event came".into());
    }
}

/// JSON Schema as far as the description uses it. A field the schema does not
/// name is a problem too: the reference pages would not show it.
fn conforms(value: &Value, schema: &Value, at: &str, wrong: &mut Vec<String>) {
    fits(value, schema, at, wrong);
    let mut names = BTreeSet::new();
    let closed = closed(schema, &mut names) && !names.is_empty();
    if let (Value::Object(fields), true) = (value, closed) {
        let others = fields.keys().filter(|name| !names.contains(name.as_str()));
        wrong.extend(others.map(|name| format!("{at}.{name} is not described")));
    }
}

/// The fields a schema names, those of the forms it is put together from
/// among them. False when it allows others.
fn closed<'a>(schema: &'a Value, names: &mut BTreeSet<&'a str>) -> bool {
    let mut closed = true;
    if let Some(target) = schema["$ref"].as_str() {
        closed = self::closed(DOCUMENT.pointer(&target[1..]).expect(target), names);
    }
    if let Some(fields) = schema["properties"].as_object() {
        names.extend(fields.keys().map(String::as_str));
    }
    for forms in ["allOf", "anyOf", "oneOf"] {
        for form in schema[forms].as_array().into_iter().flatten() {
            closed &= self::closed(form, names);
        }
    }
    closed
        && matches!(
            schema["additionalProperties"],
            Value::Null | Value::Bool(false)
        )
}

fn fits(value: &Value, schema: &Value, at: &str, wrong: &mut Vec<String>) {
    let Some(schema) = schema.as_object() else {
        return;
    };
    if let Some(target) = schema.get("$ref").and_then(Value::as_str) {
        let target = DOCUMENT.pointer(&target[1..]).expect(target);
        fits(value, target, at, wrong);
    }
    let kind = match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_f64() => "number",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    let is = |t: &Value| t == kind || (t == "number" && kind == "integer");
    let typed = match schema.get("type") {
        Some(Value::Array(kinds)) => kinds.iter().any(is),
        Some(one) => is(one),
        None => true,
    };
    if !typed {
        return wrong.push(format!("{at} is {kind}, not {}", schema["type"]));
    }
    if schema
        .get("enum")
        .and_then(Value::as_array)
        .is_some_and(|all| !all.contains(value))
        || schema.get("const").is_some_and(|only| only != value)
    {
        wrong.push(format!("{at} is {value}, which is not described"));
    }
    if let Some(n) = value.as_f64() {
        let limit = |name: &str| schema.get(name).and_then(Value::as_f64);
        if limit("minimum").is_some_and(|least| n < least)
            || limit("maximum").is_some_and(|most| n > most)
        {
            wrong.push(format!("{at} is {n}, outside its limits"));
        }
    }
    for all in schema
        .get("allOf")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        fits(value, all, at, wrong);
    }
    for cases in ["anyOf", "oneOf"] {
        let Some(cases) = schema.get(cases).and_then(Value::as_array) else {
            continue;
        };
        let tried = cases.iter().map(|case| {
            let mut wrong = Vec::new();
            fits(value, case, at, &mut wrong);
            wrong
        });
        // The form that is wrong in the fewest places is the one it means to be.
        wrong.extend(tried.min_by_key(Vec::len).unwrap_or_default());
    }
    if let Value::Array(items) = value {
        let places = schema.get("prefixItems").and_then(Value::as_array);
        for (n, item) in items.iter().enumerate() {
            let place = places
                .and_then(|p| p.get(n))
                .or_else(|| schema.get("items"));
            if let Some(place) = place {
                conforms(item, place, &format!("{at}[{n}]"), wrong);
            }
        }
    }
    let Value::Object(fields) = value else {
        return;
    };
    for name in schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !fields.contains_key(name.as_str().unwrap()) {
            wrong.push(format!("{at}.{} is missing", name.as_str().unwrap()));
        }
    }
    let named = schema.get("properties").and_then(Value::as_object);
    let others = schema.get("additionalProperties");
    for (name, field) in fields {
        let at = format!("{at}.{name}");
        match (named.and_then(|n| n.get(name)), others) {
            (Some(schema), _) | (None, Some(schema @ Value::Object(_))) => {
                conforms(field, schema, &at, wrong)
            }
            _ => {}
        }
    }
}

#[test]
fn a_wrong_answer_does_not_conform() {
    let schema = json!({
        "type": "object",
        "required": ["a"],
        "properties": {
            "a": { "type": ["integer", "null"] },
            "b": { "anyOf": [{ "type": "string", "enum": ["x"] }, { "type": "null" }] },
            "n": { "type": "integer", "minimum": 0, "maximum": 100 },
        },
    });
    let problems = |value: Value| {
        let mut wrong = Vec::new();
        conforms(&value, &schema, "", &mut wrong);
        wrong
    };
    assert!(problems(json!({ "a": null, "b": "x" })).is_empty());
    assert_eq!(problems(json!({ "b": null })), [".a is missing"]);
    assert_eq!(problems(json!({ "a": 1.5 })).len(), 1);
    assert_eq!(problems(json!({ "a": 1, "b": "y" })).len(), 1);
    assert_eq!(problems(json!({ "a": 1, "c": 1 })), [".c is not described"]);
    assert!(problems(json!({ "a": 1, "n": 100 })).is_empty());
    assert_eq!(problems(json!({ "a": 1, "n": 101 })).len(), 1);
}

enum Body {
    Nothing,
    Json(Value),
    Raw(&'static str, Vec<u8>),
}

/// A form with one file, as a browser sends it.
fn file(field: &str, name: &str, kind: &str, bytes: &[u8]) -> Body {
    let head = format!(
        "--edge\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\n\
         Content-Type: {kind}\r\n\r\n"
    );
    let body = [head.as_bytes(), bytes, b"\r\n--edge--\r\n"].concat();
    Body::Raw("multipart/form-data; boundary=edge", body)
}

/// A yard that may be changed and the demo, which has a forecast and refuses
/// changes. Both are asked everything and held against the description.
struct Asked {
    yard: Server,
    demo: Server,
    token: Option<String>,
    /// What the requests are made from, for the addresses that compare it.
    revision: Option<String>,
    operations: BTreeMap<String, &'static Value>,
    problems: Vec<String>,
    good: BTreeSet<String>,
    /// "404 get /forecast/window" and so on, of the yard and the demo.
    refusals: BTreeSet<String>,
}

impl Asked {
    /// One answer, held against the description: its status, and its body when
    /// it is a good one.
    async fn one(
        &mut self,
        demo: bool,
        route: &str,
        path: &str,
        body: &Body,
    ) -> (u16, Option<Vec<u8>>) {
        let op = self.operations.get(route);
        let op = *op.unwrap_or_else(|| panic!("{route} is not described"));
        let server = if demo { &self.demo } else { &self.yard };
        let mut request = server.send(route.split(' ').next().unwrap(), path);
        // The account is the yard's.
        if let Some(token) = self.token.as_ref().filter(|_| !demo) {
            request = request.bearer_auth(token);
        }
        if let Some(revision) = &self.revision {
            request = request.header(REVISION, revision);
        }
        request = match body {
            Body::Nothing => request,
            Body::Json(value) => request.json(value),
            Body::Raw(kind, bytes) => request.header("content-type", *kind).body(bytes.clone()),
        };
        let answer = request.send().await;
        let answer = answer.unwrap_or_else(|e| panic!("{route}: {e}"));
        let status = answer.status().as_u16();
        let good = check(answer, route, op, demo, &mut self.problems).await;
        if good.is_none() {
            self.refusals.insert(format!("{status} {route}"));
        }
        (status, good)
    }

    /// The good answer of the yard, else of the demo.
    async fn bytes(&mut self, route: &str, path: &str, body: Body) -> Vec<u8> {
        let (_, yard) = self.one(false, route, path, &body).await;
        let (_, demo) = self.one(true, route, path, &body).await;
        let good = yard.or(demo);
        if good.is_some() {
            self.good.insert(route.to_string());
        }
        good.unwrap_or_default()
    }

    async fn ask(&mut self, route: &str, path: &str, body: Body) -> Value {
        let bytes = self.bytes(route, path, body).await;
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    /// Where the address needs nothing but the body.
    async fn json(&mut self, route: &str, body: Value) -> Value {
        let path = route.split_once(' ').unwrap().1;
        self.ask(route, path, Body::Json(body)).await
    }

    async fn plain(&mut self, route: &str) -> Value {
        let path = route.split_once(' ').unwrap().1;
        self.ask(route, path, Body::Nothing).await
    }

    /// The yard says no, with this status.
    async fn refused(&mut self, status: u16, route: &str, path: &str, body: Body) {
        let (answer, _) = self.one(false, route, path, &body).await;
        if answer != status {
            self.problems
                .push(format!("{route}, asked for {path}: {answer}, not {status}"));
        }
    }

    /// Where the address needs nothing but the body.
    async fn refuses(&mut self, status: u16, route: &str, body: Value) {
        let path = route.split_once(' ').unwrap().1;
        self.refused(status, route, path, Body::Json(body)).await;
    }

    /// The yard says no to what was made from settings that are not there any more.
    async fn refuses_old_copy(&mut self, route: &str, body: Body) {
        let path = route.split_once(' ').unwrap().1;
        self.revision = Some("older".into());
        self.refused(409, route, path, body).await;
        self.revision = None;
    }

    /// A body without anything, sent to every route whose body needs something.
    async fn empty_bodies(&mut self) {
        for (route, op) in operations() {
            let mut schema = &op["requestBody"]["content"]["application/json"]["schema"];
            if let Some(target) = schema["$ref"].as_str() {
                schema = DOCUMENT.pointer(&target[1..]).unwrap();
            }
            if schema["required"].is_null() {
                continue;
            }
            let path = route.split_once(' ').unwrap().1;
            let answer = self.one(false, &route, path, &Body::Json(json!({}))).await;
            if answer.1.is_some() {
                self.problems.push(format!("{route} takes an empty body"));
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_answers_what_is_described() {
    let mut asked = Asked {
        yard: Server::start("yard", Some(YARD), false).await,
        demo: Server::start("demo", None, true).await,
        token: None,
        revision: None,
        operations: operations().collect(),
        problems: Vec::new(),
        good: BTreeSet::new(),
        refusals: BTreeSet::new(),
    };
    let skipped: BTreeSet<&str> = NOT_CALLED.iter().map(|(route, _)| *route).collect();
    asked.weather().await;
    asked.watering().await;
    let reads: Vec<String> = asked
        .operations
        .iter()
        .filter(|(route, op)| {
            let parameters = op["parameters"].as_array().into_iter().flatten();
            let plain = parameters.filter(|p| p["required"] == true).count() == 0;
            plain && route.starts_with("get ") && !skipped.contains(route.as_str())
        })
        .map(|(route, _)| route.clone())
        .collect();
    for route in &reads {
        asked.plain(route).await;
    }
    asked.empty_bodies().await;
    asked.settings().await;
    asked.setup().await;
    for (route, op) in &asked.operations {
        for status in op["responses"].as_object().unwrap().keys() {
            let refusal = status.starts_with(['4', '5']);
            if refusal
                && !FROM_OUTSIDE.contains(&status.as_str())
                && !asked.refusals.contains(&format!("{status} {route}"))
            {
                let problem = format!("{route} {status}: described, and nothing here got it");
                asked.problems.push(problem);
            }
        }
    }
    assert!(asked.problems.is_empty(), "{:#?}", asked.problems);
    let routes = asked.operations.keys().map(String::as_str);
    let silent: BTreeSet<&str> = routes.filter(|r| !asked.good.contains(*r)).collect();
    assert_eq!(silent, skipped, "the routes that never gave a good answer");
}

impl Asked {
    async fn weather(&mut self) {
        self.ask(
            "post /ingest/webhook/{id}",
            "/ingest/webhook/gauge",
            Body::Json(json!({ "temp": 88.5, "soil": 31.0 })),
        )
        .await;
        let form = "PASSKEY=none&tempf=88.5&humidity=60&soilmoisture1=31".into();
        self.ask(
            "post /ingest/ecowitt",
            "/ingest/ecowitt",
            Body::Raw("application/x-www-form-urlencoded", form),
        )
        .await;
        let now = chrono::Utc::now().timestamp();
        let day = format!("from={now}&to={}", now + 86_400);
        for (route, path) in [
            ("get /health", "/health?strict=1".to_string()),
            ("get /forecast/window", format!("/forecast/window?{day}")),
            ("get /forecast/archive", format!("/forecast/archive?{day}")),
            (
                "get /weather/readings",
                "/weather/readings?source=gauge".into(),
            ),
            (
                "get /location/timezone",
                "/location/timezone?lat=48.9&lon=2.4".into(),
            ),
        ] {
            self.ask(route, &path, Body::Nothing).await;
        }
        for (status, id) in [(404, "nobody"), (422, "gauge")] {
            let path = format!("/ingest/webhook/{id}");
            let nothing = Body::Json(json!({}));
            self.refused(status, "post /ingest/webhook/{id}", &path, nothing)
                .await;
        }
        for (status, route, path) in [
            (400, "get /forecast/window", "/forecast/window?from=1&to=0"),
            (
                404,
                "get /forecast/window",
                "/forecast/window?from=0&to=0&track=nobody",
            ),
            (400, "get /radar/windgrid", "/radar/windgrid?bbox=1"),
            (400, "get /radar/precip", "/radar/precip?bbox=1"),
            (404, "get /radar/frames/{provider}", "/radar/frames/nobody"),
            (
                404,
                "get /radar/tiles/{provider}/{tile}",
                "/radar/tiles/nobody/x",
            ),
        ] {
            self.refused(status, route, path, Body::Nothing).await;
        }
        // These two refuse a number outside the limits they name: the limit
        // itself is taken, the next number is not.
        for path in ["/forecast/window", "/forecast/archive"] {
            let route = format!("get {path}");
            let op: &'static Value = self.operations[&route];
            let parameters = &op["parameters"];
            for parameter in parameters.as_array().unwrap() {
                let name = parameter["name"].as_str().unwrap();
                for (limit, step) in [("minimum", -1), ("maximum", 1)] {
                    let Some(limit) = parameter["schema"][limit].as_i64() else {
                        continue;
                    };
                    let with = |value: i64| {
                        let mut query = BTreeMap::from([("from", 0), ("to", 0)]);
                        query.insert(name, value);
                        let query = query.iter().map(|(name, value)| format!("{name}={value}"));
                        format!("{path}?{}", query.collect::<Vec<_>>().join("&"))
                    };
                    self.ask(&route, &with(limit), Body::Nothing).await;
                    self.refused(400, &route, &with(limit + step), Body::Nothing)
                        .await;
                }
            }
        }
    }

    async fn watering(&mut self) {
        // The yard has no zones before its first look at the controller.
        for _ in 0..150 {
            let state = self.yard.send("get", "/irrigation/snapshot").send();
            let state: Value = state.await.unwrap().json().await.unwrap();
            if state["zones"][0].is_object() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let action = "post /irrigation/action";
        self.json(
            action,
            json!({ "kind": "run", "zone": "lawn", "seconds": 60 }),
        )
        .await;
        self.refuses(409, "post /system/restart", json!({ "force": false }))
            .await;
        for what in [
            json!({ "kind": "stop", "zone": "lawn" }),
            json!({ "kind": "stop_all" }),
            json!({ "kind": "set_pause_until", "epoch": 4_000_000_000_i64 }),
            json!({ "kind": "clear_pause_until" }),
            json!({ "kind": "toggle", "key": "irrigation_pause", "on": false }),
            json!({ "kind": "toggle", "key": "irrigation_dry_run", "on": false }),
        ] {
            self.json(action, what).await;
        }
        // Every value the description names is taken, and the others are not.
        for mode in ["run", "skip", "none"] {
            self.json(
                action,
                json!({ "kind": "set_override_tomorrow", "mode": mode }),
            )
            .await;
        }
        for mode in ["run", "skip", "auto"] {
            self.json(
                action,
                json!({ "kind": "set_global_override", "mode": mode }),
            )
            .await;
            self.json(
                action,
                json!({ "kind": "set_zone_override", "zone": "lawn", "mode": mode }),
            )
            .await;
        }
        for (key, least, most) in [
            ("max_wind_mph", 0.0, 50.0),
            ("min_temp_f", 20.0, 70.0),
            ("rain_skip_in", 0.0, 10.0),
        ] {
            let set = |value: f64| json!({ "kind": "set_threshold", "key": key, "value": value });
            self.refuses(400, action, set(least - 0.1)).await;
            self.refuses(400, action, set(most + 0.1)).await;
            self.json(action, set((least + most) / 2.0)).await;
        }
        for wrong in [
            json!({ "kind": "set_override_tomorrow", "mode": "auto" }),
            json!({ "kind": "set_global_override", "mode": "none" }),
            json!({ "kind": "set_zone_override", "zone": "lawn", "mode": "none" }),
            json!({ "kind": "toggle", "key": "nothing", "on": true }),
            json!({ "kind": "set_threshold", "key": "nothing", "value": 1.0 }),
        ] {
            self.refuses(400, action, wrong).await;
        }
        self.refuses(422, action, json!({ "kind": "dance" })).await;
        let zones = json!([{ "zone": "lawn", "seconds": 60 }]);
        let run = json!({ "request_id": "one", "zones": zones });
        let mut started = Value::Null;
        // It can start once LocalSky has seen that the valve of before is shut.
        for _ in 0..150 {
            started = self.json("post /irrigation/quick-run", run.clone()).await;
            if started["id"].is_string() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        self.plain("get /irrigation/quick-run").await;
        let which = json!({ "id": started["id"] });
        self.json("post /irrigation/quick-run/stop", which).await;
        for (status, id, zone, seconds) in [(409, "one", "lawn", 61), (422, "two", "nobody", 60)] {
            let zones = json!([{ "zone": zone, "seconds": seconds }]);
            let run = json!({ "request_id": id, "zones": zones });
            self.refuses(status, "post /irrigation/quick-run", run)
                .await;
        }
        let other = json!({ "id": "nobody" });
        self.refuses(409, "post /irrigation/quick-run/stop", other)
            .await;
        let over = json!({ "zone": "lawn", "run_id": "nobody" });
        self.refuses(409, "post /irrigation/notification-stop", over)
            .await;
        self.json("post /irrigation/simulate", json!({ "temp_now_f": 30.0 }))
            .await;
        let warm = json!({ "temp_now_f": "warm" });
        self.refuses(422, "post /irrigation/simulate", warm).await;
        let setting = json!({ "zone_slug": "lawn", "field": "soil_texture", "kind": "permanent" });
        self.json("post /irrigation/tuning/dismiss", setting.clone())
            .await;
        self.json("post /irrigation/tuning/undismiss", setting)
            .await;
        self.json(
            "post /irrigation/soil-invite/dismiss",
            json!({ "kind": "snooze" }),
        )
        .await;
        self.bytes(
            "get /irrigation/export",
            "/irrigation/export?format=csv",
            Body::Nothing,
        )
        .await;
        let picture = file("file", "lawn.png", "image/png", b"not looked at");
        self.ask("post /zones/photo", "/zones/photo", picture).await;
        let large = vec![0; 10 * 1024 * 1024 + 1];
        for (status, picture) in [
            (400, file("other", "lawn.png", "image/png", b"")),
            (413, file("file", "lawn.png", "image/png", &large)),
            (415, file("file", "lawn.txt", "text/plain", b"")),
        ] {
            self.refused(status, "post /zones/photo", "/zones/photo", picture)
                .await;
        }
    }

    async fn settings(&mut self) {
        let config = self.plain("get /config").await;
        self.json("post /config/preview", json!({ "candidate": config }))
            .await;
        self.refuses(400, "put /config", marked_secret()).await;
        self.refuses(422, "put /config", json!({ "zones": 7 }))
            .await;
        let unknown = json!({
            "zone_slug": "nobody",
            "recommendation_id": "one",
            "field": "area_sqft",
        });
        self.refuses(409, "post /config/zones/apply", unknown).await;
        let mut without = config.clone();
        without["sources"].as_array_mut().unwrap().remove(1);
        self.refuses_old_copy("put /config", Body::Json(without.clone()))
            .await;
        let now = self.yard.send("get", "/config").send().await.unwrap();
        let now = now.headers()[REVISION].to_str().unwrap().to_string();
        self.revision = Some(now);
        let saved = self.json("put /config", without).await;
        assert!(saved["config"].is_object(), "{saved}");
        self.revision = None;
        self.json(
            "post /config/put_back",
            json!({ "kind": "source", "id": "station" }),
        )
        .await;
        let nobody = json!({ "kind": "zone", "id": "nobody" });
        self.refuses(404, "post /config/put_back", nobody).await;
        let text = self
            .bytes("get /config/raw", "/config/raw", Body::Nothing)
            .await;
        self.refuses_old_copy("put /config/raw", Body::Raw("text/plain", text.clone()))
            .await;
        self.ask(
            "put /config/raw",
            "/config/raw",
            Body::Raw("text/plain", text),
        )
        .await;
        let secret = format!(
            "{YARD}\n[[sources]]\nid = \"new\"\nkind = \"ecowitt_local\"\n\
             [sources.config]\nshared_secret = \"{REDACTED}\"\n"
        );
        for (status, text) in [(400, secret), (422, "=".into())] {
            let text = Body::Raw("text/plain", text.into_bytes());
            self.refused(status, "put /config/raw", "/config/raw", text)
                .await;
        }
        let kept = self.plain("get /config/snapshots").await;
        let last = json!({ "ts": kept["snapshots"][0]["ts"] });
        self.refuses_old_copy("post /config/rollback", Body::Json(last.clone()))
            .await;
        self.json("post /config/rollback", last).await;
        let rollback = "post /config/rollback";
        self.refused(400, rollback, "/config/rollback", Body::Nothing)
            .await;
        self.refuses(404, rollback, json!({ "ts": 1 })).await;
        let probe = json!({ "probe_id": "source:station:soilmoisture1", "also_gateway": false });
        self.json("post /sensors/soil/remove", probe).await;

        let ntfy = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200))
            .mount(&ntfy)
            .await;
        let service = json!({ "base_url": ntfy.uri(), "topic": "lawn" });
        let test = json!({ "channel": "ntfy", "ntfy": service });
        self.json("post /notifications/test", test).await;
        // Nothing listens at port 1.
        for (status, address) in [(400, "nowhere"), (502, "http://127.0.0.1:1")] {
            let service = json!({ "base_url": address, "topic": "lawn" });
            let test = json!({ "channel": "ntfy", "ntfy": service });
            self.refuses(status, "post /notifications/test", test).await;
        }

        let mut browser = json!({
            "endpoint": "https://push.example.invalid/one",
            "keys": { "p256dh": "one", "auth": "two" },
        });
        self.json("post /push/subscribe", browser.clone()).await;
        let choices = self
            .json("post /push/preferences/read", browser.clone())
            .await;
        browser["preferences"] = choices["preferences"].clone();
        self.json("post /push/preferences", browser.clone()).await;
        self.json("post /push/unsubscribe", browser.clone()).await;
        for route in ["preferences/read", "preferences", "test"] {
            self.refuses(404, &format!("post /push/{route}"), browser.clone())
                .await;
        }
    }

    async fn setup(&mut self) {
        let draft = self.plain("get /wizard/draft").await;
        self.json("put /wizard/draft", draft.clone()).await;
        self.plain("get /wizard/draft").await;
        // Nobody has accepted the license in it.
        self.refused(422, "post /wizard/apply", "/wizard/apply", Body::Nothing)
            .await;
        let mut old = draft;
        old["last_updated_epoch"] = 1.into();
        self.refuses(409, "put /wizard/draft", old).await;
        let secret = json!({ "config": marked_secret() });
        self.refuses(400, "put /wizard/draft", secret).await;
        self.plain("delete /wizard/draft").await;
        self.refused(404, "post /wizard/apply", "/wizard/apply", Body::Nothing)
            .await;
        self.plain("post /wizard/seed_current").await;
        self.refuses_old_copy("post /wizard/apply", Body::Nothing)
            .await;
        self.plain("post /wizard/apply").await;
        let source = json!({ "id": "new", "kind": "ecowitt_local", "config": {} });
        self.json("post /wizard/test_source", json!({ "source": source }))
            .await;
        let valves = json!({ "id": "new", "kind": "dry_run", "config": {} });
        for route in ["post /wizard/test_controller", "post /wizard/scan_zones"] {
            self.json(route, json!({ "controller": valves })).await;
            for (status, password) in [(400, REDACTED), (502, "none")] {
                let config = json!({ "host": "127.0.0.1", "port": 1, "password_md5": password });
                let board =
                    json!({ "id": "new", "kind": "opensprinkler_direct", "config": config });
                self.refuses(status, route, json!({ "controller": board }))
                    .await;
            }
        }
        for (status, key) in [(400, REDACTED), (502, "none")] {
            let config =
                json!({ "base_url": "http://127.0.0.1:1", "model": "any", "api_key": key });
            let service = json!({ "provider": "openai_compat", "config": config });
            self.refuses(status, "post /wizard/test_llm", json!({ "llm": service }))
                .await;
        }

        let owner = json!({ "username": "owner", "password": "a long enough password" });
        let short = json!({ "username": "owner", "password": "short" });
        self.refuses(422, "post /auth/setup", short.clone()).await;
        self.json("post /auth/setup", owner.clone()).await;
        self.refuses(409, "post /auth/setup", owner.clone()).await;
        self.json("post /auth/login", owner.clone()).await;
        self.refuses(401, "post /auth/login", short).await;
        // Making a token needs the session that signing in opens.
        let signed_in = self.yard.send("post", "/auth/login").json(&owner);
        let signed_in = signed_in.send().await.unwrap();
        let cookie = signed_in.headers()["set-cookie"].to_str().unwrap();
        let session = cookie.split(';').next().unwrap();
        let made = self.yard.send("post", "/auth/tokens");
        let made = made
            .header("cookie", session)
            .json(&json!({ "name": "one" }));
        let made: Value = made.send().await.unwrap().json().await.unwrap();
        self.token = Some(made["token"].as_str().expect("a token").into());
        self.json("post /auth/tokens", json!({ "name": "two" }))
            .await;
        self.refuses(400, "post /auth/tokens", json!({})).await;
        self.refuses(422, "post /auth/tokens", json!({ "name": "" }))
            .await;
        self.plain("get /auth/session").await;
        self.plain("get /auth/status").await;
        let tokens = self.plain("get /auth/tokens").await;
        let mut tokens = tokens["tokens"].as_array().unwrap().iter();
        let second = tokens.find(|t| t["name"] == "two").unwrap();
        let path = format!("/auth/tokens/{}", second["id"]);
        self.ask("delete /auth/tokens/{id}", &path, Body::Nothing)
            .await;
        let nobody = "/auth/tokens/999999";
        self.refused(404, "delete /auth/tokens/{id}", nobody, Body::Nothing)
            .await;
        self.plain("post /auth/logout").await;

        let last = ("get /backup/last", "/backup/last");
        self.refused(404, last.0, last.1, Body::Nothing).await;
        let folder = self.yard.dir.join("backups");
        std::fs::create_dir_all(&folder).unwrap();
        let name = "localsky-auto-backup-20251226-010000.tar.gz";
        std::fs::write(folder.join(name), "a backup").unwrap();
        self.bytes(last.0, last.1, Body::Nothing).await;

        let backup = self.bytes("get /backup", "/backup", Body::Nothing).await;
        let backup = || file("bundle", "backup.tar.gz", "application/gzip", &backup);
        self.refuses_old_copy("post /backup/restore", backup())
            .await;
        self.ask("post /backup/restore", "/backup/restore", backup())
            .await;
        for (status, field) in [(400, "other"), (422, "config")] {
            let wrong = file(field, "localsky.toml", "text/plain", b"=");
            self.refused(status, "post /backup/restore", "/backup/restore", wrong)
                .await;
        }
        // Ten attempts in a minute, for both together.
        for _ in 0..10 {
            self.one(
                false,
                "post /auth/login",
                "/auth/login",
                &Body::Json(json!({})),
            )
            .await;
        }
        for route in ["post /auth/login", "post /auth/setup"] {
            self.refuses(429, route, json!({})).await;
        }
        std::fs::remove_file(self.yard.dir.join("localsky.toml")).unwrap();
        let seed = "post /wizard/seed_current";
        self.refused(409, seed, "/wizard/seed_current", Body::Nothing)
            .await;
        self.refuses(422, "post /system/restart", json!({ "force": "maybe" }))
            .await;
        self.json("post /system/restart", json!({ "force": true }))
            .await;
    }
}

/// Who gets an answer: an outsider is somebody whose address the trusted proxy
/// names, and at the locked server everybody who has not signed in.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_refuses_who_is_described_as_refused() {
    let locked = YARD.replace("[auth]", "[auth]\nmode = \"required\"");
    let locked = Server::start("locked", Some(&locked), false).await;
    let owner = json!({ "username": "owner", "password": "a long enough password" });
    let made = locked
        .send("post", "/auth/setup")
        .json(&owner)
        .send()
        .await
        .unwrap();
    assert!(made.status().is_success(), "{}", made.status());
    let yard = Server::start("access", Some(YARD), false).await;
    let skipped: BTreeSet<&str> = NOT_CALLED.iter().map(|(route, _)| *route).collect();
    let mut problems = Vec::new();
    for (route, op) in operations() {
        let (method, path) = route.split_once(' ').unwrap();
        let access = op["x-localsky-access"].as_str().unwrap();
        // A name nobody has, and no body: who may ask is settled before that.
        let path = path.replace(['{', '}'], "");
        let outsider = |server: &Server| {
            server
                .send(method, &path)
                .header("X-Forwarded-For", "203.0.113.9")
        };
        let refused = outsider(&locked).send().await.unwrap().status() == 401;
        if refused != (access != "open") {
            problems.push(format!(
                "{route} is {access}; sign-in required, refused: {refused}"
            ));
        }
        if !op["responses"]["403"].is_null() {
            let status = outsider(&yard).send().await.unwrap().status();
            if status != 403 {
                problems.push(format!(
                    "{route} answers an outsider with {status}, not 403"
                ));
            }
        }
        let always = ["trusted", "account"].contains(&access);
        if skipped.contains(route.as_str()) && !always {
            continue;
        }
        let refused = outsider(&yard).send().await.unwrap().status() == 401;
        if refused != always {
            problems.push(format!(
                "{route} is {access}; sign-in off, refused: {refused}"
            ));
        }
        // This machine may do everything else.
        if access == "account" {
            let answer = yard.send(method, &path).send().await.unwrap();
            if answer.status() != 401 {
                problems.push(format!("{route} is {access}, and this machine may too"));
            }
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}
