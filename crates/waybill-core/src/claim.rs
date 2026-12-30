//! Who holds a started task. `waybill next` and `waybill start` leave a
//! claim: a small file in the runtime directory naming the session that
//! started the task. The runtime directory does not survive a reboot and a
//! claim does not outlive its process, so a started task whose claim is dead
//! is a start somebody left behind. A task the user started by hand is
//! theirs until they stop it, so that claim is kept in the state directory,
//! which does survive one.

use crate::model::{Lane, Snapshot};
use crate::process;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub uuid: String,
    /// The session's process, when one could be found.
    pub pid: Option<i32>,
    /// That process's start time, so a reused pid is not mistaken for it.
    /// Its unit is the platform's own (see `process`).
    pub born: Option<u64>,
    /// "claude in waybill (main)".
    pub who: String,
    /// The harness's own name for the session, when it has one.
    pub session: String,
    pub cwd: String,
    pub since: i64,
    /// The last time the holder did anything with the task.
    pub touched: i64,
    /// The pid namespace `pid` counts in, where there are such things. A
    /// pid from another one says nothing about this machine's processes.
    #[serde(default)]
    pub ns: String,
    /// A person started it at a screen. Nothing stops it for them.
    #[serde(default)]
    pub person: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HoldState {
    /// A live session holds it.
    Held,
    /// Started without a claim (by hand, or by a session that does not use
    /// Waybill). Nobody can say who has it.
    Unclaimed,
    /// Its session is gone, or it was started before the machine booted.
    Stale,
}

/// What a started card says about its holder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    pub state: HoldState,
    pub who: String,
    pub session: String,
    /// The user started it themselves, at a screen.
    #[serde(default)]
    pub person: bool,
}

/// A claim whose process can't be looked up goes stale after this long
/// without a touch.
pub const QUIET: i64 = 12 * 3_600;

/// How much later than its claim a start may be stamped and still be the
/// one the claim is for: a pick-up takes the claim's time first, and may
/// wait for the write lock before it starts the task.
const SLACK: i64 = 120;

pub fn dir() -> PathBuf {
    crate::paths::runtime_dir().join("claims")
}

/// Where the claims of tasks the user started by hand are.
pub fn person_dir() -> PathBuf {
    crate::paths::state_dir().join("claims")
}

/// Every folder claims are in, for whoever watches them.
pub fn dirs() -> [PathBuf; 2] {
    [dir(), person_dir()]
}

fn path(dir: &Path, uuid: &str) -> PathBuf {
    dir.join(format!("{uuid}.json"))
}

pub fn write_in(dir: &Path, c: &Claim) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    crate::paths::write_whole(
        &path(dir, &c.uuid),
        &serde_json::to_string(c).unwrap_or_default(),
    )
}

pub fn read_in(dir: &Path, uuid: &str) -> Option<Claim> {
    serde_json::from_str(&std::fs::read_to_string(path(dir, uuid)).ok()?).ok()
}

pub fn remove_in(dir: &Path, uuid: &str) {
    let _ = std::fs::remove_file(path(dir, uuid));
}

pub fn list_in(dir: &Path) -> Vec<Claim> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok())
        .collect()
}

pub fn list() -> Vec<Claim> {
    let mut all = list_in(&dir());
    all.extend(list_in(&person_dir()));
    all
}

pub fn remove(uuid: &str) {
    remove_in(&dir(), uuid);
    remove_in(&person_dir(), uuid);
}

/// Agents, which are the session wherever they are in the chain: a launcher
/// nearer to the command is only how the agent ran it.
const AGENTS: [&str; 9] = [
    "claude",
    "codex",
    "opencode",
    "gemini",
    "aider",
    "goose",
    "amp",
    "cursor-agent",
    "crush",
];

/// Programs that only pass a command along. The session is above them.
const WRAPPERS: [&str; 33] = [
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "env",
    "timeout",
    "nice",
    "lowprio",
    "sudo",
    "time",
    "xargs",
    "make",
    "just",
    "systemd-run",
    "waybill",
    "bwrap",
    "firejail",
    "unshare",
    "nsenter",
    "setsid",
    "nohup",
    "stdbuf",
    "flock",
    "script",
    "doas",
    "runuser",
    "su",
    "direnv",
    "mise",
    "parallel",
    "yard",
    "broker",
];

/// Where a chain of processes ends: these start sessions and hold none, and
/// live as long as the machine or the login does.
const ROOTS: [&str; 3] = ["systemd", "init", "launchd"];

/// Windows shells and launchers, which pass a command along the same way.
#[cfg(windows)]
const WINDOWS_WRAPPERS: [&str; 4] = ["cmd", "powershell", "pwsh", "conhost"];

/// Whether `comm` only passes a command along. Windows names programs
/// without regard to case.
fn wrapper(comm: &str) -> bool {
    #[cfg(windows)]
    return WRAPPERS
        .iter()
        .chain(&WINDOWS_WRAPPERS)
        .any(|w| w.eq_ignore_ascii_case(comm));
    #[cfg(not(windows))]
    WRAPPERS.contains(&comm)
}

/// The process that asked: the nearest agent above this one, else the
/// nearest ancestor that is not a shell or a wrapper. `None` when the chain
/// runs out (a command typed at a login shell has no session above it).
pub fn holder() -> Option<(i32, u64, String)> {
    let mut chain = Vec::new();
    let mut pid = process::parent();
    while pid > 1 && chain.len() < 32 {
        let Some((comm, parent, born)) = process::stat(pid) else {
            break;
        };
        chain.push((pid, born, comm));
        pid = parent;
    }
    pick_holder(chain)
}

/// The session in a chain of processes, the nearest first.
fn pick_holder(chain: Vec<(i32, u64, String)>) -> Option<(i32, u64, String)> {
    let agent = |comm: &str| AGENTS.iter().any(|a| a.eq_ignore_ascii_case(comm));
    let end = chain
        .iter()
        .position(|(_, _, comm)| ROOTS.contains(&comm.as_str()))
        .unwrap_or(chain.len());
    let chain = &chain[..end];
    let at = chain
        .iter()
        .position(|(_, _, comm)| agent(comm))
        .or_else(|| chain.iter().position(|(_, _, comm)| !wrapper(comm)))?;
    chain.get(at).cloned()
}

/// The branch checked out at `dir`, read from `.git` without running git.
pub fn branch(dir: &Path) -> Option<String> {
    let mut at = Some(dir);
    while let Some(d) = at {
        let dot = d.join(".git");
        if dot.is_dir() {
            return head(&dot.join("HEAD"));
        }
        // A worktree's `.git` is a file that points at its own git folder.
        if let Ok(text) = std::fs::read_to_string(&dot) {
            let gitdir = text.trim().strip_prefix("gitdir:")?.trim();
            return head(&d.join(gitdir).join("HEAD"));
        }
        at = d.parent();
    }
    None
}

fn head(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    text.trim()
        .strip_prefix("ref: refs/heads/")
        .map(String::from)
}

/// The harness's name for the session this runs in, or nothing.
fn session() -> String {
    [
        "WAYBILL_SESSION",
        "T3CODE_THREAD_ID",
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_SESSION_ID",
    ]
    .iter()
    .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
    .unwrap_or_default()
}

/// Whether `name` is the session this runs in.
pub fn mine(name: &str) -> bool {
    !name.is_empty() && name == session()
}

/// Claims `uuid` for the session that ran this command.
pub fn take(uuid: &str, now: i64) -> Claim {
    let cwd = std::env::current_dir().unwrap_or_default();
    let found = holder();
    let folder = cwd
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut who = match &found {
        Some((_, _, comm)) => format!("{comm} in {folder}"),
        None => format!("a shell in {folder}"),
    };
    if let Some(b) = branch(&cwd) {
        who.push_str(&format!(" ({b})"));
    }
    let claim = Claim {
        uuid: uuid.to_string(),
        pid: found.as_ref().map(|f| f.0),
        born: found.as_ref().map(|f| f.1),
        who,
        session: session(),
        cwd: cwd.to_string_lossy().into_owned(),
        since: now,
        touched: now,
        ns: process::namespace(),
        person: false,
    };
    // One holder: the user's own claim ends when a session takes the task.
    remove_in(&person_dir(), uuid);
    let _ = write_in(&dir(), &claim);
    claim
}

/// Claims `uuid` for a person rather than a process: the board does this
/// when the user starts a task by hand. It lives until they stop it, through
/// a reboot too.
pub fn take_as(uuid: &str, who: &str, now: i64) -> Claim {
    let claim = Claim {
        uuid: uuid.to_string(),
        pid: None,
        born: None,
        who: who.to_string(),
        session: String::new(),
        cwd: String::new(),
        since: now,
        touched: now,
        ns: String::new(),
        person: true,
    };
    remove_in(&dir(), uuid);
    let _ = write_in(&person_dir(), &claim);
    claim
}

/// Marks the claim as still in use.
pub fn touch(uuid: &str, now: i64) {
    for dir in [dir(), person_dir()] {
        if let Some(mut c) = read_in(&dir, uuid) {
            c.touched = now;
            let _ = write_in(&dir, &c);
        }
    }
}

/// `touch`, from the session at work on the task. One that was restarted
/// runs under a new process: when the claim names this session and its old
/// process is gone, the claim moves to the new one.
pub fn keep(uuid: &str, now: i64) {
    if let Some(c) = read_in(&dir(), uuid)
        && let Some(moved) = resumed(&c, &session(), now, holder)
    {
        let _ = write_in(&dir(), &moved);
        return;
    }
    touch(uuid, now);
}

/// The claim under the process `found` names, when `session` made it and
/// the process it had is gone.
fn resumed(
    c: &Claim,
    session: &str,
    now: i64,
    found: impl FnOnce() -> Option<(i32, u64, String)>,
) -> Option<Claim> {
    if c.person || session.is_empty() || c.session != session || alive(c, now) {
        return None;
    }
    let found = found();
    Some(Claim {
        pid: found.as_ref().map(|f| f.0),
        born: found.as_ref().map(|f| f.1),
        ns: process::namespace(),
        touched: now,
        ..c.clone()
    })
}

/// Whether the claim's holder still has the task: a person until they stop
/// it, a process as long as it is the one that made the claim. A process
/// that can't be looked up from here lives by its last touch.
pub fn alive(c: &Claim, now: i64) -> bool {
    match (c.pid, c.born) {
        _ if c.person => true,
        (Some(pid), Some(born)) if c.ns.is_empty() || c.ns == process::namespace() => {
            process::stat(pid).is_some_and(|(_, _, b)| b == born)
        }
        _ => now - c.touched < QUIET,
    }
}

/// When this machine booted.
pub fn boot_time() -> Option<i64> {
    process::boot_time()
}

/// What a started task's card should say, given its claim (and whether the
/// claim's process lives) and when the machine booted.
pub fn judge(started: i64, claim: Option<(&Claim, bool)>, boot: Option<i64>) -> Hold {
    match claim {
        Some((c, live)) => Hold {
            state: if live {
                HoldState::Held
            } else {
                HoldState::Stale
            },
            who: c.who.clone(),
            session: c.session.clone(),
            person: c.person,
        },
        None => Hold {
            // Nothing that started before the boot can still be running.
            state: if boot.is_some_and(|b| started < b) {
                HoldState::Stale
            } else {
                HoldState::Unclaimed
            },
            who: String::new(),
            session: String::new(),
            person: false,
        },
    }
}

/// Fills in `hold` on every started card.
pub fn apply(snap: &mut Snapshot, claims: &[Claim], boot: Option<i64>) {
    let now = snap.now;
    for card in snap.cards.iter_mut().filter(|c| c.lane == Lane::Doing) {
        let started = card.started.unwrap_or(now);
        // A claim from before this start was for an earlier one.
        let claim = claims
            .iter()
            .find(|c| c.uuid == card.uuid && c.since + SLACK >= started);
        card.hold = Some(judge(started, claim.map(|c| (c, alive(c, now))), boot));
    }
}

/// Checks whether any started card's judged hold state differs from the
/// current claims on disk and live processes.
pub fn any_changed(snap: &Snapshot, claims: &[Claim], boot: Option<i64>, now: i64) -> bool {
    snap.cards
        .iter()
        .filter(|c| c.lane == Lane::Doing)
        .any(|card| {
            let started = card.started.unwrap_or(now);
            let claim = claims
                .iter()
                .find(|c| c.uuid == card.uuid && c.since + SLACK >= started);
            let next = judge(started, claim.map(|c| (c, alive(c, now))), boot);
            card.hold.as_ref() != Some(&next)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim() -> Claim {
        Claim {
            uuid: "u".into(),
            pid: Some(4242),
            born: Some(99),
            who: "claude in waybill (main)".into(),
            session: "thread-7".into(),
            cwd: "/home/me/waybill".into(),
            since: 1_000,
            touched: 1_000,
            ns: String::new(),
            person: false,
        }
    }

    #[test]
    fn a_resumed_session_keeps_its_task() {
        // Its old process is gone.
        let old = Claim {
            pid: Some(i32::MAX),
            born: Some(1),
            ..claim()
        };
        let me = std::process::id() as i32;
        let here = || process::stat(me).map(|(comm, _, born)| (me, born, comm));
        let moved = resumed(&old, "thread-7", 2_000, here).unwrap();
        assert!(alive(&moved, 2_000));
        assert_eq!((moved.since, moved.touched), (1_000, 2_000));
        // Another session, or one with no name, does not take it over.
        assert_eq!(resumed(&old, "thread-8", 2_000, here), None);
        let nameless = Claim {
            session: String::new(),
            ..old.clone()
        };
        assert_eq!(resumed(&nameless, "", 2_000, here), None);
        // Nor does a second process of a session that still runs.
        assert_eq!(resumed(&moved, "thread-7", 3_000, here), None);
    }

    #[test]
    fn an_agent_is_the_session_whatever_ran_the_command() {
        let chain = |names: &[&str]| -> Option<String> {
            pick_holder(
                names
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (100 - i as i32, 1, n.to_string()))
                    .collect(),
            )
            .map(|h| h.2)
        };
        assert_eq!(
            chain(&["zsh", "claude", "kitty"]).as_deref(),
            Some("claude")
        );
        assert_eq!(
            chain(&["python3", "zsh", "claude", "kitty"]).as_deref(),
            Some("claude")
        );
        assert_eq!(
            chain(&["sh", "bwrap", "codex", "kitty"]).as_deref(),
            Some("codex")
        );
        assert_eq!(
            chain(&["zsh", "python3", "kitty"]).as_deref(),
            Some("python3")
        );
        assert_eq!(chain(&["bash", "bwrap"]), None);
        // A service manager outlives every session it starts.
        assert_eq!(chain(&["bash", "systemd"]), None);
        assert_eq!(
            chain(&["bash", "claude", "systemd"]).as_deref(),
            Some("claude")
        );
    }

    #[test]
    fn a_person_holds_until_they_stop() {
        let mut c = claim();
        (c.pid, c.born, c.person) = (None, None, true);
        assert!(alive(&c, 1_000 + 30 * QUIET));
        assert!(judge(500, Some((&c, true)), None).person);
    }

    #[test]
    fn a_pid_from_another_namespace_is_not_looked_up() {
        let mut c = claim();
        c.pid = Some(i32::MAX);
        c.ns = "pid:[1]".into();
        assert!(alive(&c, 1_000 + QUIET - 1));
        assert!(!alive(&c, 1_000 + QUIET));
    }

    #[test]
    fn an_old_claim_says_nothing_about_a_new_start() {
        let mut snap =
            crate::demo::snapshot(crate::model::tests::NOW, crate::clock::Zone::Fixed(0));
        let card = snap
            .cards
            .iter_mut()
            .find(|c| c.lane == Lane::Doing)
            .unwrap();
        let (uuid, started) = (card.uuid.clone(), 10_000);
        card.started = Some(started);
        let mut c = claim();
        (c.uuid, c.pid, c.since) = (uuid.clone(), Some(i32::MAX), started - SLACK - 1);
        apply(&mut snap, &[c.clone()], None);
        let state = |s: &Snapshot| s.card(&uuid).unwrap().hold.as_ref().unwrap().state;
        assert_eq!(state(&snap), HoldState::Unclaimed);
        c.since = started;
        apply(&mut snap, &[c], None);
        assert_eq!(state(&snap), HoldState::Stale);
    }

    #[test]
    fn a_started_task_is_held_unclaimed_or_stale() {
        let c = claim();
        assert_eq!(
            judge(500, Some((&c, true)), Some(100)).state,
            HoldState::Held
        );
        assert_eq!(
            judge(500, Some((&c, false)), Some(100)).state,
            HoldState::Stale
        );
        assert_eq!(judge(500, None, Some(100)).state, HoldState::Unclaimed);
        assert_eq!(
            judge(50, None, Some(100)).state,
            HoldState::Stale,
            "started before the boot"
        );
        assert_eq!(judge(50, None, None).state, HoldState::Unclaimed);
        assert_eq!(
            judge(500, Some((&c, true)), None).who,
            "claude in waybill (main)"
        );
    }

    #[test]
    fn a_claim_without_a_process_lives_by_its_last_touch() {
        let mut c = claim();
        c.pid = None;
        assert!(alive(&c, 1_000 + QUIET - 1));
        assert!(!alive(&c, 1_000 + QUIET));
        // A pid that cannot be this claim's process.
        c.pid = Some(i32::MAX);
        assert!(!alive(&c, 1_001));
    }

    #[test]
    fn claims_round_trip_through_their_folder() {
        let dir = std::env::temp_dir().join(format!("waybill-claims-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(list_in(&dir).is_empty());
        let c = claim();
        write_in(&dir, &c).unwrap();
        assert_eq!(read_in(&dir, "u"), Some(c.clone()));
        assert_eq!(list_in(&dir), vec![c]);
        remove_in(&dir, "u");
        assert!(read_in(&dir, "u").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_the_branch_of_this_checkout() {
        // The crate lives in a git checkout; whatever is checked out, a
        // folder that is not one has no branch.
        assert!(branch(Path::new("/proc")).is_none());
    }
}
