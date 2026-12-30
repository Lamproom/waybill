//! `waybill serve`: the task list for the phone app, over your own network.
//! It hands out what `waybill_core::wire` builds (the snapshot plus every
//! choice the board makes when it draws) and runs what the phone says
//! through `waybill_core::say`, the same words the board's `/` line reads.
//! Every request carries the token `waybill pair` shows the phone once.

use anyhow::{Context, bail};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use waybill_core::act::NewTask;
use waybill_core::agent::Desk;
use waybill_core::clock::{self, Zone};
use waybill_core::config::Config;
use waybill_core::model::{Card, Snapshot};
use waybill_core::say::{self, Action, Command};
use waybill_core::theme::Palette;
use waybill_core::{paths, wire};

/// How long a phone's "anything newer?" waits before it is told no.
const LONG_POLL: Duration = Duration::from_secs(25);
/// The most a request may send.
const MAX_BODY: usize = 1 << 20;
/// The most its first line and headers may take.
const MAX_HEAD: u64 = 16 << 10;
/// How long a request may take to arrive, its handshake included, however
/// slowly it trickles.
const ARRIVE: Duration = Duration::from_secs(20);
/// How long a connection may say nothing.
const QUIET: Duration = Duration::from_secs(15);
/// How many requests are served at once. A phone makes two or three.
const MAX_OPEN: usize = 48;
/// How many of them one address may hold, so that a machine that opens
/// connections and says nothing leaves room for the phone.
const MAX_PER_PEER: usize = 12;
/// An answer shorter than this is sent as it is.
const GZIP_FROM: usize = 1_024;
/// How many answered requests are kept, so a retry is not done twice.
const ANSWERED: usize = 64;

/// The token the phone sends with every request. Made on first use and
/// kept beside the config, readable only by you.
pub fn token_file() -> PathBuf {
    paths::config_dir().join("phone.token")
}

fn random_hex(bytes: usize) -> anyhow::Result<String> {
    let mut buf = vec![0u8; bytes];
    // The TLS provider's generator is the system's on every platform.
    rustls::crypto::ring::default_provider()
        .secure_random
        .fill(&mut buf)
        .map_err(|_| anyhow::anyhow!("the system's random number generator failed"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// The phone's token, made if there is none (or `fresh` asks for a new one,
/// which unpairs the phone that had the old one).
pub fn token(fresh: bool) -> anyhow::Result<String> {
    let path = token_file();
    if !fresh && let Some(t) = current_token() {
        own(&path)?;
        return Ok(t);
    }
    let t = random_hex(32)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Written whole and then moved into place: the server reads it at any
    // moment.
    let new = path.with_extension("token.new");
    let _ = std::fs::remove_file(&new);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts
        .open(&new)
        .with_context(|| format!("could not write {}", new.display()))?;
    writeln!(f, "{t}")?;
    drop(f);
    std::fs::rename(&new, &path).with_context(|| format!("could not write {}", path.display()))?;
    Ok(t)
}

/// The token on disk now. The server asks for each request, so a new one
/// unpairs the old phone at once.
fn current_token() -> Option<String> {
    let t = std::fs::read_to_string(token_file()).ok()?;
    let t = t.trim();
    (t.len() >= 32).then(|| t.to_string())
}

/// Makes a file readable only by its owner.
fn own(path: &std::path::Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("could not protect {}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// This machine's address on the network it routes through. Connecting a
/// UDP socket sends nothing; it only picks the interface.
fn lan_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    Some(s.local_addr().ok()?.ip())
}

/// Where the phone finds the server: `serve.url`, or this machine's LAN
/// address and the port it listens on.
pub fn url(cfg: &Config) -> String {
    if !cfg.serve.url.trim().is_empty() {
        return cfg.serve.url.trim().trim_end_matches('/').to_string();
    }
    let scheme = if cfg.serve.cert.is_empty() {
        "http"
    } else {
        "https"
    };
    let port = cfg.serve.listen.rsplit(':').next().unwrap_or("8446");
    let host = lan_ip()
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "localhost".into());
    format!("{scheme}://{host}:{port}")
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The link the phone app opens to pair: the server and the token.
pub fn pair_link(url: &str, token: &str) -> String {
    format!("waybill://pair?url={}&token={token}", pct(url))
}

/// Response body, borrowed from a shared `Arc<String>` for cached screens.
enum Body {
    Owned(String),
    Shared(Arc<String>),
}

impl Body {
    fn as_str(&self) -> &str {
        match self {
            Body::Owned(s) => s,
            Body::Shared(s) => s,
        }
    }
}

struct CachedConfig {
    cfg: Config,
    stamp: crate::watch::ConfigStamp,
    data_dir: Option<PathBuf>,
    notes_dir: Option<PathBuf>,
}

struct Answered {
    in_flight: HashSet<String>,
    done: VecDeque<(String, (u16, String))>,
}

/// One reading of the list, ready to send.
struct Current {
    version: u64,
    hour: i64,
    palette: Palette,
    options: BTreeMap<String, Vec<String>>,
    snap: Arc<Snapshot>,
    screen: Arc<String>,
    glance: Arc<String>,
}

struct Server {
    demo: bool,
    /// The last config that loaded, plus cached data/notes directories so
    /// refreshes and card reads never re-run `task _get`.
    config: Mutex<CachedConfig>,
    /// What the last requests that changed something were answered, by the
    /// id the phone gave them, plus ids currently running.
    answered: Mutex<Answered>,
    answered_changed: Condvar,
    current: Mutex<Current>,
    changed: Condvar,
    /// One reread at a time.
    reading: Mutex<()>,
}

impl Server {
    fn config(&self) -> (Config, Option<PathBuf>, Option<PathBuf>) {
        let stamp = crate::watch::config_stamp();
        let mut last = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if stamp == last.stamp {
            // Taskwarrior could not say where the list is; ask again.
            if last.data_dir.is_none() && !self.demo {
                last.data_dir = waybill_core::load::data_dir(&last.cfg);
                last.notes_dir =
                    waybill_core::load::notes_dir_from(&last.cfg, last.data_dir.as_deref());
            }
            return (
                last.cfg.clone(),
                last.data_dir.clone(),
                last.notes_dir.clone(),
            );
        }
        let (cfg, problem) = Config::load();
        match problem {
            None => {
                let data_dir = if self.demo {
                    None
                } else {
                    waybill_core::load::data_dir(&cfg)
                };
                let notes_dir = if self.demo {
                    None
                } else {
                    waybill_core::load::notes_dir_from(&cfg, data_dir.as_deref())
                };
                last.cfg = cfg;
                last.stamp = stamp;
                last.data_dir = data_dir;
                last.notes_dir = notes_dir;
            }
            Some(p) => {
                last.stamp = stamp;
                eprintln!("waybill serve: kept the config it had: {p}");
            }
        }
        (
            last.cfg.clone(),
            last.data_dir.clone(),
            last.notes_dir.clone(),
        )
    }

    /// Runs `act` once for each request id. Releases the lock while `act`
    /// executes so unrelated requests proceed concurrently; a retry with the
    /// same id waits until the first attempt finishes.
    fn once(&self, id: Option<&str>, act: impl FnOnce() -> (u16, String)) -> (u16, String) {
        let Some(id) = id.filter(|i| !i.is_empty() && i.len() <= 64) else {
            return act();
        };
        struct FlightGuard<'a> {
            server: &'a Server,
            id: String,
            active: bool,
        }
        impl Drop for FlightGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut st = self
                        .server
                        .answered
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    st.in_flight.remove(&self.id);
                    drop(st);
                    self.server.answered_changed.notify_all();
                }
            }
        }
        let mut st = self.answered.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some((_, answer)) = st.done.iter().find(|(i, _)| i == id) {
                return answer.clone();
            }
            if st.in_flight.contains(id) {
                st = self
                    .answered_changed
                    .wait(st)
                    .unwrap_or_else(|e| e.into_inner());
                continue;
            }
            st.in_flight.insert(id.to_string());
            break;
        }
        drop(st);
        let mut guard = FlightGuard {
            server: self,
            id: id.to_string(),
            active: true,
        };
        let answer = act();
        let mut st = self.answered.lock().unwrap_or_else(|e| e.into_inner());
        st.in_flight.remove(id);
        guard.active = false;
        // Only what went through is remembered: a failure may be retried.
        if answer.0 == 200 {
            st.done.push_back((id.to_string(), answer.clone()));
            if st.done.len() > ANSWERED {
                st.done.pop_front();
            }
        }
        drop(st);
        self.answered_changed.notify_all();
        answer
    }

    fn note(&self, c: &Card) -> Option<String> {
        if self.demo {
            return Some(waybill_core::demo::note(&c.title));
        }
        let dir = {
            let cached = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cached.notes_dir.clone()?
        };
        waybill_core::act::read_note(&dir, &c.uuid)
    }

    /// Reads the list again and, when anything changed, tells everyone
    /// waiting.
    fn refresh(&self) -> anyhow::Result<()> {
        let _one = self.reading.lock().unwrap_or_else(|e| e.into_inner());
        let (cfg, _data, notes) = self.config();
        let now = clock::now();
        let hour = now.div_euclid(clock::HOUR);
        let snap = if self.demo {
            waybill_core::demo::snapshot(now, Zone::Local)
        } else {
            // One that failed keeps the cards the phone has, and says so.
            let old = self.snap().0;
            let new = waybill_core::load::snapshot(&cfg, notes.as_deref(), now, Zone::Local);
            Snapshot::after(&old, new)
        };
        let palette = Palette::from_config(&cfg);
        let options: BTreeMap<String, Vec<String>> = snap
            .cards
            .iter()
            .filter(|c| c.decision && c.ended.is_none())
            .map(|c| (c.uuid.clone(), c.options.clone()))
            .collect();
        let version = {
            let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
            if same_screen(&cur, &snap, &palette, &options, hour) {
                // The same to look at, but as of now: what is due next is
                // counted from this reading.
                cur.snap = Arc::new(snap);
                return Ok(());
            }
            // Versions start from the clock, so a phone's number from before a
            // restart is never taken for one of this run's.
            (cur.version + 1).max(now.max(0) as u64)
        };
        let mut screen = wire::screen(&snap, &palette, options.clone(), self.demo);
        screen.version = version;
        let mut glance = wire::glance(&snap, &options, &palette);
        glance.version = version;
        let screen_json = Arc::new(serde_json::to_string(&screen)?);
        let glance_json = Arc::new(serde_json::to_string(&glance)?);
        drop(screen);
        drop(glance);
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        *cur = Current {
            version,
            hour,
            palette,
            options,
            snap: Arc::new(snap),
            screen: screen_json,
            glance: glance_json,
        };
        drop(cur);
        self.changed.notify_all();
        Ok(())
    }

    /// The screen, once it is newer than `after` or the wait runs out.
    fn screen_after(&self, after: Option<u64>) -> Arc<String> {
        let deadline = Instant::now() + LONG_POLL;
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(after) = after {
            while cur.version == after {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                cur = self
                    .changed
                    .wait_timeout(cur, left)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        }
        cur.screen.clone()
    }

    fn snap(&self) -> (Arc<Snapshot>, u64) {
        let cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        (cur.snap.clone(), cur.version)
    }

    fn desk(&self) -> anyhow::Result<Desk> {
        if self.demo {
            bail!("The demo list cannot be changed.");
        }
        let (cfg, _data, notes) = self.config();
        Ok(Desk {
            cfg,
            notes,
            zone: Zone::Local,
        })
    }
}

/// Structural comparison of what the phone screen renders, ignoring `version`,
/// urgency drift (as long as card ordering stays the same), and `now` within
/// the same hour (the Log's week only rolls over on the hour).
fn same_screen(
    cur: &Current,
    snap: &Snapshot,
    palette: &Palette,
    options: &BTreeMap<String, Vec<String>>,
    hour: i64,
) -> bool {
    cur.hour == hour
        && cur.palette == *palette
        && cur.options == *options
        && cur.snap.same_content(snap)
        && cur.snap.same_order(snap)
}

/// A connection that stops being read at a set time, however slowly its
/// bytes come: the handshake's and the request's together.
struct Until {
    tcp: TcpStream,
    at: Instant,
}

impl Read for Until {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.at.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.tcp.set_read_timeout(Some(left.min(QUIET)))?;
        self.tcp.read(buf)
    }
}

impl Write for Until {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.tcp.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

/// One line of a request's head, or an error once the head is too long.
fn head_line(r: &mut impl BufRead, line: &mut String) -> anyhow::Result<usize> {
    line.clear();
    let n = r.read_line(line)?;
    if n > 0 && !line.ends_with('\n') {
        bail!("the request's head is too long or cut short");
    }
    Ok(n)
}

/// A request, read just far enough to answer it.
struct Request {
    method: String,
    path: String,
    query: String,
    auth: Option<String>,
    /// The phone takes a gzipped answer.
    gzip: bool,
    body: Vec<u8>,
}

fn read_request(r: &mut impl Read) -> anyhow::Result<Request> {
    let mut r = BufReader::new(r);
    let mut head = r.by_ref().take(MAX_HEAD);
    let mut line = String::new();
    head_line(&mut head, &mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target, String::new()),
    };
    let (mut auth, mut length, mut gzip) = (None, 0usize, false);
    for _ in 0..100 {
        if head_line(&mut head, &mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "authorization" => auth = Some(v.trim().to_string()),
                "accept-encoding" => gzip = takes_gzip(v),
                "content-length" => length = v.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    if length > MAX_BODY {
        bail!("the request is too large");
    }
    let mut body = vec![0u8; length];
    r.read_exact(&mut body)?;
    Ok(Request {
        method,
        path,
        query,
        auth,
        gzip,
        body,
    })
}

/// Whether an `Accept-Encoding` value asks for gzip and does not rule it out.
fn takes_gzip(v: &str) -> bool {
    v.split(',').any(|one| {
        let mut parts = one.split(';').map(str::trim);
        parts
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("gzip"))
            && !parts.any(|q| {
                q.strip_prefix("q=")
                    .is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q == 0.0))
            })
    })
}

fn respond(w: &mut impl Write, status: u16, body: &str, gzip: bool) -> std::io::Result<()> {
    let packed = (gzip && body.len() >= GZIP_FROM)
        .then(|| {
            let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(body.as_bytes())?;
            z.finish()
        })
        .transpose()?;
    let (encoding, body) = match &packed {
        Some(p) => ("Content-Encoding: gzip\r\n", p.as_slice()),
        None => ("", body.as_bytes()),
    };
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        422 => "Unprocessable Entity",
        _ => "Internal Server Error",
    };
    write!(
        w,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n{encoding}\
         Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    w.write_all(body)?;
    w.flush()
}

fn error(status: u16, message: &str) -> (u16, String) {
    (status, json!({ "error": message }).to_string())
}

/// Compares in constant time, so the answer's timing gives the token away
/// one byte at a time to nobody.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn query_u64(query: &str, key: &str) -> Option<u64> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .and_then(|(_, v)| v.parse().ok())
}

#[derive(Deserialize)]
struct Say {
    text: String,
    #[serde(default)]
    card: Option<String>,
    /// Names this request, so that sending it again does not do it twice.
    #[serde(default)]
    id: Option<String>,
}

#[derive(Deserialize)]
struct Add {
    title: String,
    #[serde(default)]
    project: String,
    #[serde(default)]
    priority: String,
    #[serde(default)]
    mine: bool,
    #[serde(default)]
    note: String,
    #[serde(default)]
    id: Option<String>,
}

/// Whether the phone that sent this is the paired one, as of now.
fn paired(req: &Request) -> bool {
    let bearer = req
        .auth
        .as_deref()
        .and_then(|a| a.strip_prefix("Bearer "))
        .unwrap_or("");
    current_token().is_some_and(|t| same(bearer.trim(), &t))
}

fn route(server: &Server, req: &Request) -> (u16, Body) {
    let unpaired = || {
        let (s, b) = error(
            401,
            "This phone is not paired. Run waybill pair on the desk.",
        );
        (s, Body::Owned(b))
    };
    if !paired(req) {
        return unpaired();
    }
    let path = req.path.trim_end_matches('/');
    match (req.method.as_str(), path) {
        ("GET", "/v1/hello") => {
            let (snap, version) = server.snap();
            (
                200,
                Body::Owned(
                    json!({
                        "wire": wire::VERSION,
                        "version": version,
                        "you": snap.you,
                        "read_only": server.demo,
                    })
                    .to_string(),
                ),
            )
        }
        ("GET", "/v1/screen") => {
            let screen = server.screen_after(query_u64(&req.query, "after"));
            // It may have waited a while, and been unpaired meanwhile.
            if !paired(req) {
                return unpaired();
            }
            (200, Body::Shared(screen))
        }
        ("GET", "/v1/glance") => {
            let cur = server.current.lock().unwrap_or_else(|e| e.into_inner());
            (200, Body::Shared(cur.glance.clone()))
        }
        ("GET", p) if p.starts_with("/v1/card/") => {
            let id = &p["/v1/card/".len()..];
            let (snap, _) = server.snap();
            match snap.cards.iter().find(|c| c.uuid == id) {
                Some(c) => {
                    let note = server.note(c);
                    let page = wire::page(c, note.as_deref());
                    (
                        200,
                        Body::Owned(serde_json::to_string(&page).unwrap_or_default()),
                    )
                }
                None => {
                    let (s, b) = error(404, "That card is not on the list any more.");
                    (s, Body::Owned(b))
                }
            }
        }
        ("POST", "/v1/say") => {
            let (s, b) = match serde_json::from_slice::<Say>(&req.body) {
                Ok(s) => server.once(s.id.clone().as_deref(), || say_it(server, s)),
                Err(e) => error(400, &format!("A say is {{\"text\", \"card\"}}: {e}")),
            };
            (s, Body::Owned(b))
        }
        ("POST", "/v1/add") => {
            let (s, b) = match serde_json::from_slice::<Add>(&req.body) {
                Ok(a) => server.once(a.id.clone().as_deref(), || add(server, a)),
                Err(e) => error(400, &format!("An add needs a title: {e}")),
            };
            (s, Body::Owned(b))
        }
        _ => {
            let (s, b) = error(404, "Nothing lives there.");
            (s, Body::Owned(b))
        }
    }
}

fn run_action(server: &Server, action: Action, said: String) -> (u16, String) {
    let done = server
        .desk()
        .and_then(|desk| say::perform(&desk, action, clock::now()));
    match done {
        Ok(result) => {
            if let Err(e) = server.refresh() {
                eprintln!("waybill serve: could not reread the list: {e:#}");
            }
            let (_, version) = server.snap();
            (
                200,
                json!({ "said": said, "result": result, "version": version }).to_string(),
            )
        }
        Err(e) if server.demo => error(403, &format!("{e:#}")),
        Err(e) => error(422, &format!("{e:#}")),
    }
}

fn say_it(server: &Server, s: Say) -> (u16, String) {
    let (snap, _) = server.snap();
    let card = match s.card.as_deref().filter(|c| !c.is_empty()) {
        Some(id) => match snap.cards.iter().find(|c| c.uuid == id) {
            Some(c) => Some(c.uuid.clone()),
            None => return error(404, "That card is not on the list any more."),
        },
        None => None,
    };
    match say::parse(&s.text, card.as_deref()) {
        Some((Command::Do(action), said)) => run_action(server, action, said),
        Some((Command::View(view), said)) => {
            (200, json!({ "said": said, "view": view.id() }).to_string())
        }
        Some((Command::New(title), said)) => {
            (200, json!({ "said": said, "new": title }).to_string())
        }
        None => error(
            422,
            "Waybill does not know those words. Try start, done, high, mine, park or visit ...",
        ),
    }
}

fn add(server: &Server, a: Add) -> (u16, String) {
    let title = a.title.trim();
    if title.is_empty() {
        return error(400, "A new task needs a title.");
    }
    let priority = match a.priority.trim() {
        "" => None,
        p @ ("H" | "M" | "L") => p.chars().next(),
        p => return error(400, &format!("A priority is H, M or L, not {p:?}.")),
    };
    let project = Some(a.project.trim().to_string()).filter(|p| !p.is_empty());
    let new = NewTask {
        title: title.to_string(),
        project,
        priority,
        ..NewTask::default()
    };
    run_action(
        server,
        Action::Add {
            new,
            note: a.note,
            mine: a.mine,
        },
        format!("New task: {title}"),
    )
}

trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

/// The certificate being served, read again once its files change: one that
/// is renewed every two months must not wait for a restart.
struct Tls {
    now: Option<Arc<rustls::ServerConfig>>,
    seen: Vec<(PathBuf, Option<std::time::SystemTime>)>,
}

impl Tls {
    fn open(cfg: &Config) -> anyhow::Result<Tls> {
        Ok(Tls {
            seen: Tls::files(cfg),
            now: tls_config(cfg)?,
        })
    }

    /// The certificate's files as they are now, links followed.
    fn files(cfg: &Config) -> Vec<(PathBuf, Option<std::time::SystemTime>)> {
        [&cfg.serve.cert, &cfg.serve.key]
            .into_iter()
            .filter(|p| !p.trim().is_empty())
            .map(|p| {
                let p = paths::expand(p.trim());
                let at = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                (p, at)
            })
            .collect()
    }

    /// Keeps the one it has when the new one does not load, which includes a
    /// certificate read before its key was replaced: the next connection
    /// tries again.
    fn current(&mut self, cfg: &Config) -> Option<Arc<rustls::ServerConfig>> {
        let files = Tls::files(cfg);
        if files != self.seen && self.now.is_some() {
            match tls_config(cfg) {
                Ok(Some(new)) => {
                    eprintln!("waybill serve: took up the new certificate");
                    (self.now, self.seen) = (Some(new), files);
                }
                // Serving in the clear is for a restart to begin.
                Ok(None) => {}
                Err(e) => eprintln!("waybill serve: kept the certificate it had: {e:#}"),
            }
        }
        self.now.clone()
    }
}

fn tls_config(cfg: &Config) -> anyhow::Result<Option<Arc<rustls::ServerConfig>>> {
    let (cert, key) = (cfg.serve.cert.trim(), cfg.serve.key.trim());
    if cert.is_empty() && key.is_empty() {
        return Ok(None);
    }
    if cert.is_empty() || key.is_empty() {
        bail!("serve.cert and serve.key go together");
    }
    let (cert, key) = (paths::expand(cert), paths::expand(key));
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(&cert)
        .with_context(|| format!("could not read {}", cert.display()))?
        .collect::<Result<_, _>>()
        .with_context(|| format!("{} is not a PEM certificate", cert.display()))?;
    let key = PrivateKeyDer::from_pem_file(&key)
        .with_context(|| format!("could not read the key in {}", key.display()))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("the certificate and key do not match")?;
    Ok(Some(Arc::new(tls)))
}

fn handle(server: &Server, tcp: TcpStream, tls: Option<Arc<rustls::ServerConfig>>) {
    let peer = tcp
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_default();
    let _ = tcp.set_write_timeout(Some(QUIET));
    let tcp = Until {
        tcp,
        at: Instant::now() + ARRIVE,
    };
    let mut stream: Box<dyn Stream> = match tls {
        Some(cfg) => match rustls::ServerConnection::new(cfg) {
            Ok(conn) => Box::new(rustls::StreamOwned::new(conn, tcp)),
            Err(_) => return,
        },
        None => Box::new(tcp),
    };
    let req = match read_request(&mut stream) {
        Ok(r) if !r.method.is_empty() => r,
        _ => return,
    };
    let (status, body) = route(server, &req);
    let _ = respond(&mut stream, status, body.as_str(), req.gzip);
    eprintln!(
        "{peer} {} {} {status}",
        shown(&req.method),
        shown(&req.path)
    );
}

/// Something a client sent, fit for one line of the log.
fn shown(s: &str) -> String {
    let short: String = s.chars().take(80).collect();
    let dots = if short.len() < s.len() { "..." } else { "" };
    format!("{}{dots}", short.escape_default())
}

/// Ignore SIGPIPE so a phone dropping its socket mid-response returns
/// `BrokenPipe` instead of killing `waybill serve`.
#[cfg(unix)]
fn ignore_sigpipe() {
    // SAFETY: setting SIG_IGN before threads start prevents socket write crashes.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

/// What tells the server the list changed, and the folders it was opened on.
#[cfg(target_os = "linux")]
struct Watch {
    dirs: Option<crate::watch::DirWatch>,
    data: Option<PathBuf>,
    notes: Option<PathBuf>,
}

#[cfg(target_os = "linux")]
impl Watch {
    fn open(server: &Server) -> Watch {
        let (_, data, notes) = server.config();
        let claims = match server.demo {
            true => vec![],
            false => waybill_core::claim::dirs().to_vec(),
        };
        Watch {
            dirs: crate::watch::DirWatch::open(data.as_deref(), notes.as_deref(), &claims, false),
            data,
            notes,
        }
    }

    /// Opens it again when it is `stale` or the list is in another folder
    /// now: a config can name a new one, and Taskwarrior may only now be
    /// able to say where it is.
    fn follow(&mut self, server: &Server, stale: bool) {
        let (_, data, notes) = server.config();
        if stale || data != self.data || notes != self.notes {
            *self = Watch::open(server);
        }
    }
}

pub fn run(demo: bool, listen: Option<&str>) -> anyhow::Result<()> {
    #[cfg(unix)]
    ignore_sigpipe();
    let stamp = crate::watch::config_stamp();
    let (cfg, problem) = Config::load();
    if let Some(p) = problem.filter(|_| !demo) {
        // Its defaults would drop the address and the certificate, and name
        // another list.
        bail!(
            "{} did not load, so nothing is served: {p}",
            paths::tilde(&paths::config_file())
        );
    }
    let mut tls = Tls::open(&cfg)?;
    let listen = listen.unwrap_or(&cfg.serve.listen).to_string();
    let data_dir = if demo {
        None
    } else {
        waybill_core::load::data_dir(&cfg)
    };
    let notes_dir = if demo {
        None
    } else {
        waybill_core::load::notes_dir_from(&cfg, data_dir.as_deref())
    };
    let server = Arc::new(Server {
        demo,
        config: Mutex::new(CachedConfig {
            cfg: cfg.clone(),
            stamp,
            data_dir,
            notes_dir,
        }),
        answered: Mutex::new(Answered {
            in_flight: HashSet::new(),
            done: VecDeque::new(),
        }),
        answered_changed: Condvar::new(),
        current: Mutex::new(Current {
            version: 0,
            hour: -1,
            palette: Palette::default(),
            options: BTreeMap::new(),
            snap: Arc::new(Snapshot::default()),
            screen: Arc::new(String::new()),
            glance: Arc::new(String::new()),
        }),
        changed: Condvar::new(),
        reading: Mutex::new(()),
    });
    // Made on the first run, and readable by nobody else.
    token(false)?;
    // Watched before it is read, so a write during the first read is heard.
    #[cfg(target_os = "linux")]
    let mut watch = Watch::open(&server);
    server.refresh()?;
    let socket =
        TcpListener::bind(&listen).with_context(|| format!("could not listen on {listen}"))?;
    eprintln!(
        "waybill serve: {} on {listen}{}; pair a phone with waybill pair",
        if tls.now.is_some() { "HTTPS" } else { "HTTP" },
        if demo { ", the demo list" } else { "" },
    );

    // Reread when the database, a note, a claim or the theme changes, on the
    // hour (for the Log's week), when a parked task comes due, when an
    // active claim's process exits, and each minute while it cannot be read.
    let watcher = server.clone();
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        {
            if watch.dirs.is_some() {
                loop {
                    let mut claim_watch = if watcher.demo {
                        None
                    } else {
                        Some(crate::watch::ClaimWatch::snapshot(clock::now()))
                    };
                    let start_hour = clock::now().div_euclid(clock::HOUR);
                    let mut stale = false;
                    loop {
                        let now = clock::now();
                        let (snap, _) = watcher.snap();
                        let mut timeout = crate::watch::until_next_hour(now)
                            .min(crate::watch::until_outdated(&snap, now));
                        if let Some(ct) = claim_watch.as_ref().and_then(|cw| cw.timeout(now)) {
                            timeout = timeout.min(ct);
                        }
                        let Some(w) = watch.dirs.as_ref() else {
                            break;
                        };
                        let (wake, resync) = w.wait(timeout, |name| {
                            name.to_str().is_some_and(|n| n.ends_with(".md"))
                        });
                        match wake {
                            crate::watch::Wake::Closed => return,
                            crate::watch::Wake::Changed => {
                                stale = resync;
                                break;
                            }
                            crate::watch::Wake::Timeout => {
                                let now = clock::now();
                                let (snap, _) = watcher.snap();
                                if now.div_euclid(clock::HOUR) != start_hour || snap.outdated(now) {
                                    break;
                                }
                                if let Some(cw) = claim_watch.as_mut()
                                    && cw.any_changed(now)
                                {
                                    break;
                                }
                                if claim_watch.is_some() {
                                    claim_watch = Some(crate::watch::ClaimWatch::snapshot(now));
                                }
                            }
                        }
                    }
                    // A list that could not be read may come back in another
                    // folder, or as a disk mounted over this one.
                    stale |= watcher.snap().0.error.is_some();
                    watch.follow(&watcher, stale);
                    if let Err(e) = watcher.refresh() {
                        eprintln!("waybill serve: could not reread the list: {e:#}");
                    }
                    if watch.dirs.is_none() {
                        break;
                    }
                }
            }
        }
        // Fallback polling when inotify is unavailable or on non-Linux targets.
        loop {
            let dirs = if watcher.demo {
                Vec::new()
            } else {
                let (_, data, notes) = watcher.config();
                let mut dirs: Vec<PathBuf> = data.into_iter().collect();
                dirs.extend(notes);
                dirs.extend(waybill_core::claim::dirs());
                dirs
            };
            let seen = crate::bar::signature(&dirs);
            for _ in 0..30 {
                std::thread::sleep(Duration::from_secs(2));
                if crate::bar::signature(&dirs) != seen {
                    std::thread::sleep(Duration::from_millis(400));
                    break;
                }
            }
            if let Err(e) = watcher.refresh() {
                eprintln!("waybill serve: could not reread the list: {e:#}");
            }
        }
    });

    let open = Seats::default();
    for tcp in socket.incoming() {
        let Ok(tcp) = tcp else {
            // Out of file descriptors, say: wait for one to come back.
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let peer = tcp.peer_addr().map(|a| a.ip()).ok();
        let Some(seat) = Seat::take(&open, peer) else {
            continue;
        };
        let tls = {
            let cached = server.config.lock().unwrap_or_else(|e| e.into_inner());
            tls.current(&cached.cfg)
        };
        let server = server.clone();
        std::thread::spawn(move || {
            let _seat = seat;
            handle(&server, tcp, tls)
        });
    }
    Ok(())
}

/// The requests being served, by who makes them.
type Seats = Arc<Mutex<HashMap<Option<IpAddr>, usize>>>;

/// One of the requests being served, given back when it is done, a panic
/// included.
struct Seat(Seats, Option<IpAddr>);

impl Seat {
    /// `None` when every seat is taken, or this address has its share.
    fn take(open: &Seats, peer: Option<IpAddr>) -> Option<Seat> {
        let mut by = open.lock().unwrap_or_else(|e| e.into_inner());
        if by.values().sum::<usize>() >= MAX_OPEN {
            return None;
        }
        let mine = by.entry(peer).or_insert(0);
        if *mine >= MAX_PER_PEER {
            return None;
        }
        *mine += 1;
        Some(Seat(open.clone(), peer))
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut by = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = by.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                by.remove(&self.1);
            }
        }
    }
}

/// What `waybill doctor` says about the phone: whether one is paired, and
/// whether HTTPS can start.
pub fn check(cfg: &Config) -> waybill_core::doctor::Check {
    use waybill_core::doctor::Check;
    if let Err(e) = tls_config(cfg) {
        return Check::fail("phone", format!("{e:#}"));
    }
    if !token_file().exists() {
        return Check::info("phone", "not paired; waybill pair shows the link");
    }
    let scheme = if cfg.serve.cert.is_empty() {
        "HTTP"
    } else {
        "HTTPS"
    };
    Check::ok(
        "phone",
        format!("paired; waybill serve speaks {scheme} at {}", url(cfg)),
    )
}

/// A QR code of `link` for the terminal. The link goes in on stdin: it
/// holds the token, and arguments are there for anyone to list.
fn qr(link: &str) -> Option<Vec<u8>> {
    use std::process::Stdio;
    let mut child = std::process::Command::new("qrencode")
        .args(["-t", "ANSIUTF8", "-m", "2"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(link.as_bytes()).ok()?;
    let out = child.wait_with_output().ok()?;
    out.status.success().then_some(out.stdout)
}

/// Prints the pairing link, and a QR code of it when `qrencode` is there.
pub fn pair(fresh: bool, url_override: Option<&str>) -> anyhow::Result<()> {
    let (cfg, problem) = Config::load();
    if let Some(p) = problem {
        eprintln!("waybill: config ignored: {p}");
    }
    let url = url_override
        .map(|u| u.trim_end_matches('/').to_string())
        .unwrap_or_else(|| url(&cfg));
    let link = pair_link(&url, &token(fresh)?);
    if let Some(qr) = qr(&link) {
        std::io::stdout().write_all(&qr)?;
    }
    println!("Scan it with the phone's camera, or open this link on the phone:\n\n{link}\n");
    println!("The phone reaches the list at {url}. Keep `waybill serve` running there.");
    if url.starts_with("http:") {
        println!(
            "That is plain HTTP: anyone on the network can read what passes. \
             Set serve.cert and serve.key to serve HTTPS."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn one_address_cannot_take_every_seat() {
        let open = Seats::default();
        let ip = |n: u8| Some(IpAddr::from([10, 0, 0, n]));
        let held: Vec<Seat> = (0..MAX_OPEN)
            .filter_map(|_| Seat::take(&open, ip(1)))
            .collect();
        assert_eq!(held.len(), MAX_PER_PEER);
        let phone = Seat::take(&open, ip(2));
        assert!(phone.is_some());
        drop((held, phone));
        assert!(open.lock().unwrap().is_empty());
        let many: Vec<Seat> = (0..100).filter_map(|n| Seat::take(&open, ip(n))).collect();
        assert_eq!(many.len(), MAX_OPEN);
    }

    #[test]
    fn a_long_answer_is_packed_for_who_asks() {
        assert!(takes_gzip("gzip"));
        assert!(takes_gzip("br, gzip;q=0.5"));
        assert!(!takes_gzip("identity"));
        assert!(!takes_gzip("gzip;q=0"));
        let body = "waybill ".repeat(1_000);
        let mut out = Vec::new();
        respond(&mut out, 200, &body, true).unwrap();
        let at = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let head = String::from_utf8_lossy(&out[..at]).into_owned();
        assert!(head.contains("Content-Encoding: gzip"));
        assert!(head.contains(&format!("Content-Length: {}\r\n", out.len() - at)));
        let mut back = String::new();
        flate2::read::GzDecoder::new(&out[at..])
            .read_to_string(&mut back)
            .unwrap();
        assert_eq!(back, body);
        let mut plain = Vec::new();
        respond(&mut plain, 200, &body, false).unwrap();
        assert!(plain.ends_with(body.as_bytes()));
    }

    #[test]
    fn a_pair_link_carries_the_server_and_the_token() {
        assert_eq!(
            pair_link("https://box.lan:8446", "ab12"),
            "waybill://pair?url=https%3A%2F%2Fbox.lan%3A8446&token=ab12"
        );
    }

    #[test]
    fn reads_a_request() {
        let raw = b"POST /v1/say?x=1 HTTP/1.1\r\nHost: a\r\nAuthorization: Bearer t0k\r\n\
                    Content-Length: 15\r\n\r\n{\"text\":\"high\"}";
        let r = read_request(&mut &raw[..]).unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/v1/say"));
        assert_eq!(r.query, "x=1");
        assert_eq!(r.auth.as_deref(), Some("Bearer t0k"));
        assert_eq!(r.body, b"{\"text\":\"high\"}");
        assert_eq!(query_u64("after=7&x=1", "after"), Some(7));
    }

    #[test]
    fn the_token_must_match() {
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "abcd"));
    }

    #[test]
    fn a_head_that_never_ends_is_refused() {
        let long = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(40_000));
        assert!(read_request(&mut long.as_bytes()).is_err());
        let ok = "POST /v1/say HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(read_request(&mut ok.as_bytes()).unwrap().body, b"{}");
    }

    #[test]
    fn the_log_takes_one_short_line() {
        assert_eq!(shown("/v1/say"), "/v1/say");
        assert_eq!(shown("a\nb"), "a\\nb");
        assert_eq!(shown(&"x".repeat(500)).len(), 83);
    }

    #[test]
    fn same_screen_ignores_minor_drift_and_catches_real_changes() {
        let now = 1_795_014_000;
        let hour = now / clock::HOUR;
        let snap = waybill_core::demo::snapshot(now, Zone::Fixed(0));
        let palette = Palette::default();
        let options: BTreeMap<String, Vec<String>> = snap
            .cards
            .iter()
            .filter(|c| c.decision && c.ended.is_none())
            .map(|c| (c.uuid.clone(), c.options.clone()))
            .collect();
        let cur = Current {
            version: 1,
            hour,
            palette: palette.clone(),
            options: options.clone(),
            snap: Arc::new(snap.clone()),
            screen: Arc::new(String::new()),
            glance: Arc::new(String::new()),
        };

        // Same hour and tiny urgency bump with same lane order: unchanged.
        let mut drifted = snap.clone();
        drifted.now += 120;
        for c in &mut drifted.cards {
            c.urgency += 0.001;
        }
        assert!(same_screen(&cur, &drifted, &palette, &options, hour));

        // Hour rollover: changed.
        assert!(!same_screen(&cur, &drifted, &palette, &options, hour + 1));

        // Urgency flipping card order inside Ready: changed.
        let mut reordered = snap.clone();
        let ready_idx: Vec<usize> = reordered
            .cards
            .iter()
            .enumerate()
            .filter(|(_, c)| c.lane == waybill_core::model::Lane::Ready)
            .map(|(i, _)| i)
            .collect();
        assert!(ready_idx.len() >= 2);
        let lo = reordered.cards[ready_idx[0]]
            .urgency
            .min(reordered.cards[ready_idx[1]].urgency);
        let hi = reordered.cards[ready_idx[0]]
            .urgency
            .max(reordered.cards[ready_idx[1]].urgency);
        if reordered.cards[ready_idx[0]].urgency == hi {
            reordered.cards[ready_idx[0]].urgency = lo - 10.0;
        } else {
            reordered.cards[ready_idx[1]].urgency = lo - 10.0;
        }
        assert!(!same_screen(&cur, &reordered, &palette, &options, hour));

        // Option change: changed.
        let mut opts2 = options.clone();
        if let Some((_, v)) = opts2.iter_mut().next() {
            v.push("Another".into());
        }
        assert!(!same_screen(&cur, &snap, &palette, &opts2, hour));

        // Card title change: changed.
        let mut retitled = snap.clone();
        retitled.cards[0].title.push('!');
        assert!(!same_screen(&cur, &retitled, &palette, &options, hour));

        // Palette change: changed.
        let mut pal2 = palette.clone();
        pal2.warn = waybill_core::theme::Rgba(1.0, 0.0, 0.0, 1.0);
        assert!(!same_screen(&cur, &snap, &pal2, &options, hour));
    }

    #[test]
    fn once_releases_lock_across_ids_and_dedups_same_id() {
        let server = Arc::new(Server {
            demo: true,
            config: Mutex::new(CachedConfig {
                cfg: Config::default(),
                stamp: crate::watch::config_stamp(),
                data_dir: None,
                notes_dir: None,
            }),
            answered: Mutex::new(Answered {
                in_flight: HashSet::new(),
                done: VecDeque::new(),
            }),
            answered_changed: Condvar::new(),
            current: Mutex::new(Current {
                version: 0,
                hour: 0,
                palette: Palette::default(),
                options: BTreeMap::new(),
                snap: Arc::new(Snapshot::default()),
                screen: Arc::new(String::new()),
                glance: Arc::new(String::new()),
            }),
            changed: Condvar::new(),
            reading: Mutex::new(()),
        });
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let (s1, b1) = (server.clone(), barrier.clone());
        let t1 = std::thread::spawn(move || {
            s1.once(Some("id-a"), || {
                b1.wait();
                (200, "a".into())
            })
        });
        let (s2, b2) = (server.clone(), barrier);
        let t2 = std::thread::spawn(move || {
            s2.once(Some("id-b"), || {
                b2.wait();
                (200, "b".into())
            })
        });
        assert_eq!(t1.join().unwrap(), (200, "a".into()));
        assert_eq!(t2.join().unwrap(), (200, "b".into()));

        // Same id executes once even under concurrent calls.
        let calls = Arc::new(AtomicUsize::new(0));
        let (s3, c3) = (server.clone(), calls.clone());
        let t3 = std::thread::spawn(move || {
            s3.once(Some("same"), || {
                c3.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(80));
                (200, "ok".into())
            })
        });
        let (s4, c4) = (server.clone(), calls.clone());
        let t4 = std::thread::spawn(move || {
            s4.once(Some("same"), || {
                c4.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(80));
                (200, "ok".into())
            })
        });
        assert_eq!(t3.join().unwrap(), (200, "ok".into()));
        assert_eq!(t4.join().unwrap(), (200, "ok".into()));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[cfg(unix)]
    #[test]
    fn ignore_sigpipe_prevents_closed_pipe_crash() {
        use std::os::fd::FromRawFd;
        ignore_sigpipe();
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: pipe writes two valid fds into fds.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // SAFETY: close the read end so writing hits EPIPE.
        unsafe { libc::close(fds[0]) };
        // SAFETY: fds[1] is a valid owned write fd.
        let mut writer = unsafe { std::fs::File::from_raw_fd(fds[1]) };
        let err = respond(&mut writer, 200, "{}", false).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);
    }
}
