// The animated radar's frame lists and tiles, kept on this server so every
// device of the install shares one fetch.
//
//   GET /api/v1/radar/frames/{provider}      the provider's frame list, with
//                                            `host` pointing at the tiles here
//   GET /api/v1/radar/tiles/{provider}/v2/radar/{frame}/{size}/{z}/{x}/{y}/2/1_1.png
//   GET /api/v1/radar/tiles                  is it on, and how much is kept
//
// This is not a proxy. A browser chooses among pictures the server already
// knows of; it never supplies an address or a part of one. The provider must
// be an animated one of the catalog, the frame must be in a list the server
// itself read within the last three hours, the numbers must be in range, and
// the request that goes out is built from those checked parts and a host
// name written in the catalog. Everything else is a 404 and costs nothing.
//
// The providers' terms allow and recommend keeping their tiles, and forbid
// serving them on as a service. So: only what someone's map asked for, only
// for this install's own readers (the same sign-in rule as the other radar
// routes; with sign-in off, the network rule of the privileged ones, see
// src/auth/middleware.rs), and not at all on the public demo.
//
// What the providers do (measured 2026-12-24):
//   - RainViewer names each frame with a hash and lets it be kept two days.
//   - LibreWXR names a frame with its time, and a forecast frame keeps that
//     name when it becomes an observed one: same address, other picture. It
//     sends `max-age=300` for the forecast and for the newest observed frame
//     and `max-age=7200` for the older ones.
// So a picture is final only when its frame is observed and the provider
// lets it be kept for an hour or more. The newest observed frame is never
// final, whatever its headers say: it is the one a provider still redraws.
// Any other picture is fetched again when its time is up, and a forecast
// picture is dropped when its frame is observed.
//
// One source, the Bureau of Meteorology, publishes no map tiles but a
// picture per radar, over FTP. The same machinery fetches and keeps those
// pictures: each is a "tile" of its frame under a key no request can name.
// The tiles are drawn from them for each request (bom.rs) and not kept. It
// is offered where one of its radars covers the home.

mod bom;
#[cfg(test)]
mod fake_ftp;
mod ftp;
mod store;

use std::collections::{HashMap, VecDeque};
use std::path::Path as FsPath;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use futures::future::{join_all, BoxFuture, Shared};
use futures::FutureExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config_files::FileConfigStore;
use crate::net::safe_fetch;
use crate::ports::config_store::ConfigStore;
use crate::radar_catalog::{self, TileRules};
use crate::tasks::Tasks;
use store::{is_frame_id, ImageKind, Picture, Store, TileKey};

/// The folder's ceiling.
const CACHE_CAP_BYTES: u64 = 200 * 1024 * 1024;
/// A frame list is asked for at most this often.
const LIST_TTL: Duration = Duration::from_secs(60);
/// A source that hangs costs a list request this long at most: the map gives
/// up after 8 seconds and would go to the source itself, though this server
/// may still have a list to give it.
const LIST_TIMEOUT: Duration = Duration::from_secs(6);
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// The system's own lookup can wait half a minute on a dead name server.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BODY_BYTES: usize = 1024 * 1024;
/// A frame can be fetched this long after a list last named it.
const FETCHABLE_S: i64 = 3 * 3600;
/// Both providers list a frame for two hours; its tiles stay one more.
const LISTED_S: i64 = 2 * 3600;
const KEPT_AFTER_LIST_S: i64 = 3600;
/// A provider that lets an observed frame be kept this long will not redraw
/// it.
const FINAL_MAX_AGE_S: i64 = 3600;
/// Fresh time of a picture that may still change, when the provider names
/// none.
const UNFINISHED_AGE_S: i64 = 300;
/// And its longest, whatever the provider says.
const UNFINISHED_MAX_S: i64 = 900;
/// How long an upstream 404 or empty answer is remembered.
const MISSING_FOR: Duration = Duration::from_secs(60);
/// How long an upstream error or timeout is remembered.
const FAILED_FOR: Duration = Duration::from_secs(10);
const BUDGET_WINDOW: Duration = Duration::from_secs(60);
/// The setting is read from the config file at most this often by the tile
/// route, which sees dozens of requests at a time.
const SETTING_TTL: Duration = Duration::from_secs(5);
const TIDY_EVERY: Duration = Duration::from_secs(300);
/// Radar pictures kept decoded, 256 KB each: a loop of the five a frame has
/// at most, and some to spare.
const MAX_SWEEPS: usize = 64;
/// More frames than this in one list is not a radar loop.
const MAX_FRAMES: usize = 100;
/// What a guarded client is kept for before its host is looked up again.
const CLIENT_TTL: Duration = Duration::from_secs(300);
/// And how long without a request. Its idle connection is closed after 90
/// seconds, so the next burst has to open one again.
const CLIENT_IDLE: Duration = Duration::from_secs(60);
/// This many failed writes in a row close the folder: a full disk, a volume
/// that turned read-only. A single one can be chance.
const FAILED_WRITES: u32 = 3;

const TILES_PATH: &str = "/api/v1/radar/tiles";

/// Says whether a kept tile answered (`hit`), or the provider had to be asked
/// (`miss`): the map counts only the latter against the shared budget. `off`
/// on a 404 says that this server keeps no pictures for now, and the map goes
/// to the provider at once.
pub const RESULT_HEADER: &str = "x-localsky-tile";
/// `silent` on a frame list: the provider did not answer the last time it was
/// asked, and this is the list it gave before.
const SOURCE_HEADER: &str = "x-localsky-source";

/// Handle the boot builds once. Empty on the demo and on an install without
/// a writable data folder: every route then answers 404 and the map asks the
/// providers itself. (Memory alone would be the other choice there; it would
/// cost a small host up to the whole cap in RAM and forget it all at the
/// next restart.)
#[derive(Clone)]
pub struct RadarTiles {
    inner: Option<Arc<Inner>>,
}

struct Inner {
    sources: Vec<Source>,
    store: Store,
    transport: Transport,
    cfg_store: Option<Arc<FileConfigStore>>,
    keep: AtomicBool,
    keep_read_at: Mutex<Option<Instant>>,
    /// Writes to the folder that failed in a row.
    failed_writes: AtomicU32,
}

/// One provider: what may be asked, what is known, and what is under way.
struct Source {
    id: &'static str,
    list_url: &'static str,
    rules: TileRules,
    live: Mutex<Live>,
    /// One frame list fetch at a time.
    list_gate: tokio::sync::Mutex<()>,
    flights: Mutex<HashMap<TileKey, Flight>>,
    /// For the source whose tiles are drawn here.
    bureau: Option<Bureau>,
}

/// What drawing the Bureau's tiles takes: the way to its pictures, and those
/// decoded lately.
struct Bureau {
    ftp: ftp::Ftp,
    sweeps: Mutex<HashMap<TileKey, (Instant, Decoded)>>,
}

/// Filled by the first tile that needs it, while the others wait.
type Decoded = Arc<tokio::sync::OnceCell<Arc<bom::Sweep>>>;

type Flight = Shared<BoxFuture<'static, Outcome>>;

#[derive(Default)]
struct Live {
    /// The tile host of the last list, as the catalog spells it.
    host: Option<&'static str>,
    list: Option<(Instant, Arc<FrameList>)>,
    list_failed_at: Option<Instant>,
    frames: HashMap<String, Frame>,
    saved_at: Option<Instant>,
    /// When each request of the last minute went out.
    sent: VecDeque<Instant>,
    /// The provider's own 429.
    blocked_until: Option<Instant>,
    refused: HashMap<TileKey, (Instant, Refusal)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Frame {
    time: i64,
    past: bool,
    last_listed: i64,
}

impl Frame {
    fn fetchable(&self, now: i64) -> bool {
        now - self.last_listed < FETCHABLE_S
    }

    /// Kept until the frame has been out of the list for an hour. When no
    /// one has asked for the list for a while, its own time says when it
    /// left.
    fn kept(&self, now: i64) -> bool {
        now < (self.last_listed + KEPT_AFTER_LIST_S).max(self.time + LISTED_S + KEPT_AFTER_LIST_S)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct FrameList {
    host: &'static str,
    generated: i64,
    /// Frame id and time, oldest first.
    past: Vec<(String, i64)>,
    nowcast: Vec<(String, i64)>,
}

/// `<provider>.json` beside the tiles: a restart keeps the frames it knew.
#[derive(Serialize, Deserialize)]
struct SavedFrames {
    host: String,
    frames: HashMap<String, Frame>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Refusal {
    Missing,
    Failed,
}

#[derive(Debug, Clone)]
enum Outcome {
    Tile(Picture),
    Missing,
    Failed,
    /// Seconds until the provider may be asked again.
    Busy(u64),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---- Reaching the providers ----------------------------------------------

/// How a request leaves: through the guarded client. The name is resolved
/// once, loopback and metadata addresses are refused, the connection is
/// pinned, no redirect is followed. A client is kept a few minutes.
///
/// A map asks for dozens of tiles at the same moment. The first request of
/// such a burst looks the name up and opens the connection, the others wait
/// for its answer and go out on the same connection (both providers speak
/// HTTP/2). If it fails, it fails for those that waited too. A shared client
/// alone would not do: until a first connection stands, it opens one for
/// every request.
#[derive(Default)]
struct Transport {
    hosts: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Line>>>>,
    /// Sends `https://<host>/<path>` to `<mock>/<host>/<path>`: the mock
    /// provider sees exactly the address the server meant to ask.
    #[cfg(test)]
    mock: Option<String>,
    /// The hosts a client was built for, in order.
    #[cfg(test)]
    built: Mutex<Vec<String>>,
    /// A host whose name lookup never comes back.
    #[cfg(test)]
    dead_name: Option<&'static str>,
}

/// The way to one host.
#[derive(Default)]
struct Line {
    open: Option<Open>,
    failed: Option<(Instant, String)>,
}

struct Open {
    client: reqwest::Client,
    built: Instant,
    used: Instant,
}

impl Line {
    /// The client and when it was built, while it may still be used.
    fn ready(&mut self) -> Option<(reqwest::Client, Instant)> {
        let open = self
            .open
            .as_mut()
            .filter(|o| o.built.elapsed() < CLIENT_TTL && o.used.elapsed() < CLIENT_IDLE)?;
        open.used = Instant::now();
        Some((open.client.clone(), open.built))
    }
}

impl Transport {
    async fn get(&self, url: &str) -> Result<reqwest::Response, String> {
        let came = Instant::now();
        let host = lock(&self.hosts).entry(host_of(url)).or_default().clone();
        let mut line = host.lock().await;
        let Some((client, built)) = line.ready() else {
            return self.open(&mut line, url, came).await;
        };
        drop(line);
        let sent = self.send(&client, url).await;
        if sent.is_err() {
            // The pinned address may be the reason: look it up again.
            let mut line = host.lock().await;
            if line.open.as_ref().is_some_and(|open| open.built == built) {
                line.open = None;
            }
        }
        sent
    }

    /// The first request of a burst, which holds the line until it has its
    /// answer.
    async fn open(
        &self,
        line: &mut Line,
        url: &str,
        came: Instant,
    ) -> Result<reqwest::Response, String> {
        if let Some((_, why)) = line.failed.as_ref().filter(|(at, _)| *at >= came) {
            return Err(why.clone());
        }
        let opened = async {
            let client = tokio::time::timeout(LOOKUP_TIMEOUT, self.client(url))
                .await
                .unwrap_or_else(|_| Err("the name lookup timed out".to_string()))?;
            let response = self.send(&client, url).await?;
            Ok::<_, String>((client, response))
        };
        match opened.await {
            Ok((client, response)) => {
                let now = Instant::now();
                line.open = Some(Open {
                    client,
                    built: now,
                    used: now,
                });
                Ok(response)
            }
            Err(why) => {
                line.open = None;
                line.failed = Some((Instant::now(), why.clone()));
                Err(why)
            }
        }
    }

    async fn client(&self, url: &str) -> Result<reqwest::Client, String> {
        #[cfg(test)]
        if self.mock.is_some() {
            let host = host_of(url);
            lock(&self.built).push(host.clone());
            if self.dead_name == Some(host.as_str()) {
                std::future::pending::<()>().await;
            }
            // The guarded client refuses the mock's loopback address, so
            // this one stands in for it, with the same redirect rule.
            return reqwest::Client::builder()
                .timeout(FETCH_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|e| e.to_string());
        }
        safe_fetch::build_safe_client(url, FETCH_TIMEOUT)
            .await
            .map(|(client, _)| client)
            .map_err(|e| e.to_string())
    }

    async fn send(&self, client: &reqwest::Client, url: &str) -> Result<reqwest::Response, String> {
        #[cfg(test)]
        let url = match &self.mock {
            Some(base) => url.replacen("https:/", base, 1),
            None => url.to_string(),
        };
        client
            .get(url)
            .header(
                header::USER_AGENT.as_str(),
                crate::sources::derived_user_agent(),
            )
            .send()
            .await
            .map_err(|e| crate::net::reqwest_error_category(&e).to_string())
    }
}

fn host_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

// ---- Checks --------------------------------------------------------------

/// The host a frame list names, when it is plain `https://<name>` with a
/// name the catalog has for this provider.
fn allowed_host(raw: &str, rules: &TileRules) -> Option<&'static str> {
    let url = reqwest::Url::parse(raw).ok()?;
    let plain = url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none();
    let host = url.host_str()?;
    plain
        .then(|| rules.hosts.iter().copied().find(|h| *h == host))
        .flatten()
}

fn frame_id(path: &str) -> Option<&str> {
    path.strip_prefix("/v2/radar/").filter(|id| is_frame_id(id))
}

/// A number the way the script writes it: no sign, no leading zero.
fn plain_number(raw: &str) -> Option<u32> {
    let n: u32 = raw.parse().ok()?;
    (n.to_string() == raw).then_some(n)
}

/// The tile a path names, or None for anything the script does not send.
/// `rest` is what follows the provider, percent-decoded by the router.
fn parse_tile(provider: &'static str, rules: &TileRules, rest: &str) -> Option<TileKey> {
    let parts: Vec<&str> = rest.split('/').collect();
    let ["v2", "radar", frame, size, z, x, y, "2", "1_1.png"] = parts[..] else {
        return None;
    };
    let size = plain_number(size).filter(|s| matches!(s, 256 | 512))? as u16;
    let z = plain_number(z).filter(|z| *z <= u32::from(rules.max_zoom))?;
    let across = 1u32 << z;
    let x = plain_number(x).filter(|x| *x < across)?;
    let y = plain_number(y).filter(|y| *y < across)?;
    is_frame_id(frame).then(|| TileKey {
        provider,
        frame: frame.to_string(),
        size,
        z: z as u8,
        x,
        y,
    })
}

fn parse_list(value: &Value, rules: &TileRules, now: i64) -> Result<FrameList, &'static str> {
    let host = value
        .get("host")
        .and_then(Value::as_str)
        .and_then(|raw| allowed_host(raw, rules))
        .ok_or("the list names a tile host the catalog does not have")?;
    let frames = |key: &str| -> Vec<(String, i64)> {
        value
            .pointer(&format!("/radar/{key}"))
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|frame| {
                        let id = frame_id(frame.get("path")?.as_str()?)?;
                        let time = frame.get("time")?.as_i64()?;
                        // A time far off would keep the frame's tiles forever.
                        ((time - now).abs() < 86_400).then(|| (id.to_string(), time))
                    })
                    .take(MAX_FRAMES)
                    .collect()
            })
            .unwrap_or_default()
    };
    let past = frames("past");
    if past.is_empty() {
        return Err("the list has no observed frame");
    }
    Ok(FrameList {
        host,
        generated: value
            .get("generated")
            .and_then(Value::as_i64)
            .unwrap_or(now),
        past,
        nowcast: frames("nowcast"),
    })
}

/// The provider's own shape, with the tiles' address here.
fn list_body(list: &FrameList, host: String) -> Value {
    let frames = |frames: &[(String, i64)]| -> Vec<Value> {
        frames
            .iter()
            .map(|(id, time)| json!({ "time": time, "path": format!("/v2/radar/{id}") }))
            .collect()
    };
    json!({
        "version": "2.0",
        "generated": list.generated,
        "host": host,
        "radar": { "past": frames(&list.past), "nowcast": frames(&list.nowcast) },
    })
}

/// Until when a picture just fetched is fresh; None when it is final.
/// `settled` says the provider is done with the frame (`Live::settled`).
fn fresh_until(settled: bool, headers: &HeaderMap, now: i64) -> Option<i64> {
    let mut max_age = None;
    let mut keepable = true;
    for part in headers
        .get_all(header::CACHE_CONTROL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
    {
        // The names of the directives have no fixed letter case.
        let part = part.trim().to_ascii_lowercase();
        if part == "no-cache" || part == "no-store" {
            keepable = false;
        } else if let Some(age) = part.strip_prefix("max-age=") {
            max_age = max_age.or_else(|| age.parse::<i64>().ok());
        }
    }
    if !keepable {
        // It may change at any time: as if no time had been named.
        max_age = None;
    }
    if settled && keepable && max_age.is_none_or(|age| age >= FINAL_MAX_AGE_S) {
        return None;
    }
    let spent = headers
        .get(header::AGE)
        .and_then(|v| v.to_str().ok()?.parse::<i64>().ok())
        .unwrap_or(0);
    let left = max_age
        .map(|age| age - spent.max(0))
        .unwrap_or(UNFINISHED_AGE_S);
    Some(now + left.clamp(30, UNFINISHED_MAX_S))
}

/// The provider's `Retry-After` in seconds. A date, or nothing, counts as a
/// minute: both providers count by the minute.
fn retry_after(headers: &HeaderMap) -> u64 {
    headers
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok()?.trim().parse::<u64>().ok())
        .unwrap_or(60)
        .clamp(1, 600)
}

// ---- One provider --------------------------------------------------------

impl Source {
    fn new(id: &'static str, list_url: &'static str, rules: TileRules) -> Self {
        Self {
            id,
            list_url,
            rules,
            live: Mutex::new(Live::default()),
            list_gate: tokio::sync::Mutex::new(()),
            flights: Mutex::new(HashMap::new()),
            bureau: None,
        }
    }

    fn from_catalog() -> Vec<Self> {
        radar_catalog::providers()
            .iter()
            .filter_map(|p| {
                let mut source = Self::new(p.id, p.url, p.tiles?);
                source.bureau = p.is_ours().then(|| Bureau::new(source.rules.hosts[0]));
                Some(source)
            })
            .collect()
    }

    /// Take over the frames an earlier run knew, checked like a new list.
    fn restore(&self, dir: &FsPath, now: i64) {
        let Some(saved) = std::fs::read(dir.join(format!("{}.json", self.id)))
            .ok()
            .and_then(|raw| serde_json::from_slice::<SavedFrames>(&raw).ok())
        else {
            return;
        };
        let mut live = lock(&self.live);
        live.host = allowed_host(&saved.host, &self.rules);
        live.frames = saved
            .frames
            .into_iter()
            .filter(|(id, f)| {
                is_frame_id(id) && f.last_listed <= now && (f.fetchable(now) || f.kept(now))
            })
            .collect();
    }

    fn knows(&self, frame: &str, now: i64) -> bool {
        lock(&self.live)
            .frames
            .get(frame)
            .is_some_and(|f| f.kept(now))
    }

    /// Room for one more request to the provider, taken when there is.
    /// Otherwise the seconds until a fair share of the budget is free again:
    /// one free slot would only refuse the rest of the same frame.
    fn take_slot(&self, live: &mut Live) -> Result<(), u64> {
        let now = Instant::now();
        if let Some(until) = live.blocked_until {
            if until > now {
                return Err((until - now).as_secs() + 1);
            }
            live.blocked_until = None;
        }
        while live
            .sent
            .front()
            .is_some_and(|at| now.duration_since(*at) >= BUDGET_WINDOW)
        {
            live.sent.pop_front();
        }
        if live.sent.len() < self.rules.per_minute {
            live.sent.push_back(now);
            return Ok(());
        }
        let share = (self.rules.per_minute / 3).max(1);
        let frees = live.sent[share - 1] + BUDGET_WINDOW;
        Err(frees.saturating_duration_since(now).as_secs() + 1)
    }
}

impl Live {
    /// The last good list, while a frame of it can still be fetched.
    fn kept_list(&self) -> Option<Arc<FrameList>> {
        self.list
            .as_ref()
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(FETCHABLE_S as u64))
            .map(|(_, list)| list.clone())
    }

    fn blocked(&self) -> bool {
        self.blocked_until
            .is_some_and(|until| until > Instant::now())
    }

    /// The provider said 429: nothing more is asked of it until `wait`
    /// seconds have passed, neither a tile nor a list.
    fn block(&mut self, wait: u64) {
        self.blocked_until = Some(Instant::now() + Duration::from_secs(wait));
    }

    /// Whether the provider is done with this frame: it is observed, and not
    /// the newest observed one of the last list that named it.
    fn settled(&self, frame: &Frame) -> bool {
        let newest = self
            .frames
            .values()
            .filter(|f| f.past)
            .map(|f| (f.last_listed, f.time))
            .max();
        frame.past && newest != Some((frame.last_listed, frame.time))
    }

    fn remembered(&mut self, key: &TileKey) -> Option<Refusal> {
        let (until, refusal) = *self.refused.get(key)?;
        if until > Instant::now() {
            return Some(refusal);
        }
        self.refused.remove(key);
        None
    }

    fn remember(&mut self, key: TileKey, refusal: Refusal) {
        let now = Instant::now();
        if self.refused.len() >= 1024 {
            self.refused.retain(|_, (until, _)| *until > now);
        }
        let hold = match refusal {
            Refusal::Missing => MISSING_FOR,
            Refusal::Failed => FAILED_FOR,
        };
        self.refused.insert(key, (now + hold, refusal));
    }
}

impl Bureau {
    fn new(host: &'static str) -> Self {
        Self {
            ftp: ftp::Ftp::new(host, bom::FOLDER),
            sweeps: Mutex::default(),
        }
    }

    /// The loop for a home, from one listing of the radars around it.
    async fn list(&self, home: (f64, f64)) -> Result<FrameList, String> {
        let near = bom::near(home.0, home.1);
        let names = self.ftp.list(&bom::pattern(&near)).await?;
        let now = unix_now();
        let steps = bom::steps(&names, &near, now);
        if steps.is_empty() {
            return Err("no radar near the home has sent a picture lately".to_string());
        }
        Ok(FrameList {
            host: self.ftp.host(),
            generated: now,
            past: steps.iter().map(|step| (step.id(), step.time)).collect(),
            nowcast: Vec::new(),
        })
    }

    /// Fetch one radar's picture. It never changes: its frame names it.
    async fn picture(&self, key: &TileKey) -> Result<Outcome, String> {
        let file = bom::Step::parse(&key.frame)
            .and_then(|step| step.file(key.x))
            .ok_or("not a picture of this frame")?;
        Ok(match self.ftp.file(&file).await? {
            Some(bytes) if !bytes.is_empty() => Outcome::Tile(Picture {
                bytes: bytes.into(),
                kind: ImageKind::Png,
                until: None,
            }),
            _ => Outcome::Missing,
        })
    }

    /// The place of a decoded picture. Over the limit, the one not used for
    /// longest makes room.
    fn sweep(&self, key: &TileKey) -> Decoded {
        let now = Instant::now();
        let mut sweeps = lock(&self.sweeps);
        if !sweeps.contains_key(key) && sweeps.len() >= MAX_SWEEPS {
            let oldest = sweeps.iter().min_by_key(|(_, (used, _))| *used);
            if let Some(oldest) = oldest.map(|(key, _)| key.clone()) {
                sweeps.remove(&oldest);
            }
        }
        let (used, sweep) = sweeps
            .entry(key.clone())
            .or_insert_with(|| (now, Decoded::default()));
        *used = now;
        sweep.clone()
    }

    /// Give the memory back once no one looks at the map.
    fn rest(&self, idle: Duration) {
        lock(&self.sweeps).retain(|_, (used, _)| used.elapsed() < idle);
    }
}

/// How a tile request goes on when no fresh picture is kept.
enum Next {
    /// Wait for the fetch under way; true when this request started it.
    Wait(Flight, bool),
    /// Another request brought the tile in a moment ago.
    Kept,
    Answer(Outcome),
}

impl Inner {
    fn source(&self, id: &str) -> Option<usize> {
        self.sources.iter().position(|s| s.id == id)
    }

    /// The owner's switch. Turning it off empties the folder.
    async fn keeping(&self, max_age: Duration) -> bool {
        let due = lock(&self.keep_read_at).is_none_or(|at| at.elapsed() >= max_age);
        if due {
            if let Some(store) = &self.cfg_store {
                // An unreadable config changes nothing.
                if let Ok(cfg) = store.load().await {
                    self.keep.store(cfg.ui.radar.keep_tiles, Ordering::Relaxed);
                }
            }
            *lock(&self.keep_read_at) = Some(Instant::now());
        }
        let keep = self.keep.load(Ordering::Relaxed);
        if !keep && self.store.bytes() > 0 {
            self.store.clear().await;
            self.rest(Duration::ZERO);
            self.report_size();
        }
        keep
    }

    fn rest(&self, idle: Duration) {
        for bureau in self.sources.iter().filter_map(|s| s.bureau.as_ref()) {
            bureau.rest(idle);
        }
    }

    /// Where the home is; None while that is not set.
    async fn home(&self) -> Option<(f64, f64)> {
        let cfg = self.cfg_store.as_ref()?.load().await.ok()?;
        let at = &cfg.deployment.location;
        let center = crate::radar_catalog::center::resolve_map_center(Some((at.lat, at.lon)));
        center.located.then_some((center.lat, center.lon))
    }

    /// A source drawn here exists only for a home it covers.
    async fn offers(&self, source: &Source) -> bool {
        source.bureau.is_none()
            || self
                .home()
                .await
                .is_some_and(|(lat, lon)| radar_catalog::bom::reaches(lat, lon))
    }

    /// Whether the frame and tile routes answer at all: the owner wants the
    /// pictures kept, and the folder takes them. A picture that is fetched and
    /// then not kept would cost the provider a request at every look.
    async fn serving(&self, max_age: Duration) -> bool {
        self.keeping(max_age).await && !self.folder_closed()
    }

    fn folder_closed(&self) -> bool {
        self.failed_writes.load(Ordering::Relaxed) >= FAILED_WRITES
    }

    /// Count a write to the folder. The log hears when the folder closes and
    /// when it opens again, not of every picture in between.
    fn wrote(&self, written: std::io::Result<()>) {
        match written {
            Ok(()) => {
                if self.failed_writes.swap(0, Ordering::Relaxed) >= FAILED_WRITES {
                    tracing::info!(
                        "the data folder takes radar pictures again; this server keeps them"
                    );
                }
            }
            Err(error) => {
                tracing::debug!(%error, "radar tile folder: a write failed");
                if self.failed_writes.fetch_add(1, Ordering::Relaxed) + 1 == FAILED_WRITES {
                    tracing::warn!(
                        %error,
                        "the data folder does not take radar pictures; every map asks the source itself until it does"
                    );
                }
            }
        }
    }

    fn report_size(&self) {
        crate::metrics::set_gauge("localsky_radar_tile_cache_bytes", self.store.bytes() as f64);
    }

    /// Drop what no loop can show any more. That can make the room a closed
    /// folder was missing, so this is also when it is tried again: one write
    /// every few minutes, whoever looks at a map meanwhile.
    async fn tidy(&self) {
        self.rest(TIDY_EVERY);
        let now = unix_now();
        for source in &self.sources {
            lock(&source.live)
                .frames
                .retain(|_, f| f.fetchable(now) || f.kept(now));
        }
        self.store
            .retain_frames(|provider, frame| {
                self.sources
                    .iter()
                    .any(|s| s.id == provider && s.knows(frame, now))
            })
            .await;
        self.report_size();
        if self.folder_closed() {
            self.wrote(self.store.try_write().await);
        }
    }

    /// The provider's frame list, at most a minute old. While the provider
    /// does not give a new one, the last good list goes on: its tiles are
    /// kept or can still be fetched, and a map that is sent away would spend
    /// a request budget of its own.
    async fn frame_list(&self, source: &Source) -> Option<Arc<FrameList>> {
        let _one = source.list_gate.lock().await;
        {
            let live = lock(&source.live);
            if let Some((at, list)) = &live.list {
                if at.elapsed() < LIST_TTL {
                    return Some(list.clone());
                }
            }
            let failed = live
                .list_failed_at
                .is_some_and(|at| at.elapsed() < FAILED_FOR);
            if failed || live.blocked() {
                return live.kept_list();
            }
        }
        let fetched = tokio::time::timeout(LIST_TIMEOUT, self.fetch_list(source))
            .await
            .unwrap_or_else(|_| Err("timeout".to_string()));
        match fetched {
            Ok(list) => Some(self.take_list(source, list).await),
            Err(why) => {
                tracing::warn!(provider = source.id, %why, "radar frame list unavailable");
                let mut live = lock(&source.live);
                live.list_failed_at = Some(Instant::now());
                live.kept_list()
            }
        }
    }

    async fn fetch_list(&self, source: &Source) -> Result<FrameList, String> {
        if let Some(bureau) = &source.bureau {
            return bureau.list(self.home().await.ok_or("no home")?).await;
        }
        let response = self.transport.get(source.list_url).await?;
        let status = response.status().as_u16();
        if status == 429 {
            lock(&source.live).block(retry_after(response.headers()));
        }
        if !response.status().is_success() {
            return Err(format!("HTTP {status}"));
        }
        let body = safe_fetch::read_body_capped_limit(response, MAX_BODY_BYTES)
            .await
            .map_err(|e| e.to_string())?;
        let value: Value = serde_json::from_slice(&body).map_err(|_| "not JSON".to_string())?;
        parse_list(&value, &source.rules, unix_now()).map_err(|why| {
            let named = value.get("host").and_then(Value::as_str);
            if named.is_some_and(|raw| allowed_host(raw, &source.rules).is_none()) {
                // A host the catalog does not vouch for: the provider counts
                // as unavailable until a list names a known one again. No
                // tile is fetched, and the last list is not served on.
                let mut live = lock(&source.live);
                live.host = None;
                live.list = None;
            }
            why.to_string()
        })
    }

    async fn take_list(&self, source: &Source, list: FrameList) -> Arc<FrameList> {
        let now = unix_now();
        let list = Arc::new(list);
        let (observed, save) = {
            let mut live = lock(&source.live);
            let mut observed = Vec::new();
            let mut changed = live.host != Some(list.host);
            let listed = list
                .past
                .iter()
                .map(|f| (f, true))
                .chain(list.nowcast.iter().map(|f| (f, false)));
            for ((id, time), past) in listed {
                let frame = Frame {
                    time: *time,
                    past,
                    last_listed: now,
                };
                let before = live.frames.insert(id.clone(), frame);
                changed |= before.is_none_or(|b| b.past != past);
                if past && before.is_some_and(|b| !b.past) {
                    observed.push(id.clone());
                }
            }
            live.frames.retain(|_, f| f.fetchable(now) || f.kept(now));
            live.host = Some(list.host);
            live.list = Some((Instant::now(), list.clone()));
            live.list_failed_at = None;
            let due = live
                .saved_at
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(600));
            let save = (changed || due).then(|| {
                live.saved_at = Some(Instant::now());
                SavedFrames {
                    host: format!("https://{}", list.host),
                    frames: live.frames.clone(),
                }
            });
            (observed, save)
        };
        for frame in observed {
            self.store.drop_unfinished(source.id, &frame).await;
        }
        if let Some(saved) = save {
            self.save_frames(source.id, &saved).await;
        }
        list
    }

    async fn save_frames(&self, id: &str, saved: &SavedFrames) {
        let path = self.store.root().join(format!("{id}.json"));
        let tmp = path.with_extension("part");
        let body = serde_json::to_vec(saved).unwrap_or_default();
        let written = match tokio::fs::write(&tmp, body).await {
            Ok(()) => tokio::fs::rename(&tmp, &path).await,
            Err(e) => Err(e),
        };
        self.wrote(written);
    }

    /// Join the fetch of this tile, or start it when the provider may be
    /// asked. The locks are held together so two requests can never both
    /// start one.
    fn next(self: &Arc<Self>, index: usize, key: &TileKey, settled: bool) -> Next {
        let source = &self.sources[index];
        let mut flights = lock(&source.flights);
        if let Some(flight) = flights.get(key) {
            return Next::Wait(flight.clone(), false);
        }
        if self.store.has_fresh(key, unix_now()) {
            return Next::Kept;
        }
        let host = {
            let mut live = lock(&source.live);
            match live.remembered(key) {
                Some(Refusal::Missing) => return Next::Answer(Outcome::Missing),
                Some(Refusal::Failed) => return Next::Answer(Outcome::Failed),
                None => {}
            }
            let Some(host) = live.host else {
                return Next::Answer(Outcome::Failed);
            };
            if let Err(wait) = source.take_slot(&mut live) {
                return Next::Answer(Outcome::Busy(wait));
            }
            host
        };
        // A task of its own: a browser that gives the tile up (a zoom) does
        // not waste a request already counted.
        let (inner, tile) = (self.clone(), key.clone());
        let task = tokio::spawn(async move {
            let outcome = inner.fetch_tile(index, host, &tile, settled).await;
            lock(&inner.sources[index].flights).remove(&tile);
            outcome
        });
        let flight = async move { task.await.unwrap_or(Outcome::Failed) }
            .boxed()
            .shared();
        flights.insert(key.clone(), flight.clone());
        Next::Wait(flight, true)
    }

    async fn fetch_tile(
        &self,
        index: usize,
        host: &'static str,
        key: &TileKey,
        settled: bool,
    ) -> Outcome {
        let source = &self.sources[index];
        let asked = match &source.bureau {
            Some(bureau) => bureau.picture(key).await,
            None => {
                let url = format!(
                    "https://{host}/v2/radar/{}/{}/{}/{}/{}/2/1_1.png",
                    key.frame, key.size, key.z, key.x, key.y
                );
                self.ask(&url, settled).await
            }
        };
        let outcome = match asked {
            Ok(outcome) => outcome,
            Err(why) => {
                tracing::debug!(provider = source.id, %why, "radar tile not fetched");
                Outcome::Failed
            }
        };
        match &outcome {
            Outcome::Tile(picture) => {
                count(source.id, "miss");
                self.wrote(self.store.put(key, picture).await);
                self.report_size();
            }
            Outcome::Missing => {
                count(source.id, "error");
                lock(&source.live).remember(key.clone(), Refusal::Missing);
            }
            Outcome::Failed => {
                count(source.id, "error");
                lock(&source.live).remember(key.clone(), Refusal::Failed);
            }
            Outcome::Busy(wait) => {
                lock(&source.live).block(*wait);
            }
        }
        outcome
    }

    async fn ask(&self, url: &str, settled: bool) -> Result<Outcome, String> {
        let response = self.transport.get(url).await?;
        match response.status().as_u16() {
            200 => {}
            204 | 404 | 410 => return Ok(Outcome::Missing),
            429 => return Ok(Outcome::Busy(retry_after(response.headers()))),
            // A redirect lands here too: the guarded client follows none.
            status => return Err(format!("HTTP {status}")),
        }
        let kind = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| ImageKind::from_mime(v.to_str().ok()?))
            .ok_or("not a PNG or WebP picture")?;
        let until = fresh_until(settled, response.headers(), unix_now());
        let body = safe_fetch::read_body_capped_limit(response, MAX_BODY_BYTES)
            .await
            .map_err(|e| e.to_string())?;
        if body.is_empty() {
            return Ok(Outcome::Missing);
        }
        Ok(Outcome::Tile(Picture {
            bytes: body.into(),
            kind,
            until,
        }))
    }

    /// A picture, kept or fetched, and whether this call started the fetch.
    async fn picture(
        self: &Arc<Self>,
        index: usize,
        key: &TileKey,
        settled: bool,
    ) -> (Outcome, bool) {
        // Twice at most: a tile that was kept a moment ago can lose its file
        // or its place before it is read, and is then fetched.
        for _ in 0..2 {
            if let Some(picture) = self.store.read(key, unix_now(), false).await {
                return (Outcome::Tile(picture), false);
            }
            let (outcome, started) = match self.next(index, key, settled) {
                Next::Kept => continue,
                Next::Wait(flight, started) => (flight.await, started),
                Next::Answer(outcome) => (outcome, false),
            };
            if matches!(outcome, Outcome::Tile(_)) {
                return (outcome, started);
            }
            // No newer picture to be had: the kept one, past its time, beats
            // a hole in the map.
            if let Some(mut picture) = self.store.read(key, unix_now(), true).await {
                picture.until = Some(unix_now() + 30);
                return (Outcome::Tile(picture), false);
            }
            return (outcome, started);
        }
        (Outcome::Failed, false)
    }

    /// The answer to a tile request. A fetch it started counted itself.
    fn answer(&self, source: &Source, outcome: Outcome, started: bool) -> Response {
        let counted = |result| {
            if !started {
                count(source.id, result);
            }
        };
        match outcome {
            Outcome::Tile(picture) => {
                counted("hit");
                picture_response(picture, if started { "miss" } else { "hit" })
            }
            Outcome::Busy(wait) => {
                count(source.id, "refused");
                refused(wait)
            }
            Outcome::Missing => {
                counted("error");
                failure(StatusCode::NOT_FOUND, "the radar source has no such tile")
            }
            Outcome::Failed => {
                counted("error");
                failure(
                    StatusCode::BAD_GATEWAY,
                    "the radar source did not answer with a picture",
                )
            }
        }
    }

    async fn tile(self: &Arc<Self>, index: usize, key: TileKey, settled: bool) -> Response {
        let source = &self.sources[index];
        let (outcome, started) = match &source.bureau {
            Some(bureau) => self.drawn(index, bureau, &key).await,
            None => self.picture(index, &key, settled).await,
        };
        self.answer(source, outcome, started)
    }

    /// A tile drawn here, from every radar picture of its frame that reaches
    /// into it, and whether one of them had to be fetched.
    async fn drawn(
        self: &Arc<Self>,
        index: usize,
        bureau: &Bureau,
        key: &TileKey,
    ) -> (Outcome, bool) {
        let Some(step) = bom::Step::parse(&key.frame) else {
            return (Outcome::Missing, false);
        };
        let view = bom::View::new(key.size, key.z, key.x, key.y);
        let mut parts = step.parts;
        parts.retain(|part| part.touches(&view));
        let mut looks = Vec::new();
        for part in &parts {
            looks.push(self.sweep(index, bureau, &key.frame, part.product()));
        }
        let mut started = false;
        let mut sweeps = Vec::new();
        let mut trouble = None;
        for (part, (look, asked)) in parts.iter().zip(join_all(looks).await) {
            started |= asked;
            match look {
                Ok(sweep) => sweeps.push((*part, sweep)),
                // That radar has no picture after all: the others draw.
                Err(Outcome::Missing) => {}
                Err(outcome) => trouble = Some(outcome),
            }
        }
        if let Some(outcome) = trouble {
            return (outcome, started);
        }
        if sweeps.is_empty() && !parts.is_empty() {
            return (Outcome::Missing, started);
        }
        let until = (sweeps.len() < parts.len()).then(|| unix_now() + UNFINISHED_AGE_S);
        let tile = tokio::task::spawn_blocking(move || bom::draw(&view, &sweeps)).await;
        let outcome = match tile {
            Ok(Some(bytes)) => Outcome::Tile(Picture {
                bytes: bytes.into(),
                kind: ImageKind::Png,
                until,
            }),
            _ => Outcome::Failed,
        };
        (outcome, started)
    }

    /// One radar's picture, decoded once for all the tiles it reaches into,
    /// and whether this call had it fetched.
    async fn sweep(
        self: &Arc<Self>,
        index: usize,
        bureau: &Bureau,
        frame: &str,
        product: u32,
    ) -> (Result<Arc<bom::Sweep>, Outcome>, bool) {
        let source = &self.sources[index];
        // No request can name this key: at zoom 0 there is only tile 0.
        let key = TileKey {
            provider: source.id,
            frame: frame.to_string(),
            size: 512,
            z: 0,
            x: product,
            y: 0,
        };
        let mut started = false;
        let load = async {
            let (outcome, asked) = self.picture(index, &key, true).await;
            started = asked;
            let picture = match outcome {
                Outcome::Tile(picture) => picture,
                other => return Err(other),
            };
            let decoded = tokio::task::spawn_blocking(move || bom::decode(&picture.bytes)).await;
            if let Ok(Some(sweep)) = decoded {
                return Ok(Arc::new(sweep));
            }
            tracing::debug!(provider = source.id, "a radar picture could not be read");
            self.store.forget(&key).await;
            lock(&source.live).remember(key.clone(), Refusal::Missing);
            Err(Outcome::Missing)
        };
        let decoded = bureau.sweep(&key);
        let sweep = decoded.get_or_try_init(|| load).await.cloned();
        (sweep, started)
    }
}

fn count(provider: &str, result: &str) {
    use crate::metrics::{inc, label};
    inc(
        "localsky_radar_tiles_total",
        format!(
            "{},{}",
            label("provider", provider),
            label("result", result)
        ),
    );
}

// ---- Answers -------------------------------------------------------------

fn failure(status: StatusCode, error: &'static str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": error })),
    )
        .into_response()
}

fn not_found() -> Response {
    failure(StatusCode::NOT_FOUND, "not found")
}

/// A 404 that is no failed request: the state behind it has its line in the
/// log, or is the owner's wish (src/api/error_boundary.rs).
fn switched_off() -> Response {
    let mut response = failure(
        StatusCode::NOT_FOUND,
        "this server keeps no radar pictures for now",
    );
    response
        .headers_mut()
        .insert(RESULT_HEADER, HeaderValue::from_static("off"));
    response
}

fn refused(wait: u64) -> Response {
    let mut response = failure(
        StatusCode::TOO_MANY_REQUESTS,
        "the radar source's request budget is spent",
    );
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(wait));
    response
}

fn picture_response(picture: Picture, result: &'static str) -> Response {
    let cache = match picture.until {
        None => "private, max-age=7200, immutable".to_string(),
        Some(until) => format!("private, max-age={}", (until - unix_now()).max(0)),
    };
    (
        [
            (header::CONTENT_TYPE, picture.kind.mime().to_string()),
            (header::CACHE_CONTROL, cache),
        ],
        [(RESULT_HEADER, result)],
        Body::from(picture.bytes),
    )
        .into_response()
}

// ---- Routes --------------------------------------------------------------

impl RadarTiles {
    /// Nothing kept, nothing fetched, no picture handed out.
    pub fn off() -> Self {
        Self { inner: None }
    }

    /// Open `radar-tiles/` in the data folder. Without a data folder, or one
    /// that cannot be written, the routes stay off.
    pub fn open(data_dir: &FsPath, cfg_store: Arc<FileConfigStore>) -> Self {
        if !data_dir.is_dir() {
            tracing::info!("no data folder; radar tiles are not kept on this server");
            return Self::off();
        }
        match Self::with(
            data_dir,
            CACHE_CAP_BYTES,
            Source::from_catalog(),
            Transport::default(),
            Some(cfg_store),
        ) {
            Ok(tiles) => tiles,
            Err(e) => {
                tracing::warn!(error = %e, "radar tiles are not kept on this server");
                Self::off()
            }
        }
    }

    fn with(
        data_dir: &FsPath,
        cap: u64,
        sources: Vec<Source>,
        transport: Transport,
        cfg_store: Option<Arc<FileConfigStore>>,
    ) -> std::io::Result<Self> {
        let root = data_dir.join("radar-tiles");
        let now = unix_now();
        for source in &sources {
            source.restore(&root, now);
        }
        let ids: Vec<&'static str> = sources.iter().map(|s| s.id).collect();
        let store = Store::open(root, cap, &ids, |provider, frame| {
            sources
                .iter()
                .any(|s| s.id == provider && s.knows(frame, now))
        })?;
        let inner = Arc::new(Inner {
            sources,
            store,
            transport,
            cfg_store,
            keep: AtomicBool::new(true),
            keep_read_at: Mutex::new(None),
            failed_writes: AtomicU32::new(0),
        });
        inner.report_size();
        Ok(Self { inner: Some(inner) })
    }

    pub fn available(&self) -> bool {
        self.inner.is_some()
    }

    /// Old frames leave the folder also while no one opens the map.
    pub fn spawn_tidy(&self, tasks: &Tasks) {
        let Some(inner) = self.inner.clone() else {
            return;
        };
        let stale_after = TIDY_EVERY * 3;
        tasks.supervise("radar_tidy", stale_after, inner, |beat, inner| async move {
            let mut every = tokio::time::interval(TIDY_EVERY);
            loop {
                every.tick().await;
                beat.mark();
                if inner.keeping(Duration::ZERO).await {
                    inner.tidy().await;
                }
            }
        });
    }
}

pub fn router(tiles: RadarTiles) -> Router {
    Router::new()
        .route("/frames/{provider}", get(frames))
        .route("/tiles", get(status))
        .route("/tiles/{provider}/{*tile}", get(tile))
        .with_state(tiles)
}

async fn frames(
    State(tiles): State<RadarTiles>,
    Path(provider): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(inner) = &tiles.inner else {
        return not_found();
    };
    let Some(index) = inner.source(&provider) else {
        return not_found();
    };
    if !inner.serving(Duration::ZERO).await {
        return switched_off();
    }
    let source = &inner.sources[index];
    if !inner.offers(source).await {
        return not_found();
    }
    match inner.frame_list(source).await {
        Some(list) => {
            // The browser resolves the tiles' address, so it carries the
            // prefix a proxy put in front of the app.
            let base = crate::base::from_headers(&headers);
            let host = format!("{base}{TILES_PATH}/{}", source.id);
            let mut response = (
                [(header::CACHE_CONTROL, "no-store")],
                Json(list_body(&list, host)),
            )
                .into_response();
            if lock(&source.live).list_failed_at.is_some() {
                response
                    .headers_mut()
                    .insert(SOURCE_HEADER, HeaderValue::from_static("silent"));
            }
            response
        }
        None => failure(
            StatusCode::BAD_GATEWAY,
            "the radar source's frame list is unavailable",
        ),
    }
}

async fn tile(
    State(tiles): State<RadarTiles>,
    Path((provider, rest)): Path<(String, String)>,
) -> Response {
    let Some(inner) = &tiles.inner else {
        return not_found();
    };
    let Some(index) = inner.source(&provider) else {
        return not_found();
    };
    let source = &inner.sources[index];
    let Some(key) = parse_tile(source.id, &source.rules, &rest) else {
        return not_found();
    };
    if !inner.serving(SETTING_TTL).await {
        return switched_off();
    }
    let settled = {
        let live = lock(&source.live);
        live.frames
            .get(&key.frame)
            .filter(|f| f.fetchable(unix_now()))
            .map(|f| live.settled(f))
    };
    match settled {
        Some(settled) => inner.tile(index, key, settled).await,
        None => not_found(),
    }
}

/// What Settings, Radar shows. 404 where keeping tiles is not possible.
async fn status(State(tiles): State<RadarTiles>) -> Response {
    // A server without a folder for them is an answer, not an error.
    let Some(inner) = &tiles.inner else {
        return Json(json!({ "keep": false, "kept_bytes": null })).into_response();
    };
    let keep = inner.keeping(Duration::ZERO).await;
    Json(json!({ "keep": keep, "kept_bytes": inner.store.bytes() })).into_response()
}

#[cfg(test)]
#[path = "radar_tiles/http_tests.rs"]
mod tests;
