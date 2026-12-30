//! `waybill doctor`: is everything Waybill leans on in place? Taskwarrior 3
//! and its database, the `ref` field, the config, the notes folder, the
//! waybar module, the drawer's library and the board's launcher entry.
//!
//! Each check is one line: `ok`, `fail` (something Waybill needs is
//! missing or broken) or `info` (optional, or only worth knowing). The CLI
//! adds the checks that need the compositor and prints them.

use crate::config::Config;
use crate::paths::tilde;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Fail,
    Info,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Check {
    pub status: Status,
    pub what: String,
    pub detail: String,
}

impl Check {
    pub fn new(status: Status, what: &str, detail: impl Into<String>) -> Check {
        Check {
            status,
            what: what.into(),
            detail: detail.into(),
        }
    }

    pub fn ok(what: &str, detail: impl Into<String>) -> Check {
        Check::new(Status::Ok, what, detail)
    }

    pub fn fail(what: &str, detail: impl Into<String>) -> Check {
        Check::new(Status::Fail, what, detail)
    }

    pub fn info(what: &str, detail: impl Into<String>) -> Check {
        Check::new(Status::Info, what, detail)
    }

    /// `ok   what: detail`, the way the sibling apps' doctors print.
    pub fn line(&self) -> String {
        let tag = match self.status {
            Status::Ok => "ok  ",
            Status::Fail => "fail",
            Status::Info => "info",
        };
        if self.detail.is_empty() {
            format!("{tag} {}", self.what)
        } else {
            format!("{tag} {}: {}", self.what, self.detail)
        }
    }
}

/// Any check failed: `waybill doctor` exits 1.
pub fn failed(checks: &[Check]) -> bool {
    checks.iter().any(|c| c.status == Status::Fail)
}

/// The config, loaded the way every command loads it, and what to say
/// about it.
pub fn config() -> (Config, Check) {
    let (cfg, err) = Config::load();
    let file = crate::paths::config_file();
    let check = match err {
        Some(e) => Check::fail(
            "config",
            format!(
                "{}: {e}; the list is not read or written until it loads",
                tilde(&file)
            ),
        ),
        None if file.exists() => Check::ok("config", tilde(&file)),
        None => Check::info("config", "no config file, using defaults"),
    };
    (cfg, check)
}

/// `3.5.0` from what `task _version` prints.
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let word = text.split_whitespace().next()?;
    let mut parts = word.split('.').map(|p| {
        let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u32>().ok()
    });
    Some((
        parts.next()??,
        parts.next().flatten()?,
        parts.next().flatten().unwrap_or(0),
    ))
}

/// `task <args>`, through `task.command`. Taskwarrior makes a database
/// wherever it finds none, whatever it is asked, so where there is no list
/// it is asked again with an empty folder of its own to put one in.
fn ask(cfg: &Config, args: &[&str]) -> anyhow::Result<String> {
    let mut c = crate::load::command_on_a_list(cfg)?;
    c.args(args);
    match crate::load::read(c) {
        Err(e) if crate::load::no_list(&e).is_some() => {
            let own = std::env::temp_dir().join(format!("waybill-no-list-{}", std::process::id()));
            let mut c = crate::load::command(cfg)?;
            c.arg(format!("rc.data.location={}", own.display()));
            c.args(args);
            let said = crate::load::read(c);
            let _ = std::fs::remove_dir_all(&own);
            said
        }
        said => said,
    }
}

/// `task _get <name>`. Empty when unset.
fn get(cfg: &Config, name: &str) -> anyhow::Result<String> {
    Ok(ask(cfg, &["_get", name])?.trim().to_string())
}

/// Taskwarrior and its database: the binary and its version, the data
/// location, an export, the `ref` field, the drop fields and the notes folder. Everything
/// here reads; nothing changes the list.
pub fn taskwarrior(cfg: &Config) -> Vec<Check> {
    let mut out = vec![];
    let version = ask(cfg, &["_version"]);
    let program = cfg.task.command.split_whitespace().next().unwrap_or("");
    match version.map(|v| (parse_version(&v), v)) {
        Ok((Some(v @ (3.., _, _)), _)) => out.push(Check::ok(
            "taskwarrior",
            format!("{program} {}.{}.{}", v.0, v.1, v.2),
        )),
        Ok((Some(v), _)) => out.push(Check::fail(
            "taskwarrior",
            format!(
                "{program} is {}.{}.{}; Waybill reads Taskwarrior 3",
                v.0, v.1, v.2
            ),
        )),
        Ok((None, text)) => out.push(Check::fail(
            "taskwarrior",
            format!("{program} _version printed {:?}", text.trim()),
        )),
        Err(e) => {
            out.push(Check::fail(
                "taskwarrior",
                format!("{e:#} (task.command is {:?})", cfg.task.command),
            ));
            return out;
        }
    }

    let place = crate::load::data_dir(cfg);
    out.push(match &place {
        None => Check::fail(
            "data location",
            "Taskwarrior does not say where the list is; set data.location in the taskrc",
        ),
        Some(dir) => match std::fs::read_dir(dir) {
            Ok(_) => Check::ok("data location", tilde(dir)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Check::info("data location", format!("{} is not there", tilde(dir)))
            }
            Err(e) => Check::fail("data location", format!("{}: {e}", tilde(dir))),
        },
    });

    match crate::load::export(cfg) {
        Ok(tasks) => {
            let open = tasks.iter().filter(|t| t.open()).count();
            out.push(Check::ok(
                "task list",
                format!("{} tasks, {open} open", tasks.len()),
            ));
            let recurring = tasks
                .iter()
                .filter(|t| t.status == crate::task::Status::Recurring)
                .count();
            if recurring > 0 {
                out.push(Check::info(
                    "recurring tasks",
                    format!(
                        "{recurring}; Taskwarrior adds their next ones when a plain `task` report \
                         runs, never when Waybill reads"
                    ),
                ));
            }
        }
        // None yet, or its folder is gone: only the user knows which.
        Err(e) if e.is::<crate::load::NoList>() => {
            out.push(Check::info("task list", format!("{e:#}")));
        }
        Err(e) => out.push(Check::fail("task list", format!("{e:#}"))),
    }

    match get(cfg, "rc.uda.ref.type") {
        Ok(t) if t == "string" => out.push(Check::ok("ref field", "uda.ref.type=string")),
        Ok(t) if t.is_empty() => out.push(Check::fail(
            "ref field",
            "no `ref` UDA, so --ref ends up in the title; add uda.ref.type=string to the taskrc",
        )),
        Ok(t) => out.push(Check::fail(
            "ref field",
            format!("uda.ref.type is {t}; Waybill writes a string"),
        )),
        Err(e) => out.push(Check::fail("ref field", format!("{e:#}"))),
    }

    let missing: Vec<&str> = crate::act::DROP_FIELDS
        .iter()
        .filter(|line| {
            let (key, want) = line.split_once('=').unwrap_or((line, ""));
            get(cfg, &format!("rc.{key}")).ok().as_deref() != Some(want)
        })
        .copied()
        .collect();
    out.push(if missing.is_empty() {
        Check::ok("drop fields", crate::act::DROP_FIELDS.join(", "))
    } else {
        Check::fail(
            "drop fields",
            format!(
                "`waybill drop` needs {} in the taskrc; without them a drop would overwrite the title",
                missing.join(" and ")
            ),
        )
    });

    match crate::load::notes_dir(cfg) {
        Some(dir) if dir.is_dir() => {
            let n = crate::load::noted(&dir).len();
            out.push(Check::ok(
                "notes",
                format!("{}, {n} note{}", tilde(&dir), if n == 1 { "" } else { "s" }),
            ));
        }
        Some(dir) => out.push(Check::info(
            "notes",
            format!(
                "{} does not exist yet; the first note makes it",
                tilde(&dir)
            ),
        )),
        None => out.push(Check::fail(
            "notes",
            "no folder: set notes.dir or data.location",
        )),
    }
    out
}

/// `config.jsonc`, then `config`, as waybar looks for them.
pub fn waybar_config() -> Option<PathBuf> {
    let dir = crate::paths::waybar_dir();
    ["config.jsonc", "config"]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.exists())
}

/// Whether a waybar config defines `custom/waybill` and runs `waybill bar`.
pub fn module_in(text: &str) -> (bool, bool) {
    (
        text.contains("\"custom/waybill\""),
        text.contains("waybill bar"),
    )
}

/// The command lines of running processes, from `/proc`.
pub fn processes(proc_root: &Path) -> Vec<Vec<String>> {
    std::fs::read_dir(proc_root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
        })
        .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
        .map(|raw| {
            raw.split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect::<Vec<_>>()
        })
        .filter(|argv| !argv.is_empty())
        .collect()
}

fn program_is(argv: &[String], name: &str) -> bool {
    argv.first()
        .and_then(|a| Path::new(a).file_name())
        .is_some_and(|n| n == name)
}

/// What is running: the bar's program, and the `waybill bar` module under it.
pub fn running(procs: &[Vec<String>]) -> (Option<&'static str>, bool) {
    (
        ["gantry-bar", "waybar"]
            .into_iter()
            .find(|name| procs.iter().any(|a| program_is(a, name))),
        procs
            .iter()
            .any(|a| program_is(a, "waybill") && a.get(1).is_some_and(|w| w == "bar")),
    )
}

/// What `waybill doctor` says on a platform without the Linux desktop
/// pieces: the CLI and the phone's server work, the rest does not exist.
pub fn not_here(os: &str) -> Check {
    Check::info(
        "desktop",
        format!(
            "the board, the drawer and the waybar module are Linux (GTK4, layer-shell, \
             waybar) pieces and are not on {os} yet; the CLI and `waybill serve` are"
        ),
    )
}

/// The bar that shows the lamp: Gantry when it runs, else Waybar and its
/// module.
pub fn bar() -> Vec<Check> {
    bar_checks(&processes(Path::new("/proc")), waybar_config())
}

fn bar_checks(procs: &[Vec<String>], config: Option<PathBuf>) -> Vec<Check> {
    let (bar, module) = running(procs);
    if bar == Some("gantry-bar") {
        // Gantry runs its lamps itself; a Waybar config left behind says
        // nothing about it.
        return vec![if module {
            Check::ok("bar", "gantry-bar is running, with `waybill bar` under it")
        } else {
            Check::fail(
                "bar",
                "gantry-bar is running, but no `waybill bar` is; see its lamps in \
                 gantry.toml",
            )
        }];
    }
    let mut out = vec![];
    match config {
        Some(p) => {
            let text = std::fs::read_to_string(&p).unwrap_or_default();
            let detail = match module_in(&text) {
                (true, true) => "has `custom/waybill` running `waybill bar`",
                (true, false) => "`custom/waybill` does not run `waybill bar`",
                (false, _) => "no `custom/waybill` module",
            };
            out.push(Check::new(
                if module_in(&text) == (true, true) {
                    Status::Ok
                } else {
                    Status::Fail
                },
                "waybar config",
                format!("{}: {detail}", tilde(&p)),
            ));
        }
        None => out.push(Check::info("waybar config", "not found")),
    }
    out.push(match (bar, module) {
        (Some(_), true) => Check::ok("bar", "waybar is running, with `waybill bar` under it"),
        (Some(_), false) => Check::fail(
            "bar",
            "waybar is running, but no `waybill bar` is; reload waybar (SIGUSR2)",
        ),
        (None, _) => Check::info("bar", "none is running; the lamp shows when one is"),
    });
    out
}

/// Directories the dynamic linker looks in for a library.
fn lib_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("LD_LIBRARY_PATH")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    for d in [
        "/usr/lib",
        "/usr/lib64",
        "/lib",
        "/lib64",
        "/usr/local/lib",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/local/lib/x86_64-linux-gnu",
        "/usr/local/lib/aarch64-linux-gnu",
    ] {
        dirs.push(PathBuf::from(d));
    }
    dirs
}

/// The first `<stem>.so*` in the linker's directories.
pub fn find_lib(stem: &str) -> Option<PathBuf> {
    lib_dirs().into_iter().find_map(|d| {
        std::fs::read_dir(&d)
            .into_iter()
            .flatten()
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with(&format!("{stem}.so")))
            })
            .map(|e| e.path())
    })
}

/// The board's libraries: GTK 4, and gtk4-layer-shell for the drawer.
pub fn libraries() -> Vec<Check> {
    [
        ("GTK 4", "libgtk-4", "the board and the drawer"),
        (
            "gtk4-layer-shell",
            "libgtk4-layer-shell",
            "the drawer opens over the bar",
        ),
    ]
    .into_iter()
    .map(|(what, stem, why)| match find_lib(stem) {
        Some(p) => Check::ok(what, format!("{} ({why})", p.display())),
        None => Check::fail(what, format!("{stem}.so not found; {why} needs it")),
    })
    .collect()
}

pub const DESKTOP_FILE: &str = "io.github.nathanielinman.Waybill.desktop";

/// The board's launcher entry, where desktop launchers look, and whether
/// a launcher can run what it names. Launchers (walker, fuzzel, rofi) run
/// with the session's `PATH`, not the shell's, and that one often lacks
/// `~/.local/bin`; `launcher_path` is that `PATH` when it is known.
pub fn desktop_entry(launcher_path: Option<&str>) -> Check {
    let home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::paths::home().join(".local/share"));
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let found = std::iter::once(home)
        .chain(dirs.split(':').map(PathBuf::from))
        .map(|d| d.join("applications").join(DESKTOP_FILE))
        .find(|p| p.exists());
    let Some(p) = found else {
        return Check::info(
            "launcher",
            format!("no {DESKTOP_FILE}; install it from packaging/ to list the board"),
        );
    };
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    match launcher_runs(&text, launcher_path) {
        Ok(()) => Check::ok("launcher", tilde(&p)),
        Err(why) => Check::fail("launcher", format!("{}: {why}", tilde(&p))),
    }
}

/// Whether a launcher can run the entry's `Exec`: an absolute program
/// must exist, a bare name must be on `launcher_path` (unchecked when that
/// is unknown).
pub fn launcher_runs(entry: &str, launcher_path: Option<&str>) -> Result<(), String> {
    let program = entry
        .lines()
        .find_map(|l| l.trim().strip_prefix("Exec="))
        .and_then(|e| e.split_whitespace().next())
        .ok_or("no Exec line")?;
    if program.starts_with('/') {
        return if Path::new(program).exists() {
            Ok(())
        } else {
            Err(format!("Exec names {program}, which does not exist"))
        };
    }
    let Some(path) = launcher_path else {
        return Ok(());
    };
    if path
        .split(':')
        .any(|d| !d.is_empty() && Path::new(d).join(program).is_file())
    {
        Ok(())
    } else {
        Err(format!(
            "launchers cannot find {program} on the session's PATH; \
             set Exec to its full path"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Desktop entries and `PATH` lists with `:` are Unix shapes.
    #[cfg(unix)]
    #[test]
    fn a_launcher_finds_the_board() {
        let dir = std::env::temp_dir().join(format!("waybill-doctor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let board = dir.join("waybill-board");
        std::fs::write(&board, "").unwrap();
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let bare = "[Desktop Entry]\nExec=waybill-board\n";
        let on = dir.display().to_string();
        assert_eq!(
            launcher_runs(bare, Some(&format!("{}:{on}", empty.display()))),
            Ok(())
        );
        assert!(launcher_runs(bare, Some(&empty.display().to_string())).is_err());
        // Without the session's PATH there is nothing to check against.
        assert_eq!(launcher_runs(bare, None), Ok(()));
        let full = format!("Exec={} --windowed\n", board.display());
        assert_eq!(
            launcher_runs(&full, Some(&empty.display().to_string())),
            Ok(())
        );
        assert!(launcher_runs("Exec=/nowhere/waybill-board\n", None).is_err());
        assert!(launcher_runs("[Desktop Entry]\n", None).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("3.5.0\n"), Some((3, 5, 0)));
        assert_eq!(parse_version("2.6.2"), Some((2, 6, 2)));
        assert_eq!(parse_version("3.4"), Some((3, 4, 0)));
        assert_eq!(parse_version("3.0.0-beta"), Some((3, 0, 0)));
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("task"), None);
    }

    #[test]
    fn lines_match_the_siblings() {
        assert_eq!(Check::ok("config", "~/x").line(), "ok   config: ~/x");
        assert_eq!(Check::fail("waybar", "").line(), "fail waybar");
        assert_eq!(Check::info("notes", "none").line(), "info notes: none");
        assert!(!failed(&[Check::ok("a", ""), Check::info("b", "")]));
        assert!(failed(&[Check::ok("a", ""), Check::fail("b", "")]));
        assert_eq!(
            serde_json::to_string(&Check::info("a", "b")).unwrap(),
            r#"{"status":"info","what":"a","detail":"b"}"#
        );
    }

    #[test]
    fn the_module_in_a_waybar_config() {
        let text = r#"{
          "modules-right": ["custom/waybill", "clock"],
          "custom/waybill": { "exec": "~/.local/bin/waybill bar" }
        }"#;
        assert_eq!(module_in(text), (true, true));
        assert_eq!(
            module_in(r#""custom/waybill": { "exec": "waybill-board" }"#),
            (true, false)
        );
        assert_eq!(module_in(r#"{"modules-right": ["clock"]}"#), (false, false));
    }

    #[test]
    fn what_is_running() {
        let argv = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let procs = vec![
            argv("/usr/bin/waybar"),
            argv("/home/me/.local/bin/waybill bar"),
            argv("/home/me/.local/bin/waybill-board --drawer"),
        ];
        assert_eq!(running(&procs), (Some("waybar"), true));
        assert_eq!(running(&procs[..1]), (Some("waybar"), false));
        // The board is not the module, and `waybill bar` alone is no bar.
        assert_eq!(running(&procs[2..]), (None, false));
        assert_eq!(running(&procs[1..2]), (None, true));
    }

    #[test]
    fn a_waybar_config_left_behind_does_not_fail_gantry() {
        let argv = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let old = std::env::temp_dir().join(format!("waybill-bar-{}.jsonc", std::process::id()));
        std::fs::write(&old, "{ \"modules-right\": [\"clock\"] }").unwrap();
        let gantry = [argv("/usr/bin/gantry-bar"), argv("/usr/bin/waybill bar")];
        let checks = bar_checks(&gantry, Some(old.clone()));
        assert!(!failed(&checks), "{checks:?}");
        assert!(checks[0].detail.contains("gantry-bar"));
        // Under Waybar the same file is what is wrong.
        assert!(failed(&bar_checks(&[argv("waybar")], Some(old.clone()))));
        let _ = std::fs::remove_file(&old);
    }

    #[test]
    fn this_process_is_in_proc() {
        let procs = processes(Path::new("/proc"));
        if procs.is_empty() {
            return; // no /proc here
        }
        let me = std::env::current_exe().unwrap();
        let name = me.file_name().unwrap().to_str().unwrap();
        assert!(procs.iter().any(|a| program_is(a, name)));
    }

    #[test]
    fn a_missing_task_binary_fails_once() {
        let mut cfg = Config::default();
        cfg.task.command = "/nonexistent/waybill-doctor-task".into();
        let checks = taskwarrior(&cfg);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].status, Status::Fail);
        assert_eq!(checks[0].what, "taskwarrior");
    }
}
