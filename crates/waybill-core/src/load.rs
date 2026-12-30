//! Reading the task list: one `task export`, and a look at which notes
//! exist. Read-only; nothing here changes the database.

use crate::clock::Zone;
use crate::config::Config;
use crate::model::{Rules, Snapshot};
use crate::task::Task;
use anyhow::{Context, bail};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

fn command_uses_default_taskrc(program: &str, args: &[&str]) -> bool {
    let is_task = Path::new(program)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("task") || n.eq_ignore_ascii_case("task.exe"));
    is_task && !args.iter().any(|a| a.starts_with("rc:"))
}

/// Creates a minimal default `taskrc` (with Waybill's UDAs) and its data
/// directory when `taskrc` does not already exist. Uses `create_new` so
/// concurrent readers (`waybill bar` and `waybill-board`) cannot clobber each
/// other or an existing config. Returns `Ok(true)` if this call created the
/// file, `Ok(false)` if it already existed.
pub fn write_default_taskrc(taskrc: &Path, data_dir: &Path) -> std::io::Result<bool> {
    use std::io::Write;
    std::fs::create_dir_all(data_dir)?;
    if let Some(parent) = taskrc.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(taskrc)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e),
    };
    let contents = format!(
        "# Created by Waybill on first run.\n\
         data.location={}\n\
         news.version=3.6.0\n\
         uda.ref.type=string\n\
         uda.ref.label=Ref\n\
         uda.resolution.type=string\n\
         uda.resolution.label=Resolution\n\
         uda.dupof.type=string\n\
         uda.dupof.label=Dup of\n",
        data_dir.display()
    );
    file.write_all(contents.as_bytes())?;
    Ok(true)
}

fn ensure_default_taskrc(program: &str, args: &[&str]) {
    if std::env::var_os("TASKRC").is_some_and(|v| !v.is_empty()) {
        return;
    }
    if !command_uses_default_taskrc(program, args) {
        return;
    }
    let xdg_rc = crate::paths::xdg_config().join("task").join("taskrc");
    let home_rc = crate::paths::home().join(".taskrc");
    if xdg_rc.exists() || home_rc.exists() {
        return;
    }
    let ok = Command::new(crate::paths::expand(program))
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        return;
    }
    let taskrc = if cfg!(windows) { home_rc } else { xdg_rc };
    let data_dir = std::env::var_os("TASKDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::paths::xdg_data().join("task"));
    // As new as its taskrc, the list is empty and not missing: Taskwarrior
    // makes one on the first command that may.
    if write_default_taskrc(&taskrc, &data_dir).is_ok_and(|new| new) {
        let _ = Command::new(crate::paths::expand(program))
            .arg("_version")
            .output();
    }
}

/// A `task` command, as `task.command` has it. A config that did not load
/// runs none: its defaults may name another list, or make one.
pub(crate) fn command(cfg: &Config) -> anyhow::Result<Command> {
    if let Some(why) = unloaded(cfg) {
        bail!(why);
    }
    let mut words = cfg.task.command.split_whitespace();
    let Some(program) = words.next() else {
        bail!("task.command is empty");
    };
    let args: Vec<&str> = words.collect();
    ensure_default_taskrc(program, &args);
    let mut c = Command::new(crate::paths::expand(program));
    c.args(&args);
    // Quiet, no id renumbering as a side effect, and one JSON array.
    c.args([
        "rc.verbose=nothing",
        "rc.gc=off",
        "rc.confirmation=off",
        "rc.json.array=on",
    ]);
    Ok(c)
}

/// A command for the list there is, which must not make one: Taskwarrior
/// would otherwise put an empty database where the folder has gone (a disk
/// not mounted, a folder moved), and every screen would say all is calm.
/// Only adding a task makes a list.
pub(crate) fn command_on_a_list(cfg: &Config) -> anyhow::Result<Command> {
    let mut c = command(cfg)?;
    c.arg("rc.exit.on.missing.db=on");
    Ok(c)
}

/// There is no database where the taskrc says the list is.
#[derive(Debug)]
pub struct NoList(pub PathBuf);

impl std::fmt::Display for NoList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "there is no task list in {} yet; the first task you add makes one. If there was \
             one, the folder has moved or its disk is not mounted",
            crate::paths::tilde(&self.0)
        )
    }
}

impl std::error::Error for NoList {}

/// The folder a read looked for a list in, when there is none there.
pub(crate) fn no_list(why: &anyhow::Error) -> Option<PathBuf> {
    let db = no_list_in(&format!("{why:#}"))?;
    (!db.exists()).then(|| db.parent().map(Path::to_path_buf))?
}

/// Says so in Waybill's words when a command failed for want of a list.
pub(crate) fn or_no_list(said: anyhow::Result<String>) -> anyhow::Result<String> {
    said.map_err(|e| match no_list(&e) {
        Some(dir) => NoList(dir).into(),
        None => e,
    })
}

/// `task <args>`, for what does not need a list, like a setting. Taskwarrior
/// makes a database wherever it finds none, whatever it is asked, so where
/// there is no list it is asked again with an empty folder of its own to put
/// one in.
pub(crate) fn ask(cfg: &Config, args: &[&str]) -> anyhow::Result<String> {
    let mut c = command_on_a_list(cfg)?;
    c.args(args);
    match read(c) {
        Err(e) if no_list(&e).is_some() => {
            // Its own for each asking: two may be under way at once.
            static ASKED: AtomicU32 = AtomicU32::new(0);
            let own = std::env::temp_dir().join(format!(
                "waybill-no-list-{}-{}",
                std::process::id(),
                ASKED.fetch_add(1, Ordering::Relaxed)
            ));
            let mut c = command(cfg)?;
            c.arg(format!("rc.data.location={}", own.display()));
            c.args(args);
            let said = read(c);
            let _ = std::fs::remove_dir_all(&own);
            said
        }
        said => said,
    }
}

/// The database Taskwarrior says it could not open.
fn no_list_in(said: &str) -> Option<PathBuf> {
    const DB: &str = "taskchampion.sqlite3";
    let (_, rest) = said.split_once("unable to open database file: ")?;
    let (dir, _) = rest.split_once(DB)?;
    Some(Path::new(dir).join(DB))
}

/// How long a command that only reads may take. A hook or a lock that never
/// lets go would otherwise leave every screen on its last state for good.
const PATIENCE: Duration = Duration::from_secs(30);

/// How long what a finished command says on stderr is waited for. A hook that
/// leaves a job behind keeps that pipe open for as long as the job runs.
const LAST_WORDS: Duration = Duration::from_millis(250);

/// Runs a command that only reads the list, and gives up on it after a
/// while. One that writes is left to finish: stopping it halfway could leave
/// half a change.
pub(crate) fn read(c: Command) -> anyhow::Result<String> {
    read_within(c, PATIENCE)
}

fn read_within(mut c: Command, patience: Duration) -> anyhow::Result<String> {
    let child = piped(&mut c, std::process::Stdio::null())?;
    match outcome(child, Some(patience))? {
        Some(out) => checked(&c, out),
        None => bail!(
            "{:?} did not answer in {} seconds",
            c.get_program(),
            patience.as_secs()
        ),
    }
}

fn piped(c: &mut Command, stdin: std::process::Stdio) -> anyhow::Result<std::process::Child> {
    use std::process::Stdio;
    c.stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("could not run {:?}", c.get_program()))
}

/// Everything a command printed and how it ended, or `None` when it took
/// longer than `patience` and was stopped.
fn outcome(
    mut child: std::process::Child,
    patience: Option<Duration>,
) -> std::io::Result<Option<std::process::Output>> {
    use std::io::Read;
    use std::sync::{Arc, Mutex, mpsc};
    type Heard = (Arc<Mutex<Vec<u8>>>, mpsc::Receiver<()>);
    fn listen(pipe: Option<impl Read + Send + 'static>) -> Heard {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = mpsc::channel();
        let into = bytes.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0; 64 * 1024];
            if let Some(mut p) = pipe {
                loop {
                    match p.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let mut all = into.lock().unwrap_or_else(|e| e.into_inner());
                            all.extend_from_slice(&buf[..n]);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            }
            let _ = tx.send(());
        });
        (bytes, rx)
    }
    let taken = |bytes: Arc<Mutex<Vec<u8>>>| {
        std::mem::take(&mut *bytes.lock().unwrap_or_else(|e| e.into_inner()))
    };
    let until = patience.map(|p| Instant::now() + p);
    let (stdout, out_done) = listen(child.stdout.take());
    let (stderr, err_done) = listen(child.stderr.take());
    let answered = match until {
        Some(at) => out_done
            .recv_timeout(at.saturating_duration_since(Instant::now()))
            .is_ok(),
        None => out_done.recv().is_ok(),
    };
    let mut status = None;
    if answered {
        status = match until {
            None => Some(child.wait()?),
            Some(at) => loop {
                if let Some(s) = child.try_wait()? {
                    break Some(s);
                }
                if Instant::now() >= at {
                    break None;
                }
                std::thread::sleep(Duration::from_millis(1));
            },
        };
    }
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(None);
    };
    let _ = err_done.recv_timeout(LAST_WORDS);
    Ok(Some(std::process::Output {
        status,
        stdout: taken(stdout),
        stderr: taken(stderr),
    }))
}

pub(crate) fn run(mut c: Command) -> anyhow::Result<String> {
    let child = piped(&mut c, std::process::Stdio::null())?;
    let out = outcome(child, None)?.context("it was stopped")?;
    checked(&c, out)
}

/// The same, with `input` on the command's stdin.
pub(crate) fn run_with(mut c: Command, input: &str) -> anyhow::Result<String> {
    use std::io::Write;
    let mut child = piped(&mut c, std::process::Stdio::piped())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes())?;
    }
    let out = outcome(child, None)?.context("it was stopped")?;
    checked(&c, out)
}

/// A command's output, or why it failed: Taskwarrior says some of its
/// reasons on stdout.
fn checked(c: &Command, out: std::process::Output) -> anyhow::Result<String> {
    if !out.status.success() {
        let said = [&out.stderr, &out.stdout]
            .map(|s| String::from_utf8_lossy(s).trim().to_string())
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        let said = match (said.is_empty(), out.status.code()) {
            (false, _) => said,
            (true, Some(code)) => format!("exit status {code}, with nothing said"),
            (true, None) => "it was stopped".to_string(),
        };
        bail!("{:?} failed: {said}", c.get_program());
    }
    Ok(String::from_utf8(out.stdout)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

/// Filter for `waybill bar`: open tasks plus tasks closed since yesterday.
pub const FILTER_BAR: &[&str] = &[
    "(",
    "status:pending",
    "or",
    "status:waiting",
    "or",
    "end.after:today-1d",
    ")",
];

/// Filter for single-task CLI commands: open tasks plus the last week's closes.
pub const FILTER_RECENT: &[&str] = &[
    "(",
    "status:pending",
    "or",
    "status:waiting",
    "or",
    "end.after:today-8d",
    ")",
];

/// Filter for `waybill lint`: open tasks plus completed tasks within `DROP_LOOKBACK`.
pub const FILTER_LINT: &[&str] = &[
    "(",
    "status:pending",
    "or",
    "status:waiting",
    "or",
    "end.after:today-15d",
    ")",
];

/// Filter for the board and phone server: open tasks plus the charts' 42-day window.
pub const FILTER_BOARD: &[&str] = &[
    "(",
    "status:pending",
    "or",
    "status:waiting",
    "or",
    "end.after:today-43d",
    "or",
    "modified.after:today-43d",
    ")",
];

/// Filter for open tasks only (`waybill find` without `--all`).
pub const FILTER_OPEN: &[&str] = &["(", "status:pending", "or", "status:waiting", ")"];

pub(crate) fn export_command(cfg: &Config, filter: &[&str]) -> anyhow::Result<Command> {
    let mut c = command_on_a_list(cfg)?;
    c.args(filter);
    c.arg("export");
    Ok(c)
}

/// Tasks matching a Taskwarrior filter expression.
pub fn export_filtered(cfg: &Config, filter: &[&str]) -> anyhow::Result<Vec<Task>> {
    let said = or_no_list(read(export_command(cfg, filter)?))?;
    crate::task::parse(&said).context("task export did not print the JSON Waybill reads")
}

/// Every task Taskwarrior knows.
pub fn export(cfg: &Config) -> anyhow::Result<Vec<Task>> {
    export_filtered(cfg, &[])
}

pub fn export_bar(cfg: &Config) -> anyhow::Result<Vec<Task>> {
    export_filtered(cfg, FILTER_BAR)
}

pub fn export_board(cfg: &Config) -> anyhow::Result<Vec<Task>> {
    export_filtered(cfg, FILTER_BOARD)
}

pub fn export_recent(cfg: &Config) -> anyhow::Result<Vec<Task>> {
    export_filtered(cfg, FILTER_RECENT)
}

pub fn export_lint(cfg: &Config) -> anyhow::Result<Vec<Task>> {
    export_filtered(cfg, FILTER_LINT)
}

pub fn export_open(cfg: &Config) -> anyhow::Result<Vec<Task>> {
    export_filtered(cfg, FILTER_OPEN)
}

/// One task as Taskwarrior exports it, every field kept.
pub(crate) fn export_raw(cfg: &Config, uuid: &str) -> anyhow::Result<serde_json::Value> {
    let mut c = command_on_a_list(cfg)?;
    c.args([uuid, "export"]);
    let said = or_no_list(run(c))?;
    let all: Vec<serde_json::Value> = serde_json::from_str(&crate::task::printable(&said))
        .context("task export did not print the JSON Waybill reads")?;
    all.into_iter()
        .next()
        .with_context(|| format!("no task {uuid}"))
}

/// Taskwarrior's `data.location`, whether or not a list is there yet.
pub fn data_dir(cfg: &Config) -> Option<PathBuf> {
    let mut c = command_on_a_list(cfg).ok()?;
    c.args(["_get", "rc.data.location"]);
    match read(c) {
        Ok(out) => {
            let dir = out.trim();
            (!dir.is_empty()).then(|| crate::paths::expand(dir))
        }
        Err(e) => no_list(&e),
    }
}

/// The file Taskwarrior reads its settings from, `data.location` among them.
pub fn taskrc(cfg: &Config) -> PathBuf {
    let named = cfg
        .task
        .command
        .split_whitespace()
        .filter_map(|w| w.strip_prefix("rc:"))
        .next_back()
        .map(String::from)
        .or_else(|| std::env::var("TASKRC").ok())
        .filter(|p| !p.is_empty());
    if let Some(p) = named {
        return crate::paths::expand(&p);
    }
    let home = crate::paths::home().join(".taskrc");
    if home.exists() {
        home
    } else {
        crate::paths::xdg_config().join("task").join("taskrc")
    }
}

/// Where the list is: its folder and the notes beside it. Taskwarrior is
/// asked once, and again (`follow`) when its settings changed or the folder
/// has gone or is another one, so a screen that runs for days goes where the
/// list goes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Folders {
    pub data: Option<PathBuf>,
    pub notes: Option<PathBuf>,
    /// Which folder `data` was: a link can be pointed elsewhere and a disk
    /// mounted over it, under the same name.
    which: Option<FolderId>,
    settings: Vec<Setting>,
}

/// A file Taskwarrior reads its settings from: when it was last changed,
/// and its size.
type Setting = (PathBuf, Option<(SystemTime, u64)>);

#[cfg(unix)]
type FolderId = (u64, u64);
#[cfg(not(unix))]
type FolderId = PathBuf;

/// What tells one folder from another of the same name.
fn folder_id(dir: &Path) -> Option<FolderId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(dir).ok().filter(|m| m.is_dir())?;
        Some((m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    std::fs::canonicalize(dir).ok().filter(|d| d.is_dir())
}

impl Folders {
    pub fn find(cfg: &Config) -> Folders {
        // Before Taskwarrior is asked: an edit while it answers counts.
        let settings = settings(cfg);
        let data = data_dir(cfg);
        let notes = notes_dir_from(cfg, data.as_deref());
        Folders {
            which: data.as_deref().and_then(folder_id),
            data,
            notes,
            settings,
        }
    }

    /// Says whether the list is somewhere else now.
    pub fn follow(&mut self, cfg: &Config) -> bool {
        let which = self.data.as_deref().and_then(folder_id);
        let there = which.is_some() && which == self.which;
        if cfg.broken.is_some() || (there && self.settings == settings(cfg)) {
            return false;
        }
        let old = std::mem::replace(self, Folders::find(cfg));
        (&old.data, &old.notes, &old.which) != (&self.data, &self.notes, &self.which)
    }
}

/// The taskrc and the files it includes.
fn settings(cfg: &Config) -> Vec<Setting> {
    let mut files = vec![taskrc(cfg)];
    let mut at = 0;
    while let Some(file) = files.get(at).cloned() {
        at += 1;
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some(name) = line.strip_prefix("include ") else {
                continue;
            };
            // `join` keeps an absolute path as it is.
            let beside = file.parent().unwrap_or(Path::new(""));
            let named = beside.join(crate::paths::expand(name.trim()));
            if files.len() < 32 && !files.contains(&named) {
                files.push(named);
            }
        }
    }
    let stamp = |f: &Path| {
        let m = std::fs::metadata(f).ok()?;
        Some((m.modified().ok()?, m.len()))
    };
    files
        .into_iter()
        .map(|f| {
            let at = stamp(&f);
            (f, at)
        })
        .collect()
}

/// A file that reading the list touches: SQLite's shared-memory index, or a
/// journal with nothing in it. Taking one for a change would have each
/// reader wake the others for as long as two are running. (A reader also
/// opens a journal with something in it for writing, and closes it as it
/// was: watch for what is written, not for a file being closed.)
pub fn reader_file(path: &Path) -> bool {
    let name = path.to_string_lossy();
    name.ends_with("-shm")
        || (name.ends_with("-wal") && std::fs::metadata(path).map_or(0, |m| m.len()) == 0)
}

/// The folder of `<uuid>.md` notes, deriving from an already-fetched `data_dir`
/// when `notes.dir` is empty.
pub fn notes_dir_from(cfg: &Config, data_dir: Option<&Path>) -> Option<PathBuf> {
    if cfg.notes.dir.trim().is_empty() {
        data_dir.map(|d| d.join("notes"))
    } else {
        Some(crate::paths::expand(&cfg.notes.dir))
    }
}

/// The folder of `<uuid>.md` notes.
pub fn notes_dir(cfg: &Config) -> Option<PathBuf> {
    if cfg.notes.dir.trim().is_empty() {
        notes_dir_from(cfg, data_dir(cfg).as_deref())
    } else {
        notes_dir_from(cfg, None)
    }
}

/// The uuids that have a note.
pub fn noted(dir: &Path) -> HashSet<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            name.to_str()?.strip_suffix(".md").map(String::from)
        })
        .collect()
}

pub fn rules(cfg: &Config) -> Rules {
    Rules {
        hands: cfg.tags.hands.clone(),
        decision: cfg.tags.decision.clone(),
        alarm: cfg.tags.alarm.clone(),
        heads_up: cfg.tags.heads_up.clone(),
    }
}

/// What the screens show when the config did not load. Its defaults name
/// other tags and maybe another list, so what they would draw could say that
/// nothing waits on the user when something does.
fn unconfigured(cfg: &Config, now: i64, zone: Zone) -> Option<Snapshot> {
    unloaded(cfg).map(|why| Snapshot::failed(now, zone, why))
}

/// Why the config did not load, when it did not.
pub(crate) fn unloaded(cfg: &Config) -> Option<String> {
    let why = cfg.broken.as_deref()?;
    let file = crate::paths::tilde(&crate::paths::config_file());
    Some(format!("{file} did not load: {}", why.trim()))
}

/// The whole read: filtered 43-day export, notes, model. A failure comes back
/// as a snapshot that says why, so the board has something to show.
pub fn snapshot(cfg: &Config, notes: Option<&Path>, now: i64, zone: Zone) -> Snapshot {
    if let Some(s) = unconfigured(cfg, now, zone) {
        return s;
    }
    match export_board(cfg) {
        Ok(tasks) => {
            let noted = notes.map(noted).unwrap_or_default();
            let mut snap = crate::model::build(&tasks, &noted, &rules(cfg), now, zone);
            crate::claim::apply(&mut snap, &crate::claim::list(), crate::claim::boot_time());
            if let Some(dir) = notes {
                crate::model::read_choices(&mut snap, |c| crate::act::read_note(dir, &c.uuid));
            }
            snap.queue = crate::feeds::collect(cfg, now);
            snap
        }
        Err(e) => Snapshot::failed(now, zone, format!("{e:#}")),
    }
}

/// Lightweight read for single-task CLI commands: open tasks plus the last
/// week's closes, skipping lines, log, pulse history, and full note scanning.
pub fn snapshot_light(cfg: &Config, now: i64, zone: Zone) -> Snapshot {
    match export_recent(cfg) {
        Ok(tasks) => {
            let empty = HashSet::new();
            let mut snap = crate::model::build_light(&tasks, &empty, &rules(cfg), now, zone);
            crate::claim::apply(&mut snap, &crate::claim::list(), crate::claim::boot_time());
            snap
        }
        Err(e) => Snapshot::failed(now, zone, format!("{e:#}")),
    }
}

/// Minimal read for `waybill bar`: open tasks plus today's closes, skipping
/// lines, log, pulse history, and scanning the notes directory. Reads only
/// open decision notes directly so `Verdict::Picks` vs `Verdict::Send` stays
/// exact.
pub fn bar_snapshot(cfg: &Config, notes: Option<&Path>, now: i64, zone: Zone) -> Snapshot {
    if let Some(s) = unconfigured(cfg, now, zone) {
        return s;
    }
    match export_bar(cfg) {
        Ok(tasks) => {
            let mut snap = crate::model::build_bar(&tasks, &rules(cfg), now, zone);
            crate::claim::apply(&mut snap, &crate::claim::list(), crate::claim::boot_time());
            if let Some(dir) = notes {
                for c in snap
                    .cards
                    .iter_mut()
                    .filter(|c| c.decision && c.ended.is_none())
                {
                    if let Some(md) = crate::act::read_note(dir, &c.uuid) {
                        c.pick = crate::note::choices(&md).pick;
                    }
                }
            }
            snap
        }
        Err(e) => Snapshot::failed(now, zone, format!("{e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_read_that_hangs_is_given_up_on() {
        let sh = |script: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            c
        };
        let started = Instant::now();
        // The sleeper keeps the pipes open after the shell itself is gone.
        let e = read_within(sh("sleep 20 & wait"), Duration::from_millis(200)).unwrap_err();
        assert!(e.to_string().contains("did not answer"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(read(sh("echo hi")).unwrap(), "hi\n");
        let e = read(sh("echo no >&2; exit 3")).unwrap_err();
        assert!(e.to_string().ends_with("failed: no"), "{e}");
    }

    /// A hook may start a sync and leave it running with the command's
    /// stderr, which then stays open for as long as the sync takes.
    #[cfg(unix)]
    #[test]
    fn a_job_a_hook_leaves_behind_is_not_waited_for() {
        let left = |then: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", &format!("sleep 20 >/dev/null & {then}")]);
            c
        };
        let started = Instant::now();
        assert_eq!(read(left("echo hi")).unwrap(), "hi\n");
        assert_eq!(run(left("echo hi")).unwrap(), "hi\n");
        assert_eq!(run_with(left("cat"), "in").unwrap(), "in");
        let e = run(left("echo no >&2; exit 3")).unwrap_err();
        assert!(e.to_string().ends_with("failed: no"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn filtered_export_preserves_command_flags_and_filter_order() {
        let mut cfg = Config::default();
        cfg.task.command = "task rc:/tmp/test.rc".into();
        let args_of = |filter: &[&str]| -> Vec<String> {
            export_command(&cfg, filter)
                .unwrap()
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let bar = args_of(FILTER_BAR);
        assert_eq!(bar[0], "rc:/tmp/test.rc");
        assert!(bar.contains(&"rc.gc=off".to_string()));
        assert!(bar.contains(&"rc.verbose=nothing".to_string()));
        assert!(bar.contains(&"rc.confirmation=off".to_string()));
        assert!(bar.contains(&"rc.json.array=on".to_string()));
        assert_eq!(
            &bar[6..],
            &[
                "(",
                "status:pending",
                "or",
                "status:waiting",
                "or",
                "end.after:today-1d",
                ")",
                "export",
            ]
        );
        let board = args_of(FILTER_BOARD);
        assert_eq!(
            &board[6..],
            &[
                "(",
                "status:pending",
                "or",
                "status:waiting",
                "or",
                "end.after:today-43d",
                "or",
                "modified.after:today-43d",
                ")",
                "export",
            ]
        );
        let recent = args_of(FILTER_RECENT);
        assert!(recent.contains(&"end.after:today-8d".to_string()));
        assert_eq!(recent.last().map(String::as_str), Some("export"));
        let lint = args_of(FILTER_LINT);
        assert!(lint.contains(&"end.after:today-15d".to_string()));
        let full = args_of(&[]);
        assert_eq!(full.len(), 7);
        assert_eq!(full.last().map(String::as_str), Some("export"));
    }

    #[test]
    fn notes_dir_from_uses_given_data_dir_or_override() {
        let mut cfg = Config::default();
        assert_eq!(
            notes_dir_from(&cfg, Some(Path::new("/tmp/taskdata"))),
            Some(PathBuf::from("/tmp/taskdata/notes"))
        );
        assert_eq!(notes_dir_from(&cfg, None), None);
        cfg.notes.dir = "/tmp/custom-notes".into();
        assert_eq!(
            notes_dir_from(&cfg, None),
            Some(PathBuf::from("/tmp/custom-notes"))
        );
    }

    #[test]
    fn default_taskrc_bootstrap_is_atomic_and_respects_custom_commands() {
        assert!(command_uses_default_taskrc("task", &[]));
        assert!(command_uses_default_taskrc("/usr/bin/task", &[]));
        assert!(command_uses_default_taskrc("TASK.EXE", &[]));
        assert!(!command_uses_default_taskrc("task", &["rc:/tmp/custom.rc"]));
        assert!(!command_uses_default_taskrc(
            "/nonexistent/waybill-doctor-task",
            &[]
        ));

        let dir = std::env::temp_dir().join(format!("waybill-taskrc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rc = dir.join("config/task/taskrc");
        let data = dir.join("data/task");

        assert!(write_default_taskrc(&rc, &data).unwrap());
        assert!(data.is_dir());
        let first = std::fs::read_to_string(&rc).unwrap();
        assert!(first.contains(&format!("data.location={}", data.display())));
        assert!(first.contains("uda.ref.type=string"));
        assert!(first.contains("uda.resolution.type=string"));
        assert!(first.contains("uda.dupof.type=string"));

        std::fs::write(&rc, "# custom\n").unwrap();
        assert!(!write_default_taskrc(&rc, &data).unwrap());
        assert_eq!(std::fs::read_to_string(&rc).unwrap(), "# custom\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
