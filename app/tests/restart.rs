// The in-place restart on the real binary: the route answers, and the process
// that is there afterwards is the same one, started again, on the same ports.
//
// Unix only, like the restart itself. Elsewhere the route ends the process.
#![cfg(all(feature = "ssr", unix))]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Ends the program with the test, also when an assertion fails.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The start the program names in `/api/v1/info`, waiting for one that is not
/// `before`. A debug build on a busy runner takes a while to come up.
async fn next_start(address: &str, before: Option<i64>) -> i64 {
    let client = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(90);
    while Instant::now() < deadline {
        if let Ok(answer) = client
            .get(format!("http://{address}/api/v1/info"))
            .timeout(Duration::from_secs(5))
            .send()
            .await
        {
            let info: serde_json::Value = answer.json().await.expect("info is JSON");
            let started = info["started_ms"].as_i64().expect("started_ms");
            if Some(started) != before {
                return started;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no new start answered on {address}");
}

/// The files, sockets and pipes above the standard three that a new program
/// would inherit, with what they are.
#[cfg(target_os = "linux")]
fn kept_across_exec(pid: u32) -> Vec<String> {
    const O_CLOEXEC: u32 = 0o2000000;
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .filter_map(|entry| {
            let number = entry.ok()?.file_name().into_string().ok()?;
            let info = std::fs::read_to_string(format!("/proc/{pid}/fdinfo/{number}")).ok()?;
            let flags = info.lines().find_map(|l| l.strip_prefix("flags:"))?;
            let flags = u32::from_str_radix(flags.trim(), 8).unwrap();
            let is = std::fs::read_link(format!("/proc/{pid}/fd/{number}")).ok()?;
            (number.parse::<u32>().unwrap() > 2 && flags & O_CLOEXEC == 0)
                .then(|| format!("{number} {}", is.display()))
        })
        .collect()
}

#[tokio::test]
async fn a_restart_keeps_the_process_and_its_ports() {
    let dir = std::env::temp_dir().join(format!("localsky-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let http = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let station = UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    // One station that listens on a port of its own, in a place where LocalSky
    // adds no weather service by itself.
    std::fs::write(
        dir.join("localsky.toml"),
        format!(
            r#"
            schema_version = 2

            [deployment.location]
            lat = 0.35
            lon = 32.58

            [[sources]]
            id = "station"
            kind = "tempest_udp"
            [sources.config]
            bind_addr = "{station}"
            "#
        ),
    )
    .unwrap();

    // Every interface, so that the mDNS announcement and its sockets are up as
    // on a real installation.
    let child = Command::new(env!("CARGO_BIN_EXE_localsky"))
        .env("CONFIG_PATH", dir.join("localsky.toml"))
        .env("HISTORY_DB_PATH", dir.join("irrigation.db"))
        .env("LOCALSKY_PHOTOS_DIR", dir.join("photos"))
        .env("LEPTOS_SITE_ADDR", format!("0.0.0.0:{}", http.port()))
        .env("LEPTOS_SITE_ROOT", &dir)
        .env_remove("SUPERVISOR_TOKEN")
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let mut running = Running(child);
    let address = format!("127.0.0.1:{}", http.port());
    let first = next_start(&address, None).await;
    let listening = || UdpSocket::bind(station).is_err();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !listening() {
        assert!(Instant::now() < deadline, "the station port never opened");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    #[cfg(target_os = "linux")]
    {
        // What the test's own parent handed down is not LocalSky's.
        let handed_down = kept_across_exec(std::process::id());
        let mut kept = kept_across_exec(running.0.id());
        kept.retain(|file| !handed_down.contains(file));
        assert_eq!(kept, Vec::<String>::new());
    }

    // An open page: its live stream does not end by itself and must not hold
    // up the restart.
    let mut page = TcpStream::connect(&address).unwrap();
    page.write_all(b"GET /api/v1/live/stream HTTP/1.1\r\nHost: localsky\r\n\r\n")
        .unwrap();
    page.set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    assert!(page.read(&mut [0; 64]).unwrap() > 0, "the stream answers");

    let answer = reqwest::Client::new()
        .post(format!("http://{address}/api/system/restart"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .expect("the request is answered before the restart");
    assert_eq!(answer.status(), 202);

    let second = next_start(&address, Some(first)).await;
    assert!(second > first);
    assert!(
        running.0.try_wait().unwrap().is_none(),
        "the process went on, it did not end"
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while !listening() {
        assert!(Instant::now() < deadline, "the station port stayed closed");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    drop(running);
    let _ = std::fs::remove_dir_all(&dir);
}
