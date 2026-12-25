// An FTP server for the tests, on this machine: a handful of files in
// memory, and the ways a real one can go wrong.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Manner {
    Good,
    /// Takes the command, opens the data connection, and sends nothing.
    Slow,
    /// Knows only `PASV`, and names another host in it.
    ForeignData,
    /// Knows only `PASV`.
    OldPassive,
    /// Sends half of a file.
    CutShort,
}

pub struct Fake {
    pub address: SocketAddr,
    state: Arc<State>,
    hang: watch::Sender<u32>,
}

struct State {
    manner: Manner,
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    asked: Mutex<Vec<String>>,
    open: AtomicUsize,
    most: AtomicUsize,
}

impl Fake {
    pub async fn start(manner: Manner) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let state = Arc::new(State {
            manner,
            files: Mutex::default(),
            asked: Mutex::default(),
            open: AtomicUsize::new(0),
            most: AtomicUsize::new(0),
        });
        let (hang, heard) = watch::channel(0);
        let shared = state.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (state, mut hung_up) = (shared.clone(), heard.clone());
                hung_up.mark_unchanged();
                tokio::spawn(async move {
                    let open = state.open.fetch_add(1, Ordering::SeqCst) + 1;
                    state.most.fetch_max(open, Ordering::SeqCst);
                    tokio::select! {
                        _ = hung_up.changed() => {}
                        _ = serve(&state, socket) => {}
                    }
                    state.open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Self {
            address,
            state,
            hang,
        }
    }

    pub fn put(&self, name: &str, body: &[u8]) {
        let mut files = self.state.files.lock().unwrap();
        files.insert(name.to_string(), body.to_vec());
    }

    pub fn remove(&self, name: &str) {
        self.state.files.lock().unwrap().remove(name);
    }

    /// Close every connection.
    pub fn hang_up(&self) {
        self.hang.send_modify(|n| *n += 1);
    }

    /// The commands so far that begin with `verb`.
    pub fn asked(&self, verb: &str) -> Vec<String> {
        let asked = self.state.asked.lock().unwrap();
        asked
            .iter()
            .filter(|c| c.starts_with(verb))
            .cloned()
            .collect()
    }

    pub fn logins(&self) -> usize {
        self.asked("USER").len()
    }

    pub fn most_at_once(&self) -> usize {
        self.state.most.load(Ordering::SeqCst)
    }
}

async fn serve(state: &State, socket: TcpStream) -> std::io::Result<()> {
    let (read, mut write) = socket.into_split();
    let mut lines = BufReader::new(read).lines();
    // Like the Bureau's: a page of text, and a last line without any.
    write
        .write_all(b"220-Welcome.\r\n220-\r\n  200 lines of terms\r\n220 \r\n")
        .await?;
    let mut data: Option<TcpListener> = None;
    while let Some(line) = lines.next_line().await? {
        state.asked.lock().unwrap().push(line.clone());
        let (verb, what) = line.split_once(' ').unwrap_or((&line, ""));
        let manner = state.manner;
        let old = matches!(manner, Manner::ForeignData | Manner::OldPassive);
        let answer = match verb {
            "USER" => "331 Please specify the password.".to_string(),
            "PASS" => "230 Login successful.".to_string(),
            "TYPE" => "200 Switching to Binary mode.".to_string(),
            "CWD" => "250 Directory successfully changed.".to_string(),
            "EPSV" if old => "500 Unknown command.".to_string(),
            "EPSV" | "PASV" => {
                let listener = TcpListener::bind("127.0.0.1:0").await?;
                let port = listener.local_addr()?.port();
                data = Some(listener);
                let [high, low] = port.to_be_bytes();
                match (verb, manner) {
                    ("EPSV", _) => format!("229 Entering Extended Passive Mode (|||{port}|)"),
                    (_, Manner::ForeignData) => {
                        format!("227 Entering Passive Mode (192,0,2,7,{high},{low}).")
                    }
                    _ => format!("227 Entering Passive Mode (127,0,0,1,{high},{low})."),
                }
            }
            "NLST" | "RETR" => {
                let body = state.answer(verb, what);
                let (Some(body), Some(listener)) = (body, data.take()) else {
                    write.write_all(b"550 Failed to open file.\r\n").await?;
                    continue;
                };
                let (mut to, _) = listener.accept().await?;
                write.write_all(b"150 Here it comes.\r\n").await?;
                match manner {
                    Manner::Slow => {
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        return Ok(());
                    }
                    Manner::CutShort => {
                        to.write_all(&body[..body.len() / 2]).await?;
                        "426 Failure writing network stream.".to_string()
                    }
                    _ => {
                        to.write_all(&body).await?;
                        "226 Transfer complete.".to_string()
                    }
                }
            }
            _ => "221 Goodbye.".to_string(),
        };
        write.write_all(format!("{answer}\r\n").as_bytes()).await?;
    }
    Ok(())
}

impl State {
    fn answer(&self, verb: &str, what: &str) -> Option<Vec<u8>> {
        let files = self.files.lock().unwrap();
        if verb == "RETR" {
            return files.get(what).cloned();
        }
        let names: String = files
            .keys()
            .filter(|name| matches(what, name))
            .map(|name| format!("{name}\r\n"))
            .collect();
        Some(names.into_bytes())
    }
}

/// `IDR{712,711}.T.*`: one list of choices, and a star at the end.
fn matches(pattern: &str, name: &str) -> bool {
    let start = pattern.trim_end_matches('*');
    match start.split_once('{') {
        Some((before, rest)) => {
            let (choices, after) = rest.split_once('}').unwrap();
            choices
                .split(',')
                .any(|choice| name.starts_with(&format!("{before}{choice}{after}")))
        }
        None => name.starts_with(start),
    }
}
