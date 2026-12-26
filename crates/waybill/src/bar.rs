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
    let mut watcher = crate::watch::DirWatch::open(
        cached.data_dir.as_deref(),
        cached.notes_dir.as_deref(),
        (!demo).then(waybill_core::claim::dir).as_deref(),
        true,
    );
    loop {
        let now = clock::now();
        #[cfg(target_os = "linux")]
        let snap_day = Zone::Local.day(now);
        let (line, _next_wait, _open_decisions) = {
            let (snap, next_wait) = if demo {
                (waybill_core::demo::snapshot(now, Zone::Local), None)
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
            (line, next_wait, decisions)
        };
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
                let claims_dir = (!demo).then(waybill_core::claim::dir);
                let mut claim_watch = if demo {
                    None
                } else {
                    Some(crate::watch::ClaimWatch::snapshot(clock::now()))
                };
                loop {
                    let now = clock::now();
                    let mut timeout = crate::watch::until_next_midnight(now, Zone::Local);
                    if let Some(wait_at) = _next_wait {
                        let d = Duration::from_secs((wait_at - now).max(1) as u64);
                        timeout = timeout.min(d);
                    }
                    let claim_timeout = claim_watch.as_ref().and_then(|cw| cw.timeout(now));
                    if let Some(ct) = claim_timeout {
                        timeout = timeout.min(ct);
                    }
                    let (wake, resync) = w.wait(Some(timeout), |name| {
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
                                    claims_dir.as_deref(),
                                    true,
                                );
                            }
                            break;
                        }
                        crate::watch::Wake::Timeout => {
                            let now = clock::now();
                            let day_rolled = Zone::Local.day(now) != snap_day
                                || _next_wait.is_some_and(|w| now >= w);
                            if day_rolled {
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
            dirs.push(waybill_core::claim::dir());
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

/// Asks the drawer to open at the bar icon under the pointer, starting the
/// drawer first if it is not running.
#[cfg(target_os = "linux")]
pub fn toggle() -> anyhow::Result<()> {
    use anyhow::Context;
    // Ask the compositor first: the pointer is still on the icon.
    let anchor = bar_anchor::anchor("waybar", bar_anchor::BarHint::default(), false);
    let line = serde_json::json!({ "toggle": anchor }).to_string();
    let socket = waybill_core::paths::runtime_dir().join("drawer.sock");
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
pub fn toggle() -> anyhow::Result<()> {
    anyhow::bail!("the drawer is a Linux (layer-shell) piece and is not on this platform yet")
}

#[cfg(test)]
mod tests {
    use super::*;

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
