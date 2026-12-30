//! `waybill bar`, the waybar module, and `waybill toggle`, which opens the
//! Desk drawer from the icon that was clicked.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use waybill_core::clock::{self, Zone};
use waybill_core::config::Config;

/// What the task database and the claims look like on disk right now. A
/// change in any of it means the list may have changed.
pub(crate) fn signature(dirs: &[PathBuf]) -> Vec<(PathBuf, Option<SystemTime>, u64)> {
    let mut out = Vec::new();
    for dir in dirs {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        entries.sort();
        for p in entries {
            let meta = std::fs::metadata(&p).ok();
            if !waybill_core::load::reader_file(&p) {
                let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                out.push((p, meta.and_then(|m| m.modified().ok()), len));
            }
        }
    }
    out
}

struct Cached {
    cfg: Config,
    stamp: crate::watch::ConfigStamp,
    data_dir: Option<PathBuf>,
    notes_dir: Option<PathBuf>,
}

impl Cached {
    fn load() -> Cached {
        let stamp = crate::watch::config_stamp();
        let (cfg, _) = Config::load();
        let data_dir = waybill_core::load::data_dir(&cfg);
        let notes_dir = waybill_core::load::notes_dir_from(&cfg, data_dir.as_deref());
        Cached {
            cfg,
            stamp,
            data_dir,
            notes_dir,
        }
    }

    /// Asks Taskwarrior for its folder again when it could not say before:
    /// without it nothing tells a write to the list.
    fn find_folders(&mut self) -> bool {
        if self.data_dir.is_some() || self.cfg.broken.is_some() {
            return false;
        }
        self.data_dir = waybill_core::load::data_dir(&self.cfg);
        self.notes_dir = waybill_core::load::notes_dir_from(&self.cfg, self.data_dir.as_deref());
        self.data_dir.is_some()
    }

    fn reload_if_changed(&mut self) -> bool {
        let stamp = crate::watch::config_stamp();
        if stamp == self.stamp {
            return false;
        }
        let (cfg, _) = Config::load();
        let data_dir = waybill_core::load::data_dir(&cfg);
        let notes_dir = waybill_core::load::notes_dir_from(&cfg, data_dir.as_deref());
        self.cfg = cfg;
        self.stamp = stamp;
        self.data_dir = data_dir;
        self.notes_dir = notes_dir;
        true
    }
}

/// Prints one JSON line whenever the lamp or its numbers change. Waybar
/// keeps the process running.
pub fn run(demo: bool) -> anyhow::Result<()> {
    let mut cached = if demo {
        let stamp = crate::watch::config_stamp();
        let (cfg, _) = Config::load();
        Cached {
            cfg,
            stamp,
            data_dir: None,
            notes_dir: None,
        }
    } else {
        Cached::load()
    };
    let mut last = String::new();
    #[cfg(target_os = "linux")]
    let claims_dirs = match demo {
        true => vec![],
        false => waybill_core::claim::dirs().to_vec(),
    };
    #[cfg(target_os = "linux")]
    let mut watcher = crate::watch::DirWatch::open(
        cached.data_dir.as_deref(),
        cached.notes_dir.as_deref(),
        &claims_dirs,
        true,
    );
    // The last read failed: the folder it looked in may come back as another
    // one (a disk mounted over it), which nothing watches yet.
    let mut failed = false;
    loop {
        if !demo && (cached.find_folders() || failed) {
            #[cfg(target_os = "linux")]
            {
                watcher = crate::watch::DirWatch::open(
                    cached.data_dir.as_deref(),
                    cached.notes_dir.as_deref(),
                    &claims_dirs,
                    true,
                );
            }
        }
        let now = clock::now();
        let (line, _snap, _open_decisions) = {
            let snap = if demo {
                waybill_core::demo::snapshot(now, Zone::Local)
            } else {
                waybill_core::load::bar_snapshot(
                    &cached.cfg,
                    cached.notes_dir.as_deref(),
                    now,
                    Zone::Local,
                )
            };
            let decisions: std::collections::HashSet<String> = if demo {
                std::collections::HashSet::new()
            } else {
                snap.cards
                    .iter()
                    .filter(|c| c.decision && c.ended.is_none())
                    .map(|c| c.uuid.clone())
                    .collect()
            };
            let line =
                serde_json::to_string(&waybill_core::lamp::bar_line(&snap, &cached.cfg.bar))?;
            (line, snap, decisions)
        };
        failed = _snap.error.is_some();
        if line != last {
            let mut out = std::io::stdout().lock();
            // A closed pipe means waybar is gone.
            if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
                return Ok(());
            }
            last = line;
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(w) = watcher.as_ref() {
                let mut claim_watch = if demo {
                    None
                } else {
                    Some(crate::watch::ClaimWatch::snapshot(clock::now()))
                };
                loop {
                    let now = clock::now();
                    let mut timeout = crate::watch::until_outdated(&_snap, now);
                    let claim_timeout = claim_watch.as_ref().and_then(|cw| cw.timeout(now));
                    if let Some(ct) = claim_timeout {
                        timeout = timeout.min(ct);
                    }
                    let (wake, resync) = w.wait(timeout, |name| {
                        name.to_str()
                            .and_then(|n| n.strip_suffix(".md"))
                            .is_some_and(|u| _open_decisions.contains(u))
                    });
                    if orphaned() {
                        return Ok(());
                    }
                    match wake {
                        crate::watch::Wake::Closed => return Ok(()),
                        crate::watch::Wake::Changed => {
                            let cfg_changed = if demo {
                                let stamp = crate::watch::config_stamp();
                                if stamp != cached.stamp {
                                    let (cfg, _) = Config::load();
                                    cached.cfg = cfg;
                                    cached.stamp = stamp;
                                    true
                                } else {
                                    false
                                }
                            } else {
                                cached.reload_if_changed()
                            };
                            if resync || cfg_changed {
                                watcher = crate::watch::DirWatch::open(
                                    cached.data_dir.as_deref(),
                                    cached.notes_dir.as_deref(),
                                    &claims_dirs,
                                    true,
                                );
                            }
                            break;
                        }
                        crate::watch::Wake::Timeout => {
                            let now = clock::now();
                            if _snap.outdated(now) {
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
                continue;
            }
        }
        // Fallback polling when inotify is unavailable or on non-Linux targets.
        let mut dirs: Vec<PathBuf> = if demo {
            Vec::new()
        } else {
            cached.data_dir.clone().into_iter().collect()
        };
        if !demo {
            dirs.extend(waybill_core::claim::dirs());
        }
        let seen = signature(&dirs);
        for _ in 0..30 {
            std::thread::sleep(Duration::from_secs(2));
            if orphaned() {
                return Ok(());
            }
            if (!demo && cached.reload_if_changed()) || signature(&dirs) != seen {
                std::thread::sleep(Duration::from_millis(400));
                break;
            }
        }
        if demo {
            let stamp = crate::watch::config_stamp();
            if stamp != cached.stamp {
                let (cfg, _) = Config::load();
                cached.cfg = cfg;
                cached.stamp = stamp;
            }
        }
    }
}

/// This process's parent is gone and init adopted it.
fn orphaned() -> bool {
    #[cfg(unix)]
    // SAFETY: getppid has no failure mode.
    let adopted = unsafe { libc::getppid() } == 1;
    // Windows does not reparent; a closed pipe is the only sign there.
    #[cfg(not(unix))]
    let adopted = false;
    adopted
}

#[cfg(target_os = "linux")]
fn send(socket: &std::path::Path, line: &str) -> std::io::Result<()> {
    let mut s = std::os::unix::net::UnixStream::connect(socket)?;
    writeln!(s, "{line}")
}

/// What to ask of the drawer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Toggle,
    Show,
    Hide,
}

/// Where Waybar has the lamp, from its own config, for the compositors that
/// cannot say. Gantry's place comes from bar-anchor.
#[cfg(target_os = "linux")]
fn hint() -> bar_anchor::BarHint {
    if bar_anchor::gantry::running() {
        return bar_anchor::BarHint::default();
    }
    waybill_core::doctor::waybar_config()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|text| waybar_hint(&text))
        .unwrap_or_default()
}

/// The hint in a Waybar config. It is JSON with comments, which a scan for
/// the few keys that matter does not need to parse.
#[cfg(target_os = "linux")]
fn waybar_hint(text: &str) -> bar_anchor::BarHint {
    use bar_anchor::Edge;
    let text: String = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let after = |key: &str| -> Option<&str> {
        let at = text.find(&format!("\"{key}\""))? + key.len() + 2;
        Some(text[at..].trim_start().strip_prefix(':')?.trim_start())
    };
    let listed = |key: &str| {
        after(key)
            .and_then(|v| v.split_once(']'))
            .is_some_and(|(list, _)| list.contains("\"custom/waybill\""))
    };
    let edge = match after("position").and_then(|v| v.strip_prefix('"')) {
        Some(v) if v.starts_with("bottom") => Edge::Bottom,
        Some(v) if v.starts_with("left") => Edge::Left,
        Some(v) if v.starts_with("right") => Edge::Right,
        // Waybar's own default.
        _ => Edge::Top,
    };
    let size = after("height").and_then(|v| {
        let n: String = v.chars().take_while(char::is_ascii_digit).collect();
        n.parse().ok()
    });
    let along = [
        ("modules-left", 0.0),
        ("modules-center", 0.5),
        ("modules-right", 1.0),
    ]
    .into_iter()
    .find(|(key, _)| listed(key))
    .map(|(_, along)| along);
    bar_anchor::BarHint {
        edge: Some(edge),
        size,
        along,
    }
}

/// Asks the drawer to open at the bar icon under the pointer (or `center`ed
/// on the monitor), or to close. It is started first when it is not running,
/// unless it was only to close.
#[cfg(target_os = "linux")]
pub fn drawer(ask: Ask, center: bool) -> anyhow::Result<()> {
    use anyhow::Context;
    let socket = waybill_core::paths::runtime_dir().join("drawer.sock");
    if ask == Ask::Hide {
        // No drawer running is a closed one.
        let _ = send(&socket, &serde_json::json!({ "hide": true }).to_string());
        return Ok(());
    }
    // Ask the compositor first: the pointer is still on the icon.
    let anchor = bar_anchor::anchor("waybar", hint(), center);
    let key = if ask == Ask::Show { "show" } else { "toggle" };
    let line = serde_json::json!({ key: anchor }).to_string();
    if send(&socket, &line).is_ok() {
        return Ok(());
    }
    let board = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("waybill-board")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("waybill-board"));
    std::process::Command::new(&board)
        .arg("--drawer")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("could not start {}", board.display()))?;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(100));
        if send(&socket, &line).is_ok() {
            return Ok(());
        }
    }
    anyhow::bail!("the drawer did not come up")
}

/// The drawer is a GTK layer-shell surface over waybar, a Linux desktop
/// piece; the board is not built here.
#[cfg(not(target_os = "linux"))]
pub fn drawer(_ask: Ask, _center: bool) -> anyhow::Result<()> {
    anyhow::bail!("the drawer is a Linux (layer-shell) piece and is not on this platform yet")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn where_waybar_has_the_lamp() {
        use bar_anchor::Edge;
        let h = waybar_hint(
            r#"{
              // "position": "left",
              "position": "bottom", "height": 34,
              "modules-left": ["niri/workspaces"],
              "modules-center": [ "clock", "custom/waybill" ],
              "modules-right": ["tray"]
            }"#,
        );
        assert_eq!(
            (h.edge, h.size, h.along),
            (Some(Edge::Bottom), Some(34.0), Some(0.5))
        );
        // A lamp in a group is not placed; the edge still is.
        let h = waybar_hint(r#"{ "modules-right": ["group/lamps"] }"#);
        assert_eq!((h.edge, h.along), (Some(Edge::Top), None));
    }

    #[test]
    fn a_reader_does_not_look_like_a_change() {
        let dir = std::env::temp_dir().join(format!("waybill-sig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        put("taskchampion.sqlite3", "db");
        let dirs = [dir.clone()];
        let before = signature(&dirs);
        put("taskchampion.sqlite3-shm", "index");
        put("taskchampion.sqlite3-wal", "");
        assert_eq!(signature(&dirs), before, "a read");
        put("taskchampion.sqlite3-wal", "a write");
        assert_ne!(signature(&dirs), before, "a write");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
