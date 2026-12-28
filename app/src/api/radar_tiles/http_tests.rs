use super::*;
use axum::body::to_bytes;
use axum::http::Request;
use tower::ServiceExt;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

const RV_LIST: &str = "/api.rainviewer.com/public/weather-maps.json";
const LW_LIST: &str = "/api.librewxr.net/public/weather-maps.json";
const TILES: &str = r"^/(tilecache\.rainviewer\.com|api\.librewxr\.net)/v2/radar/";

/// A data folder of its own, removed afterwards.
struct Folder(std::path::PathBuf);

impl Folder {
    fn new() -> Self {
        use std::sync::atomic::AtomicU32;
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "localsky-radar-tiles-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn files(&self) -> Vec<(String, u64)> {
        fn walk(dir: &FsPath, out: &mut Vec<(String, u64)>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                if entry.path().is_dir() {
                    walk(&entry.path(), out);
                } else {
                    let name = entry.path().to_string_lossy().replace('\\', "/");
                    out.push((name, entry.metadata().unwrap().len()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.0.join("radar-tiles"), &mut out);
        out.retain(|(name, _)| name.ends_with(".png"));
        out
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tiles_with(folder: &Folder, server: &MockServer, cap: u64, per_minute: usize) -> RadarTiles {
    let mut sources = Source::from_catalog();
    for source in &mut sources {
        source.rules.per_minute = per_minute;
    }
    RadarTiles::with(
        &folder.0,
        cap,
        sources,
        Transport {
            mock: Some(server.uri()),
            ..Default::default()
        },
        None,
    )
    .unwrap()
}

fn tiles(folder: &Folder, server: &MockServer) -> RadarTiles {
    tiles_with(folder, server, CACHE_CAP_BYTES, 1000)
}

fn list(host: &str, past: &[(&str, i64)], nowcast: &[(&str, i64)]) -> Value {
    let frames = |f: &[(&str, i64)]| -> Vec<Value> {
        f.iter()
            .map(|(id, ago)| json!({"time": unix_now() - ago, "path": format!("/v2/radar/{id}")}))
            .collect()
    };
    json!({
        "version": "2.0", "generated": unix_now(), "host": host,
        "radar": {"past": frames(past), "nowcast": frames(nowcast)},
        "satellite": {"infrared": []},
    })
}

async fn mount_list(server: &MockServer, at: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

fn png(bytes: usize) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(vec![7u8; bytes], "image/png")
}

async fn mount_tiles(server: &MockServer, answer: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path_regex(TILES))
        .respond_with(answer)
        .mount(server)
        .await;
}

/// A RainViewer with two observed frames and one tile answer for all.
async fn rainviewer(answer: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    mount_list(
        &server,
        RV_LIST,
        list(
            "https://tilecache.rainviewer.com",
            &[("older", 1200), ("newer", 600)],
            &[],
        ),
    )
    .await;
    mount_tiles(&server, answer).await;
    server
}

async fn asked(server: &MockServer, what: &str) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| r.url.path().to_string())
        .filter(|p| p.contains(what))
        .collect()
}

struct Answer {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .map(|v| v.to_str().unwrap())
            .unwrap_or("")
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

async fn get_with(app: Router, uri: &str, header: Option<(&str, &str)>) -> Answer {
    let mut req = Request::get(uri);
    if let Some((k, v)) = header {
        req = req.header(k, v);
    }
    let res = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    Answer {
        status: res.status().as_u16(),
        headers: res.headers().clone(),
        body: to_bytes(res.into_body(), usize::MAX).await.unwrap().into(),
    }
}

async fn ask(tiles: &RadarTiles, uri: &str) -> Answer {
    let app = Router::new().nest("/api/v1/radar", router(tiles.clone()));
    get_with(app, &format!("/api/v1/radar{uri}"), None).await
}

fn rv_tile(frame: &str, x: u32) -> String {
    format!("/tiles/rainviewer/v2/radar/{frame}/512/5/{x}/9/2/1_1.png")
}

// ---- What is refused, and costs nothing ------------------------------------

#[tokio::test]
async fn no_other_request_shape_reaches_a_provider() {
    let folder = Folder::new();
    let server = rainviewer(png(10)).await;
    let tiles = tiles(&folder, &server);
    assert_eq!(ask(&tiles, "/frames/rainviewer").await.status, 200);
    let before = server.received_requests().await.unwrap().len();
    // The one good shape, for contrast, is `rv_tile("newer", 3)`.
    for uri in [
        "/frames/nobody",
        // A WMS provider of the catalog, in both routes.
        "/frames/nowcoast",
        "/tiles/nowcoast/v2/radar/newer/512/5/3/9/2/1_1.png",
        "/tiles/nobody/v2/radar/newer/512/5/3/9/2/1_1.png",
        // Known to the server under another provider only.
        "/tiles/librewxr/v2/radar/newer/512/5/3/9/2/1_1.png",
        // A frame no list named.
        "/tiles/rainviewer/v2/radar/never/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/v2/satellite/newer/512/5/3/9/2/1_1.png",
        // Ways out of the path.
        "/tiles/rainviewer/v2/radar/../512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer/../newer/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/%2e%2e/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/%2e%2e/%2e%2e/v2/radar/newer/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer%2f..%2fnewer/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer//evil.example/v2/radar/newer/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/@evil.example/v2/radar/newer/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer@evil.example/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/https://evil.example/v2/radar/newer/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/https%3A%2F%2Fevil.example/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/v2%5Cradar%5Cnewer/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer%5C/512/5/3/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer%00/512/5/3/9/2/1_1.png",
        // Numbers out of range, or not written the way the script does.
        "/tiles/rainviewer/v2/radar/newer/512/8/3/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer/512/40/3/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer/512/5/32/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer/512/5/3/32/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer/512/5/-1/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer/512/5/+3/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer/512/5/03/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer/512/5/99999999999/9/2/1_1.png",
        // Size, color, options, extra and missing parts.
        "/tiles/rainviewer/v2/radar/newer/1024/5/3/9/2/1_1.png",
        "/tiles/rainviewer/v2/radar/newer/512/5/3/9/4/1_1.png",
        "/tiles/rainviewer/v2/radar/newer/512/5/3/9/2/0_0.png",
        "/tiles/rainviewer/v2/radar/newer/512/5/3/9/2/1_1.webp",
        "/tiles/rainviewer/v2/radar/newer/512/5/3/9/2/1_1.png/more",
        "/tiles/rainviewer/v2/radar/newer/512/5/3/9/2",
    ] {
        let status = ask(&tiles, uri).await.status;
        assert_eq!(status, 404, "{uri}");
    }
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        before,
        "nothing left the server"
    );
    assert_eq!(ask(&tiles, &rv_tile("newer", 3)).await.status, 200);
}

#[test]
fn a_list_can_only_name_its_own_providers_host() {
    let rules = radar_catalog::provider_by_id("rainviewer")
        .unwrap()
        .tiles
        .unwrap();
    assert_eq!(
        allowed_host("https://tilecache.rainviewer.com", &rules),
        Some("tilecache.rainviewer.com")
    );
    for host in [
        "http://tilecache.rainviewer.com",
        "https://api.librewxr.net",
        "https://tilecache.rainviewer.com.evil.example",
        "https://evil.example/tilecache.rainviewer.com",
        "https://tilecache.rainviewer.com@evil.example",
        "https://user@tilecache.rainviewer.com",
        "https://tilecache.rainviewer.com:8443",
        "https://tilecache.rainviewer.com/elsewhere",
        "https://tilecache.rainviewer.com?x=1",
        "https://127.0.0.1",
        "https://[::1]",
        "https://192.0.2.10",
        "https://localhost",
        "//tilecache.rainviewer.com",
        "tilecache.rainviewer.com",
        "",
    ] {
        assert_eq!(allowed_host(host, &rules), None, "{host}");
    }
}

#[tokio::test]
async fn a_list_with_another_host_makes_the_provider_unavailable() {
    let folder = Folder::new();
    let server = MockServer::start().await;
    mount_list(
        &server,
        RV_LIST,
        list("https://localhost", &[("newer", 600)], &[]),
    )
    .await;
    mount_tiles(&server, png(10)).await;
    let tiles = tiles(&folder, &server);
    assert_eq!(ask(&tiles, "/frames/rainviewer").await.status, 502);
    assert_eq!(ask(&tiles, &rv_tile("newer", 3)).await.status, 404);
    // The failure is remembered: a second look asks nothing.
    assert_eq!(ask(&tiles, "/frames/rainviewer").await.status, 502);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn off_hands_out_no_picture_and_says_so() {
    let off = RadarTiles::off();
    assert!(!off.available());
    for uri in ["/frames/rainviewer", &rv_tile("newer", 3)] {
        assert_eq!(ask(&off, uri).await.status, 404, "{uri}");
    }
    let status = ask(&off, "/tiles").await;
    assert_eq!(status.status, 200);
    assert_eq!(status.json(), json!({"keep": false, "kept_bytes": null}));
}

// ---- One fetch, every device -----------------------------------------------

#[tokio::test]
async fn a_second_open_of_the_same_view_costs_the_provider_nothing() {
    let folder = Folder::new();
    let server = rainviewer(png(300).insert_header("cache-control", "max-age=172800")).await;
    let tiles = tiles(&folder, &server);
    let open = |tiles: RadarTiles| async move {
        let mut results = Vec::new();
        assert_eq!(ask(&tiles, "/frames/rainviewer").await.status, 200);
        for (frame, cache) in [
            ("older", "private, max-age=7200, immutable"),
            // The newest one is still the provider's to redraw.
            ("newer", "private, max-age=900"),
        ] {
            for x in 0..4 {
                let got = ask(&tiles, &rv_tile(frame, x)).await;
                assert_eq!(got.status, 200);
                assert_eq!(got.body, vec![7u8; 300]);
                assert_eq!(got.header("content-type"), "image/png");
                // The clock may have moved on by a few seconds.
                let same = (0..60).any(|s| {
                    got.header("cache-control") == cache.replace("=900", &format!("={}", 900 - s))
                });
                assert!(same, "{frame}: {}", got.header("cache-control"));
                results.push(got.header(RESULT_HEADER).to_string());
            }
        }
        results
    };
    assert_eq!(open(tiles.clone()).await, ["miss"; 8]);
    let first = server.received_requests().await.unwrap().len();
    assert_eq!(first, 9, "one list and eight tiles");
    assert_eq!(
        asked(&server, "tilecache").await[0],
        "/tilecache.rainviewer.com/v2/radar/older/512/5/0/9/2/1_1.png"
    );
    assert_eq!(open(tiles).await, ["hit"; 8]);
    assert_eq!(server.received_requests().await.unwrap().len(), first);

    // Nor does the first open after a restart, but for the list.
    let restarted = super::tests::tiles(&folder, &server);
    assert_eq!(open(restarted).await, ["hit"; 8]);
    assert_eq!(asked(&server, "tilecache").await.len(), 8);
}

#[tokio::test]
async fn twenty_requests_at_once_are_one_fetch() {
    let folder = Folder::new();
    let server = rainviewer(png(300).set_delay(Duration::from_millis(300))).await;
    let tiles = tiles(&folder, &server);
    ask(&tiles, "/frames/rainviewer").await;
    let uri = rv_tile("newer", 3);
    let answers = futures::future::join_all((0..20).map(|_| ask(&tiles, &uri))).await;
    assert!(answers.iter().all(|a| a.status == 200));
    let misses = answers
        .iter()
        .filter(|a| a.header(RESULT_HEADER) == "miss")
        .count();
    assert_eq!(misses, 1);
    assert_eq!(asked(&server, "tilecache").await.len(), 1);
}

#[tokio::test]
async fn a_burst_of_twenty_tiles_looks_the_name_up_once_and_waits_for_the_connection() {
    /// Holds every answer back, and says when each request came in.
    struct Slow(Arc<Mutex<Vec<Instant>>>);
    const ANSWER: Duration = Duration::from_millis(500);
    impl wiremock::Respond for Slow {
        fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
            lock(&self.0).push(Instant::now());
            png(300).set_delay(ANSWER)
        }
    }
    let folder = Folder::new();
    let server = MockServer::start().await;
    mount_list(
        &server,
        RV_LIST,
        list(
            "https://tilecache.rainviewer.com",
            &[("older", 1200), ("newer", 600)],
            &[],
        ),
    )
    .await;
    let came = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("GET"))
        .and(path_regex(TILES))
        .respond_with(Slow(came.clone()))
        .mount(&server)
        .await;
    let tiles = tiles(&folder, &server);
    ask(&tiles, "/frames/rainviewer").await;
    for frame in ["older", "newer"] {
        let uris: Vec<String> = (0..20).map(|x| rv_tile(frame, x)).collect();
        let answers = futures::future::join_all(uris.iter().map(|uri| ask(&tiles, uri))).await;
        assert!(answers.iter().all(|a| a.status == 200));
    }
    // One client for the list's host and one for the tiles', for both bursts.
    let transport = &tiles.inner.as_ref().unwrap().transport;
    assert_eq!(
        *lock(&transport.built),
        ["api.rainviewer.com", "tilecache.rainviewer.com"]
    );
    // The first burst had no connection yet: its first request went out
    // alone, the other nineteen once that one was answered. The second burst
    // had one, and waited for nothing.
    let came = lock(&came);
    assert_eq!(came.len(), 40);
    assert!(came[1] - came[0] >= ANSWER, "{:?}", came[1] - came[0]);
    assert!(came[19] - came[1] < ANSWER, "{:?}", came[19] - came[1]);
    assert!(came[39] - came[20] < ANSWER, "{:?}", came[39] - came[20]);
}

#[tokio::test]
async fn a_name_lookup_that_hangs_ends_for_the_whole_burst_at_once() {
    let folder = Folder::new();
    let server = rainviewer(png(300)).await;
    let tiles = RadarTiles::with(
        &folder.0,
        CACHE_CAP_BYTES,
        Source::from_catalog(),
        Transport {
            mock: Some(server.uri()),
            dead_name: Some("tilecache.rainviewer.com"),
            ..Default::default()
        },
        None,
    )
    .unwrap();
    ask(&tiles, "/frames/rainviewer").await;
    let started = Instant::now();
    let uris: Vec<String> = (0..20).map(|x| rv_tile("newer", x)).collect();
    let answers = futures::future::join_all(uris.iter().map(|uri| ask(&tiles, uri))).await;
    assert!(answers.iter().all(|a| a.status == 502));
    let took = started.elapsed();
    assert!(took >= LOOKUP_TIMEOUT, "{took:?}");
    assert!(
        took < LOOKUP_TIMEOUT * 2,
        "one lookup for all, not one after the other: {took:?}"
    );
    let transport = &tiles.inner.as_ref().unwrap().transport;
    assert_eq!(
        *lock(&transport.built),
        ["api.rainviewer.com", "tilecache.rainviewer.com"]
    );
    assert_eq!(asked(&server, "tilecache").await, Vec::<String>::new());
}

#[tokio::test]
async fn the_list_points_at_this_server_under_any_prefix_and_is_kept_a_minute() {
    let folder = Folder::new();
    let server = rainviewer(png(10)).await;
    let tiles = tiles(&folder, &server);
    let plain = ask(&tiles, "/frames/rainviewer").await;
    let body = plain.json();
    assert_eq!(body["host"], "/api/v1/radar/tiles/rainviewer");
    assert_eq!(body["radar"]["past"][1]["path"], "/v2/radar/newer");
    assert_eq!(body["radar"]["nowcast"], json!([]));
    assert_eq!(plain.header("cache-control"), "no-store");
    let app = Router::new().nest("/api/v1/radar", router(tiles));
    let behind = get_with(
        app,
        "/api/v1/radar/frames/rainviewer",
        Some(("x-ingress-path", "/api/hassio_ingress/abc")),
    )
    .await;
    assert_eq!(
        behind.json()["host"],
        "/api/hassio_ingress/abc/api/v1/radar/tiles/rainviewer"
    );
    assert_eq!(asked(&server, "weather-maps").await.len(), 1);
}

// ---- The budget ------------------------------------------------------------

#[tokio::test]
async fn an_empty_budget_answers_429_while_kept_tiles_still_serve() {
    let folder = Folder::new();
    let server = rainviewer(png(300)).await;
    let tiles = tiles_with(&folder, &server, CACHE_CAP_BYTES, 3);
    ask(&tiles, "/frames/rainviewer").await;
    for x in 0..3 {
        assert_eq!(ask(&tiles, &rv_tile("newer", x)).await.status, 200);
    }
    let over = ask(&tiles, &rv_tile("newer", 3)).await;
    assert_eq!(over.status, 429);
    let wait: u64 = over.header("retry-after").parse().unwrap();
    assert!((1..=61).contains(&wait), "{wait}");
    assert_eq!(over.header("cache-control"), "no-store");
    assert_eq!(asked(&server, "tilecache").await.len(), 3);
    assert_eq!(ask(&tiles, &rv_tile("newer", 1)).await.status, 200);
}

#[tokio::test]
async fn a_providers_429_is_passed_on_and_stops_every_fetch() {
    let folder = Folder::new();
    let server = rainviewer(ResponseTemplate::new(429).insert_header("retry-after", "25")).await;
    let tiles = tiles(&folder, &server);
    ask(&tiles, "/frames/rainviewer").await;
    let first = ask(&tiles, &rv_tile("newer", 3)).await;
    assert_eq!((first.status, first.header("retry-after")), (429, "25"));
    let other = ask(&tiles, &rv_tile("older", 4)).await;
    assert_eq!(other.status, 429);
    let wait: u64 = other.header("retry-after").parse().unwrap();
    assert!((24..=26).contains(&wait), "{wait}");
    assert_eq!(asked(&server, "tilecache").await.len(), 1);
}

// ---- Refusals, errors, odd answers -----------------------------------------

#[tokio::test]
async fn a_missing_or_broken_tile_is_not_asked_for_again_at_once() {
    for (answer, status) in [
        (ResponseTemplate::new(404), 404),
        (png(0), 404),
        (ResponseTemplate::new(500), 502),
        (
            ResponseTemplate::new(200).set_body_raw("<svg/>", "image/svg+xml"),
            502,
        ),
        (
            ResponseTemplate::new(200).set_body_raw("sign in", "text/html"),
            502,
        ),
        (png(MAX_BODY_BYTES + 1), 502),
    ] {
        let folder = Folder::new();
        let server = rainviewer(answer).await;
        let tiles = tiles(&folder, &server);
        ask(&tiles, "/frames/rainviewer").await;
        for _ in 0..2 {
            assert_eq!(ask(&tiles, &rv_tile("newer", 3)).await.status, status);
        }
        assert_eq!(asked(&server, "tilecache").await.len(), 1);
        assert_eq!(folder.files(), []);
    }
}

#[tokio::test]
async fn a_redirect_is_refused_not_followed() {
    let folder = Folder::new();
    // It points at a picture that is there to be had.
    let elsewhere = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(png(300))
        .mount(&elsewhere)
        .await;
    let to = format!("{}/a.png", elsewhere.uri());
    let server =
        rainviewer(ResponseTemplate::new(302).insert_header("location", to.as_str())).await;
    let tiles = tiles(&folder, &server);
    ask(&tiles, "/frames/rainviewer").await;
    for _ in 0..2 {
        assert_eq!(ask(&tiles, &rv_tile("older", 3)).await.status, 502);
    }
    assert_eq!(asked(&server, "tilecache").await.len(), 1);
    assert_eq!(elsewhere.received_requests().await.unwrap().len(), 0);
    assert_eq!(folder.files(), []);
}

// ---- A frame list that does not come ---------------------------------------

/// Make the last list a minute old, and forget a failure since.
fn list_is_due(tiles: &RadarTiles, id: &str) {
    let inner = tiles.inner.as_ref().unwrap();
    let mut live = lock(&inner.sources[inner.source(id).unwrap()].live);
    if let Some((at, _)) = &mut live.list {
        *at = Instant::now() - LIST_TTL;
    }
    live.list_failed_at = None;
}

#[tokio::test]
async fn a_failed_refresh_serves_the_last_good_list() {
    for answer in [
        ResponseTemplate::new(500),
        ResponseTemplate::new(200).set_body_raw("sign in", "text/html"),
        ResponseTemplate::new(200).set_body_json(json!({"error": "busy"})),
        // Longer than the map waits for its list.
        ResponseTemplate::new(200).set_delay(LIST_TIMEOUT + Duration::from_secs(4)),
    ] {
        let folder = Folder::new();
        let server = rainviewer(png(300)).await;
        let tiles = tiles(&folder, &server);
        let good = ask(&tiles, "/frames/rainviewer").await;
        assert_eq!((good.status, good.header(SOURCE_HEADER)), (200, ""));

        server.reset().await;
        Mock::given(method("GET"))
            .and(path(RV_LIST))
            .respond_with(answer)
            .mount(&server)
            .await;
        mount_tiles(&server, png(300)).await;
        list_is_due(&tiles, "rainviewer");
        let started = Instant::now();
        // The second look falls into the failure memory: the same list, and
        // the source is not asked again.
        for _ in 0..2 {
            let kept = ask(&tiles, "/frames/rainviewer").await;
            assert_eq!((kept.status, &kept.body), (200, &good.body));
            // The map can say that the source does not answer.
            assert_eq!(kept.header(SOURCE_HEADER), "silent");
        }
        assert!(started.elapsed() < Duration::from_secs(8));
        assert_eq!(asked(&server, "weather-maps").await.len(), 1);
        // A tile that was never fetched can still be had.
        assert_eq!(ask(&tiles, &rv_tile("older", 7)).await.status, 200);

        // Past the failure memory the source is asked again, and a list it
        // gives then takes over.
        server.reset().await;
        mount_list(
            &server,
            RV_LIST,
            list("https://tilecache.rainviewer.com", &[("next", 60)], &[]),
        )
        .await;
        list_is_due(&tiles, "rainviewer");
        let fresh = ask(&tiles, "/frames/rainviewer").await;
        assert_eq!(fresh.json()["radar"]["past"][0]["path"], "/v2/radar/next");
        assert_eq!(fresh.header(SOURCE_HEADER), "");
    }
}

#[tokio::test]
async fn a_list_that_turns_to_another_host_ends_the_kept_one() {
    let folder = Folder::new();
    let server = rainviewer(png(300)).await;
    let tiles = tiles(&folder, &server);
    assert_eq!(ask(&tiles, "/frames/rainviewer").await.status, 200);
    server.reset().await;
    mount_list(
        &server,
        RV_LIST,
        list("https://evil.example", &[("newer", 600)], &[]),
    )
    .await;
    mount_tiles(&server, png(300)).await;
    list_is_due(&tiles, "rainviewer");
    assert_eq!(ask(&tiles, "/frames/rainviewer").await.status, 502);
    assert_eq!(ask(&tiles, &rv_tile("older", 3)).await.status, 502);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_429_on_the_list_stops_every_fetch_from_that_provider() {
    let folder = Folder::new();
    let server = rainviewer(png(300)).await;
    let tiles = tiles(&folder, &server);
    let good = ask(&tiles, "/frames/rainviewer").await;
    assert_eq!(ask(&tiles, &rv_tile("older", 1)).await.status, 200);

    server.reset().await;
    Mock::given(method("GET"))
        .and(path(RV_LIST))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "90"))
        .mount(&server)
        .await;
    mount_tiles(&server, png(300)).await;
    list_is_due(&tiles, "rainviewer");
    assert_eq!(ask(&tiles, "/frames/rainviewer").await.body, good.body);
    // No tile is fetched, for as long as the provider said. Kept ones serve.
    let refused = ask(&tiles, &rv_tile("older", 2)).await;
    assert_eq!(refused.status, 429);
    let wait: u64 = refused.header("retry-after").parse().unwrap();
    assert!((85..=91).contains(&wait), "{wait}");
    assert_eq!(ask(&tiles, &rv_tile("older", 1)).await.status, 200);
    // Nor is the list, once the ten seconds of a failure are over.
    list_is_due(&tiles, "rainviewer");
    assert_eq!(ask(&tiles, "/frames/rainviewer").await.body, good.body);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_tiles_429_holds_back_the_list_too() {
    let folder = Folder::new();
    let server = rainviewer(ResponseTemplate::new(429).insert_header("retry-after", "90")).await;
    let tiles = tiles(&folder, &server);
    ask(&tiles, "/frames/rainviewer").await;
    assert_eq!(ask(&tiles, &rv_tile("older", 1)).await.status, 429);
    list_is_due(&tiles, "rainviewer");
    assert_eq!(ask(&tiles, "/frames/rainviewer").await.status, 200);
    assert_eq!(asked(&server, "weather-maps").await.len(), 1);
}

// ---- Pictures that can still change ----------------------------------------

#[test]
fn only_an_observed_frame_with_a_long_life_is_final() {
    let until = |settled, value: Option<&'static str>, age: Option<&'static str>| {
        let mut headers = HeaderMap::new();
        if let Some(v) = value {
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(v));
        }
        if let Some(v) = age {
            headers.insert(header::AGE, HeaderValue::from_static(v));
        }
        fresh_until(settled, &headers, 1000)
    };
    // The headers both providers sent on 2026-12-24.
    assert_eq!(until(true, Some("max-age=172800"), None), None);
    assert_eq!(
        until(true, Some("public, max-age=7200"), Some("2537")),
        None
    );
    assert_eq!(until(true, Some("public, max-age=300"), None), Some(1300));
    assert_eq!(
        until(false, Some("public, max-age=300"), Some("100")),
        Some(1200)
    );
    assert_eq!(until(true, None, None), None);
    assert_eq!(until(false, None, None), Some(1300));
    assert_eq!(until(false, Some("max-age=172800"), None), Some(1900));
    assert_eq!(until(false, Some("max-age=300"), Some("900")), Some(1030));
    // The names have no fixed letter case, and a picture that must not be
    // kept is not final either.
    assert_eq!(until(true, Some("Public, Max-Age=300"), None), Some(1300));
    assert_eq!(until(true, Some("MAX-AGE=7200"), None), None);
    assert_eq!(until(true, Some("no-store"), None), Some(1300));
    assert_eq!(until(true, Some("No-Cache"), None), Some(1300));
    assert_eq!(
        until(true, Some("no-cache, max-age=172800"), None),
        Some(1300)
    );
}

#[tokio::test]
async fn the_newest_observed_frame_is_never_final() {
    for (value, longest) in [
        (None, UNFINISHED_AGE_S),
        (Some("no-cache"), UNFINISHED_AGE_S),
        (Some("no-store"), UNFINISHED_AGE_S),
        (Some("Public, Max-Age=300"), 300),
        (Some("Public, Max-Age=7200"), UNFINISHED_MAX_S),
        (Some("max-age=172800"), UNFINISHED_MAX_S),
    ] {
        let folder = Folder::new();
        let answer = match value {
            Some(v) => png(300).insert_header("cache-control", v),
            None => png(300),
        };
        let server = rainviewer(answer).await;
        let tiles = tiles(&folder, &server);
        ask(&tiles, "/frames/rainviewer").await;
        let newest = ask(&tiles, &rv_tile("newer", 3)).await;
        let age: i64 = newest
            .header("cache-control")
            .strip_prefix("private, max-age=")
            .and_then(|age| age.parse().ok())
            .unwrap_or_else(|| panic!("{value:?}: {}", newest.header("cache-control")));
        assert!((longest - 60..=longest).contains(&age), "{value:?}: {age}");
        // Its end is in the file's name, so it holds after a restart too.
        assert!(folder.files()[0].0.contains("512-5-3-9~"), "{value:?}");

        // Once a newer frame is out, the same frame is settled.
        server.reset().await;
        mount_list(
            &server,
            RV_LIST,
            list(
                "https://tilecache.rainviewer.com",
                &[("newer", 660), ("newest", 60)],
                &[],
            ),
        )
        .await;
        mount_tiles(
            &server,
            png(300).insert_header("cache-control", "max-age=172800"),
        )
        .await;
        list_is_due(&tiles, "rainviewer");
        ask(&tiles, "/frames/rainviewer").await;
        let settled = ask(&tiles, &rv_tile("newer", 4)).await;
        assert!(settled.header("cache-control").ends_with("immutable"));
    }
}

#[tokio::test]
async fn a_forecast_picture_is_dropped_when_its_frame_is_observed() {
    let folder = Folder::new();
    let server = MockServer::start().await;
    let host = "https://api.librewxr.net";
    mount_list(
        &server,
        LW_LIST,
        list(host, &[("100", 600)], &[("200", -60)]),
    )
    .await;
    mount_tiles(
        &server,
        png(300).insert_header("cache-control", "public, max-age=300"),
    )
    .await;
    let tiles = tiles(&folder, &server);
    let uri = "/tiles/librewxr/v2/radar/200/512/5/3/9/2/1_1.png";
    ask(&tiles, "/frames/librewxr").await;
    let forecast = ask(&tiles, uri).await;
    let age: i64 = forecast
        .header("cache-control")
        .strip_prefix("private, max-age=")
        .unwrap()
        .parse()
        .unwrap();
    assert!((298..=300).contains(&age), "{age}");
    assert_eq!(ask(&tiles, uri).await.header(RESULT_HEADER), "hit");

    // Twenty minutes on: the same path is an observed frame, another picture.
    server.reset().await;
    mount_list(
        &server,
        LW_LIST,
        list(
            host,
            &[("100", 1800), ("200", 1140), ("250", 540)],
            &[("300", -60)],
        ),
    )
    .await;
    mount_tiles(
        &server,
        png(500).insert_header("cache-control", "public, max-age=7200"),
    )
    .await;
    let inner = tiles.inner.clone().unwrap();
    lock(&inner.sources[inner.source("librewxr").unwrap()].live).list = None;
    ask(&tiles, "/frames/librewxr").await;
    assert_eq!(folder.files(), []);
    let observed = ask(&tiles, uri).await;
    assert_eq!(observed.body.len(), 500);
    assert!(observed.header("cache-control").ends_with("immutable"));
}

#[tokio::test]
async fn a_picture_past_its_time_serves_only_when_no_newer_one_can_be_had() {
    let folder = Folder::new();
    let server = MockServer::start().await;
    mount_tiles(&server, ResponseTemplate::new(500)).await;
    mount_list(
        &server,
        LW_LIST,
        list("https://api.librewxr.net", &[("100", 600)], &[("200", -60)]),
    )
    .await;
    let tiles = tiles(&folder, &server);
    ask(&tiles, "/frames/librewxr").await;
    let key = TileKey {
        provider: "librewxr",
        frame: "200".into(),
        size: 512,
        z: 5,
        x: 3,
        y: 9,
    };
    let old = Picture {
        bytes: vec![1u8; 20].into(),
        kind: ImageKind::Png,
        until: Some(unix_now() - 5),
    };
    let inner = tiles.inner.clone().unwrap();
    inner.store.put(&key, &old).await.unwrap();
    let got = ask(&tiles, "/tiles/librewxr/v2/radar/200/512/5/3/9/2/1_1.png").await;
    assert_eq!((got.status, got.body.len()), (200, 20));
    assert_eq!(asked(&server, "v2/radar").await.len(), 1);
}

// ---- The folder ------------------------------------------------------------

#[tokio::test]
async fn the_folder_stays_under_its_cap_and_the_least_used_go_first() {
    let folder = Folder::new();
    let server = rainviewer(png(4096)).await;
    // Ten tiles of one block each.
    let cap = 10 * 4096;
    let tiles = tiles_with(&folder, &server, cap, 1000);
    ask(&tiles, "/frames/rainviewer").await;
    for x in 0..10 {
        ask(&tiles, &rv_tile("older", x)).await;
    }
    // Tile 0 is looked at again; tiles 1 and 2 are now the oldest.
    ask(&tiles, &rv_tile("older", 0)).await;
    ask(&tiles, &rv_tile("older", 10)).await;
    let inner = tiles.inner.clone().unwrap();
    assert_eq!(inner.store.bytes(), 9 * 4096);
    let files = folder.files();
    assert_eq!(files.iter().map(|(_, len)| len).sum::<u64>(), 9 * 4096);
    let has = |x: u32| {
        files
            .iter()
            .any(|(name, _)| name.ends_with(&format!("512-5-{x}-9.png")))
    };
    assert!(has(0) && !has(1) && !has(2) && has(3) && has(10));
    assert_eq!(ask(&tiles, "/tiles").await.json()["kept_bytes"], 9 * 4096);
}

#[tokio::test]
async fn at_start_tiles_of_unknown_frames_and_half_written_files_go() {
    let folder = Folder::new();
    let server = rainviewer(png(300)).await;
    let running = tiles(&folder, &server);
    ask(&running, "/frames/rainviewer").await;
    ask(&running, &rv_tile("older", 3)).await;
    let root = folder.0.join("radar-tiles/rainviewer");
    std::fs::create_dir_all(root.join("long-gone")).unwrap();
    std::fs::write(root.join("long-gone/512-5-3-9.png"), b"x").unwrap();
    std::fs::write(root.join("older/512-5-4-9.png"), b"").unwrap();
    std::fs::write(root.join("older/512-5-5-9.part"), b"half").unwrap();
    let restarted = tiles(&folder, &server);
    let files = folder.files();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].0.ends_with("rainviewer/older/512-5-3-9.png"));
    assert!(!root.join("older/512-5-5-9.part").exists());
    assert_eq!(restarted.inner.unwrap().store.bytes(), 4096);
}

#[tokio::test]
async fn a_tile_that_cannot_be_read_goes_with_its_file() {
    let folder = Folder::new();
    let server = rainviewer(png(300)).await;
    let tiles = tiles(&folder, &server);
    ask(&tiles, "/frames/rainviewer").await;
    for frame in ["older", "newer"] {
        ask(&tiles, &rv_tile(frame, 3)).await;
        let files = folder.files();
        assert_eq!(files.len(), 1, "{files:?}");
        std::fs::write(&files[0].0, b"").unwrap();
        let key = TileKey {
            provider: "rainviewer",
            frame: frame.into(),
            size: 512,
            z: 5,
            x: 3,
            y: 9,
        };
        let store = &tiles.inner.as_ref().unwrap().store;
        assert!(store.read(&key, unix_now(), false).await.is_none());
        assert_eq!(store.bytes(), 0);
        assert_eq!(folder.files(), [], "{frame}: the empty file is gone");
    }
}

#[test]
fn a_frame_is_kept_for_an_hour_after_it_leaves_the_list() {
    let frame = Frame {
        time: 0,
        past: true,
        last_listed: 7200,
    };
    assert!(frame.kept(7200 + 3599));
    assert!(!frame.kept(7200 + 3600));
    // No one asked for the list since: the frame's own time decides.
    let idle = Frame {
        last_listed: 600,
        ..frame
    };
    assert!(idle.kept(10_799));
    assert!(!idle.kept(10_800));
    assert!(idle.fetchable(600 + 10_799));
    assert!(!idle.fetchable(600 + 10_800));
}

#[tokio::test]
async fn the_owners_switch_stops_the_routes_and_empties_the_folder() {
    let folder = Folder::new();
    let server = rainviewer(png(300)).await;
    let store = Arc::new(FileConfigStore::new(folder.0.join("localsky.toml")));
    let mut cfg = crate::config::Config::default();
    store.save(&cfg).await.unwrap();
    let tiles = RadarTiles::with(
        &folder.0,
        CACHE_CAP_BYTES,
        Source::from_catalog(),
        Transport {
            mock: Some(server.uri()),
            ..Default::default()
        },
        Some(store.clone()),
    )
    .unwrap();
    ask(&tiles, "/frames/rainviewer").await;
    ask(&tiles, &rv_tile("newer", 3)).await;
    assert_eq!(
        ask(&tiles, "/tiles").await.json(),
        json!({"keep": true, "kept_bytes": 4096})
    );
    cfg.ui.radar.keep_tiles = false;
    store.save(&cfg).await.unwrap();
    assert_eq!(
        ask(&tiles, "/tiles").await.json(),
        json!({"keep": false, "kept_bytes": 0})
    );
    assert_eq!(folder.files(), []);
    let before = server.received_requests().await.unwrap().len();
    for uri in ["/frames/rainviewer", &rv_tile("newer", 3)] {
        let off = ask(&tiles, uri).await;
        // A map that is open asks the source at once.
        assert_eq!((off.status, off.header(RESULT_HEADER)), (404, "off"));
    }
    assert_eq!(server.received_requests().await.unwrap().len(), before);
}

#[tokio::test]
async fn a_folder_that_stops_taking_writes_turns_the_routes_off_until_it_takes_them_again() {
    use tracing_subscriber::prelude::*;
    let folder = Folder::new();
    let server = rainviewer(png(300).insert_header("cache-control", "max-age=172800")).await;
    let tiles = tiles(&folder, &server);
    let app = Router::new()
        .nest("/api/v1/radar", router(tiles.clone()))
        .layer(axum::middleware::from_fn(
            crate::api::error_boundary::envelope,
        ));
    let look = |uri: String| {
        let app = app.clone();
        async move { get_with(app, &format!("/api/v1/radar{uri}"), None).await }
    };
    let frames = || "/frames/rainviewer".to_string();
    look(frames()).await;
    assert_eq!(look(rv_tile("older", 0)).await.status, 200);

    let (layer, ring) = crate::logring::layer();
    let only_ours = tracing_subscriber::filter::filter_fn(|meta| {
        *meta.level() <= tracing::Level::INFO && meta.target().starts_with("localsky")
    });
    let _listening = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(layer.with_filter(only_ours)),
    );
    let _second = tracing::dispatcher::Dispatch::new(tracing_subscriber::registry());

    // A file where the folder was: every write fails, for root as well.
    let (root, aside) = (folder.0.join("radar-tiles"), folder.0.join("aside"));
    std::fs::rename(&root, &aside).unwrap();
    std::fs::write(&root, b"").unwrap();
    // What was fetched is still shown, and one failure alone changes nothing.
    for x in 1..=FAILED_WRITES {
        assert_eq!(ring.recent(500), Vec::<String>::new());
        assert_eq!(look(rv_tile("older", x)).await.status, 200);
    }
    let sent = server.received_requests().await.unwrap().len();
    for uri in (0..30).map(|x| rv_tile("older", x)).chain([frames()]) {
        let off = look(uri).await;
        assert_eq!((off.status, off.header(RESULT_HEADER)), (404, "off"));
    }
    // Trying the folder again costs the source nothing either, and Settings
    // keeps its switch.
    let inner = tiles.inner.clone().unwrap();
    inner.tidy().await;
    assert_eq!(look(frames()).await.status, 404);
    assert_eq!(look("/tiles".to_string()).await.json()["keep"], true);
    assert_eq!(server.received_requests().await.unwrap().len(), sent);
    let lines = ring.recent(500);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("does not take radar pictures"));

    std::fs::remove_file(&root).unwrap();
    std::fs::rename(&aside, &root).unwrap();
    inner.tidy().await;
    assert_eq!(look(frames()).await.status, 200);
    assert_eq!(look(rv_tile("older", 0)).await.header(RESULT_HEADER), "hit");
    assert_eq!(
        look(rv_tile("older", 9)).await.header(RESULT_HEADER),
        "miss"
    );
    assert_eq!(look(rv_tile("older", 9)).await.header(RESULT_HEADER), "hit");
    let lines = ring.recent(500);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].contains("takes radar pictures again"));
    assert!(!root.join("write-test.part").exists());
}

#[test]
fn a_folder_that_is_not_there_leaves_the_routes_off() {
    let folder = Folder::new();
    let missing = folder.0.join("no-such-data");
    let store = Arc::new(FileConfigStore::new(folder.0.join("localsky.toml")));
    assert!(!RadarTiles::open(&missing, store).available());
    assert!(!missing.exists());
}

// ---- Access ----------------------------------------------------------------

#[tokio::test]
async fn signed_out_is_refused_like_the_other_radar_routes() {
    let folder = Folder::new();
    let server = rainviewer(png(300)).await;
    let tiles = tiles(&folder, &server);
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::persistence::run_migrations(&mut conn).unwrap();
    let auth = crate::auth::AuthStore::new(Arc::new(tokio::sync::Mutex::new(conn)));
    let runtime = Arc::new(crate::auth::AuthRuntime::new(auth));
    runtime
        .policy
        .store(Arc::new(crate::auth::middleware::AuthPolicy {
            required: true,
            session_ttl_days: 30,
            trusted: vec![],
            trusted_proxies: vec![],
            trusted_origins: vec![],
            proxy_auth_header: None,
            proxy_auth_allow: vec![],
        }));
    let app = Router::new()
        .nest(
            "/api/v1/radar",
            router(tiles).merge(crate::api::precip::router(
                crate::api::precip::PrecipState::new(None, None),
            )),
        )
        .layer(axum::middleware::from_fn_with_state(
            runtime,
            crate::auth::middleware::enforce,
        ));
    let precip = get_with(app.clone(), "/api/v1/radar/precip?bbox=0,0,1,1", None).await;
    assert_eq!(precip.status, 401);
    for uri in ["/frames/rainviewer", "/tiles", &rv_tile("newer", 3)] {
        let got = get_with(app.clone(), &format!("/api/v1/radar{uri}"), None).await;
        assert_eq!((got.status, &got.body), (401, &precip.body), "{uri}");
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 0);
}

#[tokio::test]
async fn with_sign_in_off_a_public_address_gets_no_picture() {
    use crate::auth::middleware::{enforce, enforce_no_store, NoStoreGate};
    let folder = Folder::new();
    let server = rainviewer(png(300)).await;
    let tiles = tiles(&folder, &server);
    let routes = || Router::new().nest("/api/v1/radar", router(tiles.clone()));
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::persistence::run_migrations(&mut conn).unwrap();
    let auth = crate::auth::AuthStore::new(Arc::new(tokio::sync::Mutex::new(conn)));
    // Its policy is the shipped default: sign-in off.
    let runtime = Arc::new(crate::auth::AuthRuntime::new(auth));
    let apps = [
        routes().layer(axum::middleware::from_fn_with_state(runtime, enforce)),
        routes().layer(axum::middleware::from_fn_with_state(
            Arc::new(NoStoreGate::new()),
            enforce_no_store,
        )),
    ];
    let from = |app: &Router, peer: &str, uri: &str| {
        let mut req = Request::get(format!("/api/v1/radar{uri}"))
            .body(Body::empty())
            .unwrap();
        let peer = std::net::SocketAddr::new(peer.parse().unwrap(), 40000);
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo(peer));
        app.clone().oneshot(req)
    };
    let tile = rv_tile("older", 3);
    let uris = ["/frames/rainviewer", "/tiles", tile.as_str()];
    for app in &apps {
        for uri in uris {
            let status = from(app, "203.0.113.5", uri).await.unwrap().status();
            assert_eq!(status, 401, "{uri}");
        }
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 0);
    for app in &apps {
        for uri in uris {
            let status = from(app, "10.0.0.50", uri).await.unwrap().status();
            assert_eq!(status, 200, "{uri}");
        }
    }
}

// ---- The log ---------------------------------------------------------------

#[tokio::test]
async fn a_refused_tile_adds_no_line_to_the_log_ring() {
    use tracing_subscriber::prelude::*;
    let folder = Folder::new();
    let server = rainviewer(png(300)).await;
    let tiles = tiles_with(&folder, &server, CACHE_CAP_BYTES, 1);
    let behind_the_boundary = |tiles: &RadarTiles| {
        Router::new()
            .nest("/api/v1/radar", router(tiles.clone()))
            .layer(axum::middleware::from_fn(
                crate::api::error_boundary::envelope,
            ))
    };
    let app = behind_the_boundary(&tiles);
    let off = behind_the_boundary(&RadarTiles::off());
    let uri = |rest: &str| format!("/api/v1/radar{rest}");
    ask(&tiles, "/frames/rainviewer").await;
    ask(&tiles, &rv_tile("older", 1)).await;

    let (layer, ring) = crate::logring::layer();
    let _listening = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
    // While only one subscriber exists, a test on another thread that reaches
    // the boundary's log line first settles for all that nobody listens.
    let _second = tracing::dispatcher::Dispatch::new(tracing_subscriber::registry());
    let refused = get_with(app.clone(), &uri(&rv_tile("older", 2)), None).await;
    assert_eq!(refused.status, 429);
    // A server that keeps no pictures says so; that is an answer, not an error.
    assert_eq!(
        get_with(off.clone(), &uri("/tiles"), None).await.status,
        200
    );
    assert_eq!(ring.recent(500), Vec::<String>::new());

    // Every other refusal logs as before, also on these routes.
    for (app, uri) in [
        (&app, uri("/frames/nobody")),
        (&app, uri(&rv_tile("never", 2))),
        (&off, uri(&rv_tile("older", 1))),
    ] {
        let before = ring.recent(500).len();
        assert_eq!(get_with(app.clone(), &uri, None).await.status, 404);
        let lines = ring.recent(500);
        assert_eq!(lines.len(), before + 1, "{uri}: {lines:?}");
        assert!(lines[before].contains("API request failed"), "{lines:?}");
    }
}

// ---- The source drawn here -------------------------------------------------

use super::bom::samples;
use super::fake_ftp::{Fake, Manner};

const SYDNEY: (f64, f64) = (-33.87, 151.21);

/// This server with a home, and the Bureau's stood in for by `fake`.
async fn australian(folder: &Folder, fake: &Fake, home: (f64, f64)) -> RadarTiles {
    let config = Arc::new(FileConfigStore::new(folder.0.join("localsky.toml")));
    let mut cfg = crate::config::Config::default();
    cfg.deployment.location.lat = home.0;
    cfg.deployment.location.lon = home.1;
    config.save(&cfg).await.unwrap();
    let mut sources = Source::from_catalog();
    for bureau in sources.iter_mut().filter_map(|s| s.bureau.as_mut()) {
        bureau.ftp.stand_in = Some(fake.address);
    }
    let transport = Transport::default();
    RadarTiles::with(&folder.0, CACHE_CAP_BYTES, sources, transport, Some(config)).unwrap()
}

/// The last two hours of Sydney's radar and Wollongong's, each with one step
/// of rain all over.
async fn bureau(manner: Manner) -> Fake {
    let fake = Fake::start(manner).await;
    for (product, step) in [(712, 8), (32, 12)] {
        let picture = samples::picture(|_, _| step);
        for name in samples::names(product, unix_now()) {
            fake.put(&name, &picture);
        }
    }
    fake
}

async fn newest_frame(tiles: &RadarTiles) -> String {
    let list = ask(tiles, "/frames/bom").await;
    assert_eq!(list.status, 200);
    let list = list.json();
    let frame = list["radar"]["past"].as_array().unwrap().last().unwrap();
    frame["path"].as_str().unwrap().to_string()
}

fn color(answer: &Answer, pixel: (usize, usize)) -> [u8; 4] {
    let (width, pixels) = samples::pixels(&answer.body);
    pixels[pixel.1 * width + pixel.0]
}

#[tokio::test]
async fn the_bureaus_tiles_are_drawn_from_two_radars_and_their_pictures_fetched_once() {
    let folder = Folder::new();
    let fake = bureau(Manner::Good).await;
    let tiles = australian(&folder, &fake, SYDNEY).await;
    let list = ask(&tiles, "/frames/bom").await.json();
    assert_eq!(list["host"], "/api/v1/radar/tiles/bom");
    let past = list["radar"]["past"].as_array().unwrap();
    assert_eq!(past.len(), 11);
    assert!(past
        .windows(2)
        .all(|two| two[1]["time"].as_i64().unwrap() - two[0]["time"].as_i64().unwrap() == 600));
    assert_eq!(list["radar"]["nowcast"], json!([]));
    assert!(fake.asked("RETR").is_empty(), "a list fetches no picture");

    let frame = newest_frame(&tiles).await;
    let ((x, y), sydney) = samples::tile_over(-33.70, 151.20, 512, 7);
    let (same, wollongong) = samples::tile_over(-34.26, 150.87, 512, 7);
    assert_eq!((x, y), same, "one tile shows both radars");
    let uri = format!("/tiles/bom{frame}/512/7/{x}/{y}/2/1_1.png");
    let first = ask(&tiles, &uri).await;
    assert_eq!(first.status, 200);
    assert_eq!(first.header("content-type"), "image/png");
    assert_eq!(
        first.header("cache-control"),
        "private, max-age=7200, immutable"
    );
    assert_eq!(first.header(RESULT_HEADER), "miss");
    assert_eq!(color(&first, sydney), samples::ours(8));
    assert_eq!(color(&first, wollongong), samples::ours(12));
    assert_eq!(fake.asked("RETR").len(), 2);

    // A whole view of the same frame, from every device: nothing more is
    // fetched, and no picture is decoded again.
    let view = (0..4).flat_map(|dx| (0..3).map(move |dy| (x - 1 + dx, y - 1 + dy)));
    let view = view.map(|(x, y)| format!("/tiles/bom{frame}/512/7/{x}/{y}/2/1_1.png"));
    let view: Vec<String> = view.collect();
    for answer in join_all(view.iter().map(|uri| ask(&tiles, uri))).await {
        assert_eq!(answer.status, 200);
        assert_eq!(answer.header(RESULT_HEADER), "hit");
    }
    assert_eq!(fake.asked("RETR").len(), 2);
    let inner = tiles.inner.as_ref().unwrap();
    let index = inner.source("bom").unwrap();
    let bureau = inner.sources[index].bureau.as_ref().unwrap();
    let id = frame_id(&frame).unwrap();
    let (one, two) = tokio::join!(
        inner.sweep(index, bureau, id, 712),
        inner.sweep(index, bureau, id, 712)
    );
    assert!(Arc::ptr_eq(&one.0.unwrap(), &two.0.unwrap()));

    // The folder holds the radars' pictures, and no request names one.
    assert_eq!(folder.files().len(), 2);
    let raw = format!("/tiles/bom{frame}/512/0/712/0/2/1_1.png");
    assert_eq!(ask(&tiles, &raw).await.status, 404);

    // A restart draws on from the folder.
    let again = australian(&folder, &fake, SYDNEY).await;
    let kept = ask(&again, &uri).await;
    assert_eq!((kept.status, kept.header(RESULT_HEADER)), (200, "hit"));
    assert_eq!(kept.body, first.body);
    assert_eq!(fake.asked("RETR").len(), 2);
}

#[tokio::test]
async fn the_bureau_is_there_only_for_a_home_its_radars_cover() {
    let folder = Folder::new();
    let fake = bureau(Manner::Good).await;
    // Orlando, and a home that is not set.
    for home in [(28.5, -81.4), (0.0, 0.0)] {
        let tiles = australian(&folder, &fake, home).await;
        assert_eq!(ask(&tiles, "/frames/bom").await.status, 404);
    }
    assert_eq!(fake.logins(), 0);
    // Never on the demo, which opens no store (src/boot/api.rs).
    let demo = RadarTiles::off();
    assert_eq!(ask(&demo, "/frames/bom").await.status, 404);
}

#[tokio::test]
async fn a_radar_whose_picture_is_missing_or_broken_leaves_its_part_to_the_others() {
    let folder = Folder::new();
    let fake = bureau(Manner::Good).await;
    let tiles = australian(&folder, &fake, SYDNEY).await;
    let frame = newest_frame(&tiles).await;
    let ((x, y), wollongong) = samples::tile_over(-34.26, 150.87, 512, 7);
    let uri = format!("/tiles/bom{frame}/512/7/{x}/{y}/2/1_1.png");
    let step = bom::Step::parse(frame_id(&frame).unwrap()).unwrap();
    fake.put(&step.file(32).unwrap(), b"half a picture");
    let drawn = ask(&tiles, &uri).await;
    assert_eq!(drawn.status, 200);
    assert_eq!(color(&drawn, wollongong), samples::ours(8));
    // Not for good: the radar may still send it.
    let age = drawn
        .header("cache-control")
        .strip_prefix("private, max-age=");
    assert!(age.unwrap().parse::<i64>().unwrap() <= 300);
    assert_eq!(folder.files().len(), 1, "what is no picture is not kept");
    // Asked for again at once, it is remembered.
    assert_eq!(ask(&tiles, &uri).await.status, 200);
    assert_eq!(fake.asked("RETR").len(), 2);

    // A step whose pictures have all left the server.
    let list = ask(&tiles, "/frames/bom").await.json();
    let oldest = list["radar"]["past"][0]["path"].as_str().unwrap();
    let step = bom::Step::parse(frame_id(oldest).unwrap()).unwrap();
    fake.remove(&step.file(712).unwrap());
    fake.remove(&step.file(32).unwrap());
    let gone = format!("/tiles/bom{oldest}/512/7/{x}/{y}/2/1_1.png");
    assert_eq!(ask(&tiles, &gone).await.status, 404);
}

#[tokio::test]
async fn a_silent_bureau_keeps_its_last_loop_and_the_owners_switch_ends_it() {
    let folder = Folder::new();
    let fake = bureau(Manner::Good).await;
    let tiles = australian(&folder, &fake, SYDNEY).await;
    let frame = newest_frame(&tiles).await;
    let ((x, y), _) = samples::tile_over(-33.70, 151.20, 512, 7);
    let uri = format!("/tiles/bom{frame}/512/7/{x}/{y}/2/1_1.png");
    assert_eq!(ask(&tiles, &uri).await.status, 200);
    drop(fake);
    list_is_due(&tiles, "bom");
    let list = ask(&tiles, "/frames/bom").await;
    assert_eq!((list.status, list.header(SOURCE_HEADER)), (200, "silent"));
    // Its pictures draw on, and one that was never fetched is an error the
    // map waits out.
    assert_eq!(ask(&tiles, &uri).await.status, 200);
    let older = list.json()["radar"]["past"][0]["path"].clone();
    let older = older.as_str().unwrap();
    let older = format!("/tiles/bom{older}/512/7/{x}/{y}/2/1_1.png");
    assert_eq!(ask(&tiles, &older).await.status, 502);

    let inner = tiles.inner.as_ref().unwrap();
    let config = inner.cfg_store.as_ref().unwrap();
    let mut cfg = config.load().await.unwrap();
    cfg.ui.radar.keep_tiles = false;
    config.save(&cfg).await.unwrap();
    let off = ask(&tiles, "/frames/bom").await;
    assert_eq!((off.status, off.header(RESULT_HEADER)), (404, "off"));
    assert!(folder.files().is_empty());
    let index = inner.source("bom").unwrap();
    let bureau = inner.sources[index].bureau.as_ref().unwrap();
    assert!(lock(&bureau.sweeps).is_empty());
}

/// Draws the newest frame around a home from the Bureau's real pictures and
/// writes it as one PNG, for a look by eye. Run by hand: it asks the real
/// server, for a listing and at most five pictures.
///
///   LOCALSKY_BOM_HOME=-33.87,151.21 LOCALSKY_BOM_PNG=/tmp/bom.png \
///     cargo test --no-default-features --features ssr draws_the_bureaus -- --ignored --nocapture
#[tokio::test]
#[ignore = "asks the Bureau's real server"]
async fn draws_the_bureaus_newest_frame() {
    let home = std::env::var("LOCALSKY_BOM_HOME").ok().and_then(|raw| {
        let (lat, lon) = raw.split_once(',')?;
        Some((lat.trim().parse().ok()?, lon.trim().parse().ok()?))
    });
    let home: (f64, f64) = home.unwrap_or(SYDNEY);
    let out = std::env::var("LOCALSKY_BOM_PNG").map_or_else(
        |_| std::env::temp_dir().join("localsky-bom.png"),
        std::path::PathBuf::from,
    );
    let folder = Folder::new();
    let fake = Fake::start(Manner::Good).await;
    let tiles = {
        let mut tiles = australian(&folder, &fake, home).await;
        let inner = Arc::get_mut(tiles.inner.as_mut().unwrap()).unwrap();
        for bureau in inner.sources.iter_mut().filter_map(|s| s.bureau.as_mut()) {
            bureau.ftp.stand_in = None;
        }
        tiles
    };
    let frame = newest_frame(&tiles).await;
    let ((x, y), _) = samples::tile_over(home.0, home.1, 512, 7);
    let mut whole = vec![[0u8; 4]; 1536 * 1536];
    for (column, row) in (0..3).flat_map(|c| (0..3).map(move |r| (c, r))) {
        let at = (x as usize + column - 1, y as usize + row - 1);
        let uri = format!("/tiles/bom{frame}/512/7/{}/{}/2/1_1.png", at.0, at.1);
        let began = Instant::now();
        let tile = ask(&tiles, &uri).await;
        println!(
            "{uri}: {} in {:?}",
            tile.header(RESULT_HEADER),
            began.elapsed()
        );
        assert_eq!(tile.status, 200);
        for (n, pixel) in samples::pixels(&tile.body).1.into_iter().enumerate() {
            whole[(row * 512 + n / 512) * 1536 + column * 512 + n % 512] = pixel;
        }
    }
    let mut encoder = png::Encoder::new(std::fs::File::create(&out).unwrap(), 1536, 1536);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(whole.as_flattened()).unwrap();
    println!(
        "{frame}, upper left tile {}/{}: {}",
        x - 1,
        y - 1,
        out.display()
    );
}
