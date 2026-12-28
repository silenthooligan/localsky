// A reader for one anonymous FTP server, for a source that publishes its
// radar pictures no other way: list the files of a pattern, fetch a file.
//
// Our own, because it is two commands on one fixed host without TLS, and
// what matters here is what it refuses:
//   - one connection at a time, whoever asks, closed when no one has asked
//     for a while;
//   - every operation ends after a set time, and no answer is larger than
//     its limit;
//   - a data connection goes to the server we already talk to. `EPSV` names
//     a port and nothing else; the older `PASV` names an address too, and
//     any other than the server's own is refused.
// File names and patterns come from the caller, built from numbers, and
// never hold a line end.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

/// For the login, and for each listing or file.
const PATIENCE: Duration = Duration::from_secs(10);
/// A connection no one uses is closed after this long: a loop's pictures
/// come in one burst.
const IDLE: Duration = Duration::from_secs(20);
const MAX_LIST_BYTES: usize = 64 * 1024;
const MAX_FILE_BYTES: usize = 256 * 1024;
/// The server greets with a page of text.
const MAX_LINE_BYTES: u64 = 1024;
const MAX_REPLY_LINES: usize = 100;

pub struct Ftp {
    host: &'static str,
    folder: &'static str,
    line: Arc<Mutex<Line>>,
    /// Files wait here for each other, so that a listing waits for one file
    /// at most and not for a whole loop of them.
    files: Mutex<()>,
    patience: Duration,
    /// The test's own server. The real lookup refuses its loopback address.
    #[cfg(test)]
    pub stand_in: Option<SocketAddr>,
}

/// The one connection.
#[derive(Default)]
struct Line {
    session: Option<Session>,
    /// When the last one failed, and why.
    failed: Option<(Instant, String)>,
    /// Closes the connection once it has been idle.
    closer: Option<tokio::task::JoinHandle<()>>,
}

struct Session {
    control: BufReader<TcpStream>,
    server: IpAddr,
    /// Until the server says that it does not know `EPSV`.
    extended: bool,
}

#[derive(Debug, PartialEq)]
enum Fetched {
    Body(Vec<u8>),
    NoSuchFile,
    TooLarge,
}

impl Ftp {
    pub fn new(host: &'static str, folder: &'static str) -> Self {
        Self {
            host,
            folder,
            line: Arc::default(),
            files: Mutex::new(()),
            patience: PATIENCE,
            #[cfg(test)]
            stand_in: None,
        }
    }

    pub fn host(&self) -> &'static str {
        self.host
    }

    /// The names that match a pattern.
    pub async fn list(&self, pattern: &str) -> Result<Vec<String>, String> {
        let command = format!("NLST {pattern}");
        match self.run(Instant::now(), &command, MAX_LIST_BYTES).await? {
            Fetched::Body(body) => Ok(String::from_utf8_lossy(&body)
                .lines()
                .map(|name| name.trim().to_string())
                .collect()),
            Fetched::NoSuchFile => Ok(Vec::new()),
            Fetched::TooLarge => Err("the listing is too large".to_string()),
        }
    }

    /// One file; None when the server does not have it, or has more under
    /// that name than any picture is.
    pub async fn file(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let came = Instant::now();
        let _turn = self.files.lock().await;
        let command = format!("RETR {name}");
        match self.run(came, &command, MAX_FILE_BYTES).await? {
            Fetched::Body(body) => Ok(Some(body)),
            Fetched::NoSuchFile => Ok(None),
            Fetched::TooLarge => {
                tracing::debug!(host = self.host, file = name, "larger than any picture");
                Ok(None)
            }
        }
    }

    async fn run(&self, came: Instant, command: &str, limit: usize) -> Result<Fetched, String> {
        let mut line = self.line.lock().await;
        // The attempt this one waited for failed: so would this one.
        if let Some((_, why)) = line.failed.as_ref().filter(|(at, _)| *at >= came) {
            return Err(why.clone());
        }
        // Out of its place while it is used: a request given up half way
        // takes its connection with it, instead of leaving half an answer
        // in it for the next one.
        if let Some(mut session) = line.session.take() {
            if let Ok(fetched) = self.timed(session.fetch(command, limit)).await {
                self.keep(&mut line, session, &fetched);
                return Ok(fetched);
            }
            // The server may have closed it meanwhile: once more on a new one.
        }
        let opened = async {
            let mut session = self.timed(self.open()).await?;
            let fetched = self.timed(session.fetch(command, limit)).await?;
            Ok::<_, String>((session, fetched))
        };
        match opened.await {
            Ok((session, fetched)) => {
                self.keep(&mut line, session, &fetched);
                Ok(fetched)
            }
            Err(why) => {
                line.failed = Some((Instant::now(), why.clone()));
                Err(why)
            }
        }
    }

    /// Put the connection back for the next request, and have it closed
    /// when none comes.
    fn keep(&self, line: &mut Line, session: Session, fetched: &Fetched) {
        if *fetched == Fetched::TooLarge {
            // The rest of that file is still on its way.
            return;
        }
        line.session = Some(session);
        let shared = Arc::downgrade(&self.line);
        let closer = tokio::spawn(async move {
            tokio::time::sleep(IDLE).await;
            let Some(line) = shared.upgrade() else {
                return;
            };
            let session = line.lock().await.session.take();
            if let Some(mut session) = session {
                let _ = session.control.write_all(b"QUIT\r\n").await;
            }
        });
        if let Some(before) = line.closer.replace(closer) {
            before.abort();
        }
    }

    async fn timed<T>(
        &self,
        step: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        tokio::time::timeout(self.patience, step)
            .await
            .unwrap_or_else(|_| Err("timeout".to_string()))
    }

    async fn open(&self) -> Result<Session, String> {
        let address = self.address().await?;
        let mut session = Session {
            control: BufReader::new(connect(address).await?),
            server: address.ip(),
            extended: true,
        };
        let greeting = session.reply().await?;
        expect(greeting, &[220])?;
        // Anonymous, with the app's name where a person would leave theirs.
        if session.ask("USER anonymous").await?.0 == 331 {
            session.must("PASS localsky@", &[230, 202]).await?;
        }
        session.must("TYPE I", &[200]).await?;
        session
            .must(&format!("CWD {}", self.folder), &[250])
            .await?;
        Ok(session)
    }

    async fn address(&self) -> Result<SocketAddr, String> {
        #[cfg(test)]
        if let Some(address) = self.stand_in {
            return Ok(address);
        }
        crate::net::safe_fetch::resolve_safe(self.host, 21)
            .await
            .map_err(|e| e.to_string())
    }
}

impl Session {
    async fn fetch(&mut self, command: &str, limit: usize) -> Result<Fetched, String> {
        let port = self.data_port().await?;
        let mut data = connect(SocketAddr::new(self.server, port)).await?;
        match self.ask(command).await? {
            (125 | 150, _) => {}
            (450 | 550, _) => return Ok(Fetched::NoSuchFile),
            reply => expect(reply, &[150])?,
        }
        let mut body = Vec::new();
        (&mut data)
            .take(limit as u64 + 1)
            .read_to_end(&mut body)
            .await
            .map_err(|e| e.kind().to_string())?;
        if body.len() > limit {
            return Ok(Fetched::TooLarge);
        }
        // Only this says that the file is whole.
        let done = self.reply().await?;
        expect(done, &[226, 250])?;
        Ok(Fetched::Body(body))
    }

    /// The port the server opened for the next answer, on its own address.
    async fn data_port(&mut self) -> Result<u16, String> {
        if self.extended {
            match self.ask("EPSV").await? {
                (229, text) => return extended_port(&text).ok_or_else(unreadable),
                (500 | 501 | 502 | 522, _) => self.extended = false,
                reply => expect(reply, &[229])?,
            }
        }
        let reply = self.ask("PASV").await?;
        let (ip, port) = passive_address(&reply.1)
            .filter(|_| reply.0 == 227)
            .ok_or_else(unreadable)?;
        if ip != self.server {
            return Err("the server named another host for its data".to_string());
        }
        Ok(port)
    }

    async fn must(&mut self, command: &str, codes: &[u16]) -> Result<(), String> {
        let reply = self.ask(command).await?;
        expect(reply, codes)
    }

    async fn ask(&mut self, command: &str) -> Result<(u16, String), String> {
        self.control
            .write_all(format!("{command}\r\n").as_bytes())
            .await
            .map_err(|e| e.kind().to_string())?;
        self.reply().await
    }

    /// One reply: its code, and the text of its last line. A longer one runs
    /// from `220-` to the line that begins with `220` and a space.
    async fn reply(&mut self) -> Result<(u16, String), String> {
        let mut open: Option<u16> = None;
        for _ in 0..MAX_REPLY_LINES {
            let mut line = Vec::new();
            (&mut self.control)
                .take(MAX_LINE_BYTES)
                .read_until(b'\n', &mut line)
                .await
                .map_err(|e| e.kind().to_string())?;
            if line.last() != Some(&b'\n') {
                return Err("the connection ended inside a reply".to_string());
            }
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end();
            let code = line.get(..3).and_then(|code| code.parse::<u16>().ok());
            let more = line.as_bytes().get(3) == Some(&b'-');
            match (open, code) {
                (None, Some(code)) if more => open = Some(code),
                (None, Some(code)) => return Ok((code, line.to_string())),
                (Some(begun), Some(code)) if code == begun && !more => {
                    return Ok((code, line.to_string()));
                }
                (None, None) => return Err(unreadable()),
                (Some(_), _) => {}
            }
        }
        Err(unreadable())
    }
}

fn unreadable() -> String {
    "a reply that is not FTP".to_string()
}

async fn connect(address: SocketAddr) -> Result<TcpStream, String> {
    TcpStream::connect(address)
        .await
        .map_err(|e| e.kind().to_string())
}

/// Never the server's own words in an error: they would reach the log.
fn expect(reply: (u16, String), codes: &[u16]) -> Result<(), String> {
    codes
        .contains(&reply.0)
        .then_some(())
        .ok_or_else(|| format!("FTP {}", reply.0))
}

/// `229 Entering Extended Passive Mode (|||49877|)`
fn extended_port(text: &str) -> Option<u16> {
    let (_, rest) = text.split_once("(|||")?;
    let (port, _) = rest.split_once("|)")?;
    port.parse().ok().filter(|port| *port >= 1024)
}

/// `227 Entering Passive Mode (192,0,2,7,194,213).`
fn passive_address(text: &str) -> Option<(IpAddr, u16)> {
    let (_, rest) = text.split_once('(')?;
    let (numbers, _) = rest.split_once(')')?;
    let numbers: Vec<u8> = numbers
        .split(',')
        .map(|n| n.trim().parse().ok())
        .collect::<Option<_>>()?;
    let [a, b, c, d, high, low] = numbers[..] else {
        return None;
    };
    let port = u16::from_be_bytes([high, low]);
    (port >= 1024).then(|| (IpAddr::from([a, b, c, d]), port))
}

#[cfg(test)]
mod tests {
    use super::super::fake_ftp::{Fake, Manner};
    use super::*;

    fn reader(fake: &Fake) -> Ftp {
        Ftp {
            stand_in: Some(fake.address),
            ..Ftp::new("ftp.example", "/radar")
        }
    }

    #[tokio::test]
    async fn lists_and_fetches_on_one_connection() {
        let fake = Fake::start(Manner::Good).await;
        fake.put("IDR712.T.202612250754.png", b"a picture");
        fake.put("IDR712.T.202612250759.png", b"another");
        fake.put("IDR713.T.202612250754.png", b"not asked for");
        let ftp = reader(&fake);
        let mut names = ftp.list("IDR{712,711}.T.*").await.unwrap();
        names.sort();
        assert_eq!(
            names,
            ["IDR712.T.202612250754.png", "IDR712.T.202612250759.png"]
        );
        let first = ftp.file("IDR712.T.202612250754.png").await.unwrap();
        assert_eq!(first.unwrap(), b"a picture");
        // One that is gone by now is an answer, not a failure.
        assert_eq!(ftp.file("IDR712.T.202612250659.png").await, Ok(None));
        let second = ftp.file("IDR712.T.202612250759.png").await.unwrap();
        assert_eq!(second.unwrap(), b"another");
        assert_eq!(fake.logins(), 1);
        assert_eq!(fake.asked("CWD"), ["CWD /radar"]);
        // The server hangs up; the next file opens a connection of its own.
        fake.hang_up();
        let again = ftp.file("IDR712.T.202612250754.png").await.unwrap();
        assert_eq!(again.unwrap(), b"a picture");
        assert_eq!(fake.logins(), 2);
    }

    #[tokio::test]
    async fn a_burst_waits_in_line_and_a_listing_goes_before_it() {
        let fake = Fake::start(Manner::Good).await;
        fake.put("a.png", b"a");
        let ftp = reader(&fake);
        let (files, names) = tokio::join!(
            futures::future::join_all((0..8).map(|_| ftp.file("a.png"))),
            ftp.list("a.*"),
        );
        assert!(files.iter().all(|f| f.as_ref().unwrap().is_some()));
        assert_eq!(names.unwrap(), ["a.png"]);
        assert_eq!(fake.logins(), 1, "one connection for all of them");
        assert_eq!(fake.most_at_once(), 1);
        let order = fake.asked("");
        let listed = order.iter().position(|c| c.starts_with("NLST")).unwrap();
        let files_before = order[..listed]
            .iter()
            .filter(|c| c.starts_with("RETR"))
            .count();
        assert!(files_before <= 1, "{order:?}");
    }

    #[tokio::test]
    async fn a_slow_server_costs_the_whole_burst_one_wait() {
        let fake = Fake::start(Manner::Slow).await;
        fake.put("a.png", b"a");
        let ftp = Ftp {
            patience: Duration::from_millis(500),
            ..reader(&fake)
        };
        let files = futures::future::join_all((0..8).map(|_| ftp.file("a.png"))).await;
        assert!(files.iter().all(|f| *f == Err("timeout".to_string())));
        assert_eq!(fake.asked("RETR").len(), 1);
    }

    #[tokio::test]
    async fn a_data_address_on_another_host_is_never_called() {
        let fake = Fake::start(Manner::ForeignData).await;
        fake.put("a.png", b"a");
        let why = reader(&fake).file("a.png").await.unwrap_err();
        assert_eq!(why, "the server named another host for its data");
        assert!(fake.asked("RETR").is_empty());

        // The same old command from a server that names itself.
        let fake = Fake::start(Manner::OldPassive).await;
        fake.put("a.png", b"a");
        let ftp = reader(&fake);
        assert_eq!(ftp.file("a.png").await.unwrap().unwrap(), b"a");
        assert_eq!(ftp.file("a.png").await.unwrap().unwrap(), b"a");
        assert_eq!(fake.asked("EPSV").len(), 1, "asked once, then known");
    }

    #[tokio::test]
    async fn a_file_too_large_is_none_and_harms_no_other() {
        let fake = Fake::start(Manner::Good).await;
        fake.put("large.png", &vec![7; MAX_FILE_BYTES + 1]);
        fake.put("largest.png", &vec![7; MAX_FILE_BYTES]);
        let ftp = reader(&fake);
        assert_eq!(ftp.file("large.png").await, Ok(None));
        let whole = ftp.file("largest.png").await.unwrap().unwrap();
        assert_eq!(whole.len(), MAX_FILE_BYTES);
    }

    #[tokio::test]
    async fn a_file_cut_short_is_a_failure() {
        let fake = Fake::start(Manner::CutShort).await;
        fake.put("a.png", b"a whole picture");
        assert_eq!(
            reader(&fake).file("a.png").await,
            Err("FTP 426".to_string())
        );
    }

    #[test]
    fn data_addresses_are_read_strictly() {
        let port = |text| extended_port(text);
        assert_eq!(port("229 Entering Extended (|||49877|)"), Some(49877));
        assert_eq!(port("229 Entering Extended (|||21|)"), None);
        assert_eq!(port("229 (|1|192.0.2.7|49877|)"), None);
        let address = |text| passive_address(text);
        assert_eq!(
            address("227 Entering Passive Mode (192,0,2,7,194,213)."),
            Some((IpAddr::from([192, 0, 2, 7]), 49877))
        );
        for bad in [
            "227 (192,0,2,7,0,21)",
            "227 (192,0,2,7,194)",
            "227 (192,0,2,700,194,213)",
            "227 no address",
        ] {
            assert_eq!(address(bad), None, "{bad}");
        }
    }
}
