//! Every change Waybill makes to the task list. Each one is a `task`
//! command, so urgency, hooks and the sync format stay Taskwarrior's, and a
//! task is always named by its full uuid: a bare number or a filter here
//! could change more than one task.

use crate::config::Config;
use crate::model::Outcome;
use anyhow::{Context, bail};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a change waits for another one to finish.
const LOCK_WAIT: Duration = Duration::from_secs(30);

thread_local! {
    /// The lock this thread holds, and how many guards share it.
    static HELD: RefCell<(Option<std::fs::File>, usize)> = const { RefCell::new((None, 0)) };
}

/// Held while a change reads the list, decides and writes, so two sessions
/// cannot decide on the same reading. Guards nest within a thread.
pub struct Guard(std::marker::PhantomData<*const ()>);

impl Drop for Guard {
    fn drop(&mut self) {
        HELD.with_borrow_mut(|(file, depth)| {
            *depth -= 1;
            if *depth == 0 {
                // Closing the file lets go of the lock.
                file.take();
            }
        });
    }
}

/// Takes the list's write lock, first refusing a config that did not load.
/// The lock is a file in the runtime directory; where none can be made (a
/// sandbox without one) the change goes ahead unlocked.
pub fn lock(cfg: &Config) -> anyhow::Result<Guard> {
    cfg.writable()?;
    HELD.with_borrow_mut(|(file, depth)| {
        if *depth == 0 {
            let dir = crate::paths::runtime_dir();
            let _ = std::fs::create_dir_all(&dir);
            let opened = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(dir.join("write.lock"));
            if let Ok(f) = opened {
                let deadline = Instant::now() + LOCK_WAIT;
                loop {
                    match f.try_lock() {
                        Ok(()) => break,
                        Err(std::fs::TryLockError::WouldBlock) => {}
                        Err(std::fs::TryLockError::Error(_)) => break,
                    }
                    if Instant::now() > deadline {
                        bail!(
                            "another change has held the list for {} seconds; nothing was changed",
                            LOCK_WAIT.as_secs()
                        );
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                *file = Some(f);
            }
        }
        *depth += 1;
        Ok(Guard(std::marker::PhantomData))
    })
}

/// Text as one line of printable characters.
pub fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Taskwarrior decodes backslashes and `U+` codes in text and takes quotes
/// off its ends, each only sometimes. Such text goes in with stand-ins and
/// is then put right by [`exact`], which needs no decoding.
fn stand_in(text: &str) -> Option<String> {
    let quote = |c: Option<char>| matches!(c, Some('"' | '\''));
    let coded = text.contains('\\') || text.contains("U+");
    if !coded && !quote(text.chars().next()) && !quote(text.chars().last()) {
        return None;
    }
    Some(
        text.replace('\\', "/")
            .replace("U+", "U-")
            .replace(['"', '\''], "`"),
    )
}

/// Rewrites one task through `task import`, which takes text as it is.
fn exact(
    cfg: &Config,
    uuid: &str,
    fix: impl FnOnce(&mut serde_json::Value) -> Option<()>,
) -> anyhow::Result<()> {
    let mut task = crate::load::export_raw(cfg, uuid)?;
    fix(&mut task).context("the task did not read back as it was written")?;
    let mut c = crate::load::command(cfg)?;
    c.args(["import", "-"]);
    crate::load::run_with(c, &serde_json::to_string(&[task])?).map(drop)
}

fn exact_title(cfg: &Config, uuid: &str, title: &str) -> anyhow::Result<()> {
    exact(cfg, uuid, |t| {
        t["description"] = title.into();
        Some(())
    })
}

/// Names Taskwarrior reads as "this task's field" in an attribute's value:
/// `project:status` would file the task under "pending".
const FIELDS: [&str; 24] = [
    "id",
    "uuid",
    "status",
    "description",
    "entry",
    "start",
    "end",
    "due",
    "until",
    "wait",
    "scheduled",
    "modified",
    "urgency",
    "depends",
    "tags",
    "annotations",
    "project",
    "priority",
    "recur",
    "parent",
    "mask",
    "ref",
    "resolution",
    "dupof",
];

fn field_name(v: &str) -> bool {
    FIELDS.contains(&v.split('.').next().unwrap_or(v))
}

/// `8-4-4-4-12` hex digits.
pub fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// A tag starts with a letter: Taskwarrior reads `+2fa` as a title.
fn tag_ok(tag: &str) -> bool {
    tag.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn on(cfg: &Config, uuid: &str, args: &[&str]) -> anyhow::Result<String> {
    if !is_uuid(uuid) {
        bail!("{uuid:?} is not a task uuid");
    }
    let _one = lock(cfg)?;
    let mut c = crate::load::command(cfg)?;
    c.args(["rc.bulk=0", "rc.recurrence.confirmation=no"]);
    c.arg(uuid);
    c.args(args);
    crate::load::run(c)
}

/// Starts an open task. Taskwarrior would reopen a closed one, so the
/// filter names only open ones and a closed one is an error.
pub fn start(cfg: &Config, uuid: &str) -> anyhow::Result<()> {
    on(
        cfg,
        uuid,
        &["(", "status:pending", "or", "status:waiting", ")", "start"],
    )
    .map(drop)
}

pub fn stop(cfg: &Config, uuid: &str) -> anyhow::Result<()> {
    on(cfg, uuid, &["stop"]).map(drop)
}

pub fn done(cfg: &Config, uuid: &str) -> anyhow::Result<()> {
    on(cfg, uuid, &["done"]).map(drop)
}

/// The taskrc lines a drop needs. Without them Taskwarrior reads
/// `resolution:wont` as the new title and overwrites the old one.
pub const DROP_FIELDS: [&str; 2] = ["uda.resolution.type=string", "uda.dupof.type=string"];

/// The taskrc line a marker needs, for the same reason.
pub const REF_FIELD: [&str; 1] = ["uda.ref.type=string"];

/// Refuses a write of fields the taskrc does not define.
fn fields_ready(cfg: &Config, fields: &[&str], what: &str) -> anyhow::Result<()> {
    for line in fields {
        let (key, want) = line.split_once('=').unwrap_or((line, ""));
        let mut c = crate::load::command(cfg)?;
        c.args(["_get", &format!("rc.{key}")]);
        if crate::load::run(c)?.trim() != want {
            bail!(
                "the taskrc does not define the fields {what} writes; add {} (waybill doctor checks them)",
                fields.join(" and ")
            );
        }
    }
    Ok(())
}

/// Whether the taskrc defines the fields a drop writes.
pub fn drop_fields_ready(cfg: &Config) -> anyhow::Result<()> {
    fields_ready(cfg, &DROP_FIELDS, "a drop")
}

/// Closes a task without doing it: `resolution` says why, `dupof` names
/// the task a duplicate gives way to, and Taskwarrior deletes it. A task
/// already closed keeps its close time, so a done reclassified as a drop
/// stays on the day it closed; `deleted` says it is closed as a drop
/// already, and only the reason changes.
pub fn drop_task(
    cfg: &Config,
    uuid: &str,
    outcome: Outcome,
    dup_of: Option<&str>,
    deleted: bool,
) -> anyhow::Result<()> {
    if !Outcome::REASONS.contains(&outcome) {
        bail!("{} is not a reason to drop a task", outcome.name());
    }
    let dupof = match (outcome, dup_of) {
        (Outcome::Duplicate, Some(u)) if is_uuid(u) && u != uuid => u.to_string(),
        (Outcome::Duplicate, Some(u)) if u == uuid => bail!("a task cannot duplicate itself"),
        (Outcome::Duplicate, Some(u)) => bail!("{u:?} is not a task uuid"),
        (Outcome::Duplicate, None) => bail!("a duplicate needs the task it duplicates"),
        _ => String::new(),
    };
    let _one = lock(cfg)?;
    drop_fields_ready(cfg)?;
    let fields = [
        format!("resolution:{}", outcome.id()),
        format!("dupof:{dupof}"),
    ];
    on(cfg, uuid, &["modify", &fields[0], &fields[1]])?;
    if !deleted {
        on(cfg, uuid, &["delete"])?;
    }
    Ok(())
}

/// Logs a visit. The text goes after `--`, so nothing in it is read as an
/// attribute.
pub fn annotate(cfg: &Config, uuid: &str, text: &str) -> anyhow::Result<()> {
    let text = one_line(text);
    if text.is_empty() {
        bail!("a visit needs some words");
    }
    let Some(safe) = stand_in(&text) else {
        return on(cfg, uuid, &["annotate", "--", &text]).map(drop);
    };
    let _one = lock(cfg)?;
    on(cfg, uuid, &["annotate", "--", &safe])?;
    exact(cfg, uuid, |t| {
        let visits = t["annotations"].as_array_mut()?;
        let visit = visits
            .iter_mut()
            .filter(|a| a["description"] == safe.as_str())
            .max_by_key(|a| a["entry"].as_str().unwrap_or("").to_string())?;
        visit["description"] = text.as_str().into();
        Some(())
    })
}

/// One change to a task's attributes.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// 'H', 'M', 'L', or ' ' for none.
    Priority(char),
    AddTag(String),
    DropTag(String),
    /// A Taskwarrior date ("friday", "2026-12-01", "someday"); empty shows
    /// the task again.
    Wait(String),
    Project(String),
    /// A new card title.
    Title(String),
    /// The `ref` marker; empty clears it.
    Ref(String),
}

impl Change {
    fn arg(&self) -> anyhow::Result<String> {
        Ok(match self {
            Change::Priority(p @ ('H' | 'M' | 'L')) => format!("priority:{p}"),
            Change::Priority(' ') => "priority:".into(),
            Change::Priority(p) => bail!("{p:?} is not a priority"),
            Change::AddTag(t) if tag_ok(t) => format!("+{t}"),
            Change::DropTag(t) if tag_ok(t) => format!("-{t}"),
            Change::AddTag(t) | Change::DropTag(t) => bail!("{t:?} is not a tag"),
            Change::Wait(w) if !w.contains(char::is_whitespace) => format!("wait:{w}"),
            Change::Wait(w) => bail!("{w:?} is not one date"),
            Change::Project(p) if field_name(p) => {
                bail!("{p:?} is one of Taskwarrior's fields, so it cannot name a project")
            }
            Change::Project(p) if one_word(p) => format!("project:{p}"),
            Change::Project(p) => bail!("{p:?} is not a project name"),
            // The title's words go after `--`; see `modify`.
            Change::Title(t) if one_line(t).is_empty() => bail!("a task needs a title"),
            Change::Title(t) => one_line(t),
            Change::Ref(r) if field_name(r) => {
                bail!("{r:?} is one of Taskwarrior's fields, so it cannot be a marker")
            }
            Change::Ref(r) if one_word(r) => format!("ref:{r}"),
            Change::Ref(r) => bail!("{r:?} is not one marker"),
        })
    }
}

/// Whether `p` can name a new task's project: one word.
pub fn project_word(p: &str) -> anyhow::Result<()> {
    Change::Project(p.trim().to_string()).arg().map(drop)
}

/// One word Taskwarrior takes as it is (or nothing).
fn one_word(s: &str) -> bool {
    !s.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"' | '\''))
}

/// Refuses a date to park until that is not in the future. An empty one
/// shows the task again and is always fine.
pub fn later(cfg: &Config, until: &str) -> anyhow::Result<()> {
    if until.is_empty() {
        return Ok(());
    }
    // One argument, and one that `wait:` would take.
    Change::Wait(until.to_string()).arg()?;
    let mut c = crate::load::command(cfg)?;
    c.args(["calc", &format!("{until} > now")]);
    match crate::load::run(c) {
        Ok(out) if out.trim() == "false" => bail!("{until:?} is not later than now"),
        Ok(_) => Ok(()),
        Err(_) => bail!("{until:?} is not a date Taskwarrior knows"),
    }
}

pub fn modify(cfg: &Config, uuid: &str, changes: &[Change]) -> anyhow::Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let (mut args, mut title) = (Vec::new(), None);
    for c in changes {
        match c {
            Change::Title(_) => title = Some(c.arg()?),
            _ => args.push(c.arg()?),
        }
    }
    let _one = lock(cfg)?;
    if changes
        .iter()
        .any(|c| matches!(c, Change::Ref(r) if !r.is_empty()))
    {
        fields_ready(cfg, &REF_FIELD, "a marker")?;
    }
    let safe = title.as_deref().and_then(stand_in);
    let mut all = vec!["modify"];
    all.extend(args.iter().map(String::as_str));
    // After `--` a title is only words: as `description:urgency` it would
    // become the task's urgency.
    if let Some(t) = safe.as_ref().or(title.as_ref()) {
        all.extend(["--", t.as_str()]);
    }
    on(cfg, uuid, &all)?;
    match (&safe, &title) {
        (Some(_), Some(t)) => exact_title(cfg, uuid, t),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewTask {
    pub title: String,
    pub project: Option<String>,
    pub priority: Option<char>,
    pub tags: Vec<String>,
    /// The `ref` marker. Needs the `ref` field defined in the taskrc.
    pub reference: Option<String>,
    /// Uuids this task waits on.
    pub after: Vec<String>,
}

/// Adds a task and returns its uuid.
pub fn add(cfg: &Config, new: &NewTask) -> anyhow::Result<String> {
    let title = one_line(&new.title);
    if title.is_empty() {
        bail!("a task needs a title");
    }
    let _one = lock(cfg)?;
    let mut c = crate::load::command(cfg)?;
    c.args(["rc.verbose=new-uuid", "add"]);
    // A project the list already has may hold spaces (an overturn files its
    // rework beside the card). It is set after the add, word for word.
    let project = new.project.as_deref().filter(|p| !p.is_empty());
    let spaced = project.filter(|p| p.contains(' '));
    if let Some(p) = project.filter(|_| spaced.is_none()) {
        c.arg(Change::Project(p.to_string()).arg()?);
    }
    if let Some(p) = new.priority {
        c.arg(Change::Priority(p).arg()?);
    }
    for t in &new.tags {
        c.arg(Change::AddTag(t.clone()).arg()?);
    }
    if let Some(r) = new.reference.as_deref().filter(|r| !r.is_empty()) {
        c.arg(Change::Ref(r.to_string()).arg()?);
        fields_ready(cfg, &REF_FIELD, "a marker")?;
    }
    if !new.after.is_empty() {
        if let Some(bad) = new.after.iter().find(|u| !is_uuid(u)) {
            bail!("{bad:?} is not a task uuid");
        }
        c.arg(format!("depends:{}", new.after.join(",")));
    }
    let safe = stand_in(&title);
    c.arg("--").arg(safe.as_ref().unwrap_or(&title));
    let out = crate::load::run(c)?;
    let uuid = out
        .split(|ch: char| !(ch.is_ascii_hexdigit() || ch == '-'))
        .find(|w| is_uuid(w))
        .map(String::from)
        .with_context(|| format!("task add did not name the new task: {}", out.trim()))?;
    if safe.is_some() || spaced.is_some() {
        exact(cfg, &uuid, |t| {
            t["description"] = title.as_str().into();
            if let Some(p) = spaced {
                t["project"] = one_line(p).into();
            }
            Some(())
        })?;
    }
    Ok(uuid)
}

pub fn note_path(dir: &Path, uuid: &str) -> PathBuf {
    dir.join(format!("{uuid}.md"))
}

pub fn read_note(dir: &Path, uuid: &str) -> Option<String> {
    std::fs::read_to_string(note_path(dir, uuid)).ok()
}

pub fn write_note(dir: &Path, uuid: &str, text: &str) -> anyhow::Result<()> {
    if !is_uuid(uuid) {
        bail!("{uuid:?} is not a task uuid");
    }
    std::fs::create_dir_all(dir)?;
    let mut text = text.trim_end().to_string();
    text.push('\n');
    let path = note_path(dir, uuid);
    crate::paths::write_whole(&path, &text)
        .with_context(|| format!("could not write {}", path.display()))
}

/// Saves a note the user edited from `base`, what it said when they opened
/// it. What was added to its end meanwhile is kept under their text; any
/// other change is refused rather than overwritten. Says whether something
/// was kept.
pub fn save_note(dir: &Path, uuid: &str, text: &str, base: &str) -> anyhow::Result<bool> {
    let now = read_note(dir, uuid).unwrap_or_default();
    let (now, base) = (now.trim_end(), base.trim_end());
    if now == base || now == text.trim_end() {
        write_note(dir, uuid, text)?;
        return Ok(false);
    }
    match now.strip_prefix(base) {
        Some(added) if !base.is_empty() && added.starts_with('\n') => {
            let joined = format!("{}\n\n{}", text.trim_end(), added.trim());
            write_note(dir, uuid, &joined)?;
            Ok(true)
        }
        _ => bail!(
            "the note changed while you were editing it, so nothing was saved; copy your text, \
             cancel and open it again"
        ),
    }
}

/// Adds a section to the end of a note, starting the note if there is none.
pub fn append_note(dir: &Path, uuid: &str, section: &str) -> anyhow::Result<()> {
    let old = read_note(dir, uuid).unwrap_or_default();
    let joined = if old.trim().is_empty() {
        section.to_string()
    } else {
        format!("{}\n\n{}", old.trim_end(), section.trim_start())
    };
    write_note(dir, uuid, &joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_full_uuid_names_a_task() {
        assert!(is_uuid("a0317d24-5bc9-4a78-af5d-3c82dadba78e"));
        for bad in [
            "12",
            "a0317d24",
            "status:pending",
            "a0317d24-5bc9-4a78-af5d-3c82dadba78z",
            "",
        ] {
            assert!(!is_uuid(bad), "{bad}");
            assert!(start(&Config::default(), bad).is_err());
            assert!(
                start(&Config::default(), bad)
                    .unwrap_err()
                    .to_string()
                    .contains("is not a task uuid")
            );
        }
    }

    #[test]
    fn changes_become_one_argument_each() {
        assert_eq!(Change::Priority('H').arg().unwrap(), "priority:H");
        assert_eq!(Change::Priority(' ').arg().unwrap(), "priority:");
        assert_eq!(Change::AddTag("nate".into()).arg().unwrap(), "+nate");
        assert_eq!(Change::Wait("friday".into()).arg().unwrap(), "wait:friday");
        assert_eq!(Change::Wait(String::new()).arg().unwrap(), "wait:");
        assert!(Change::Priority('X').arg().is_err());
        assert!(Change::AddTag("a b".into()).arg().is_err());
        assert!(Change::Wait("next friday".into()).arg().is_err());
        assert!(Change::Project("a status:pending".into()).arg().is_err());
        assert_eq!(
            Change::Title(" Wire  the\ncart\u{1b}[0m ".into())
                .arg()
                .unwrap(),
            "Wire the cart [0m"
        );
        assert!(Change::AddTag("2fa".into()).arg().is_err());
        assert!(Change::DropTag("_x2".into()).arg().is_ok());
        assert!(Change::Project("status".into()).arg().is_err());
        assert!(Change::Project("urgency.now".into()).arg().is_err());
        assert!(Change::Ref("description".into()).arg().is_err());
        assert!(Change::Title("  ".into()).arg().is_err());
        assert_eq!(
            Change::Ref("item-system".into()).arg().unwrap(),
            "ref:item-system"
        );
        assert_eq!(Change::Ref(String::new()).arg().unwrap(), "ref:");
        assert!(Change::Ref("a b".into()).arg().is_err());
    }

    #[test]
    fn text_task_would_decode_goes_in_with_stand_ins() {
        assert_eq!(stand_in("Fix a typo: it's wrong -- everywhere"), None);
        assert_eq!(stand_in("say \"hi\" there"), None);
        assert_eq!(stand_in("strip \\u001b").as_deref(), Some("strip /u001b"));
        assert_eq!(stand_in("\"quoted\"").as_deref(), Some("`quoted`"));
        assert_eq!(stand_in("a U+001b").as_deref(), Some("a U-001b"));
    }

    #[test]
    fn a_saved_note_keeps_what_was_added_meanwhile() {
        let dir = std::env::temp_dir().join(format!("waybill-note-{}", std::process::id()));
        let u = "a0317d24-5bc9-4a78-af5d-3c82dadba78e";
        write_note(&dir, u, "# Cart\n\nFirst.").unwrap();
        let base = read_note(&dir, u).unwrap();
        append_note(&dir, u, "## Found\n\nThe printer.").unwrap();
        assert!(save_note(&dir, u, "# Cart\n\nSecond.", &base).unwrap());
        assert_eq!(
            read_note(&dir, u).unwrap(),
            "# Cart\n\nSecond.\n\n## Found\n\nThe printer.\n"
        );
        let refused = save_note(&dir, u, "# Cart\n\nThird.", &base);
        assert!(
            refused
                .unwrap_err()
                .to_string()
                .contains("nothing was saved")
        );
        let base = read_note(&dir, u).unwrap();
        assert!(!save_note(&dir, u, "# Cart", &base).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_written_through_a_config_that_did_not_load() {
        let cfg = Config {
            broken: Some("unknown field".into()),
            ..Config::default()
        };
        let u = "a0317d24-5bc9-4a78-af5d-3c82dadba78e";
        for r in [
            start(&cfg, u),
            annotate(&cfg, u, "x"),
            annotate(&cfg, u, "x\\"),
        ] {
            assert!(r.unwrap_err().to_string().contains("nothing was changed"));
        }
        assert!(
            add(
                &cfg,
                &NewTask {
                    title: "x".into(),
                    ..Default::default()
                }
            )
            .is_err()
        );
    }
}
