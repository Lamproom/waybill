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

pub(crate) fn command(cfg: &Config) -> anyhow::Result<Command> {
    let mut words = cfg.task.command.split_whitespace();
    let Some(program) = words.next() else {
        bail!("task.command is empty");
    };
    let mut c = Command::new(crate::paths::expand(program));
    c.args(words);
    // Quiet, no id renumbering as a side effect, and one JSON array.
    c.args([
        "rc.verbose=nothing",
        "rc.gc=off",
        "rc.confirmation=off",
        "rc.json.array=on",
    ]);
    Ok(c)
}

pub(crate) fn run(mut c: Command) -> anyhow::Result<String> {
    let out = c
        .output()
        .with_context(|| format!("could not run {:?}", c.get_program()))?;
    checked(&c, out)
}

/// The same, with `input` on the command's stdin.
pub(crate) fn run_with(mut c: Command, input: &str) -> anyhow::Result<String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("could not run {:?}", c.get_program()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes())?;
    }
    let out = child.wait_with_output()?;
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
    let mut c = command(cfg)?;
    c.args(filter);
    c.arg("export");
    Ok(c)
}

/// Tasks matching a Taskwarrior filter expression.
pub fn export_filtered(cfg: &Config, filter: &[&str]) -> anyhow::Result<Vec<Task>> {
    let c = export_command(cfg, filter)?;
    crate::task::parse(&run(c)?).context("task export did not print the JSON Waybill reads")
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
    let mut c = command(cfg)?;
    c.args([uuid, "export"]);
    let all: Vec<serde_json::Value> = serde_json::from_str(&crate::task::printable(&run(c)?))
        .context("task export did not print the JSON Waybill reads")?;
    all.into_iter()
        .next()
        .with_context(|| format!("no task {uuid}"))
}

/// Taskwarrior's `data.location`.
pub fn data_dir(cfg: &Config) -> Option<PathBuf> {
    let mut c = command(cfg).ok()?;
    c.args(["_get", "rc.data.location"]);
    let out = run(c).ok()?;
    let dir = out.trim();
    (!dir.is_empty()).then(|| crate::paths::expand(dir))
}

/// A file that reading the list touches: SQLite's shared-memory index, or a
/// journal with nothing in it. Taking one for a change would have each
/// reader wake the others for as long as two are running.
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

/// The whole read: filtered 43-day export, notes, model. A failure comes back
/// as a snapshot that says why, so the board has something to show.
pub fn snapshot(cfg: &Config, notes: Option<&Path>, now: i64, zone: Zone) -> Snapshot {
    match export_board(cfg) {
        Ok(tasks) => {
            let noted = notes.map(noted).unwrap_or_default();
            let mut snap = crate::model::build(&tasks, &noted, &rules(cfg), now, zone);
            crate::claim::apply(&mut snap, &crate::claim::list(), crate::claim::boot_time());
            if let Some(dir) = notes {
                crate::model::read_choices(&mut snap, |c| crate::act::read_note(dir, &c.uuid));
            }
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
/// exact. Also returns the earliest future `wait` timestamp on an open task.
pub fn bar_snapshot(
    cfg: &Config,
    notes: Option<&Path>,
    now: i64,
    zone: Zone,
) -> (Snapshot, Option<i64>) {
    match export_bar(cfg) {
        Ok(tasks) => {
            let next_wait = tasks
                .iter()
                .filter(|t| t.open())
                .filter_map(|t| t.wait.filter(|&w| w > now))
                .min();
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
            (snap, next_wait)
        }
        Err(e) => (Snapshot::failed(now, zone, format!("{e:#}")), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            &bar[5..],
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
            &board[5..],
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
        assert_eq!(full.len(), 6);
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
}
