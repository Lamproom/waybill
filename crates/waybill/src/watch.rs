//! Filesystem watching for `waybill bar` and `waybill serve`: Linux uses
//! `inotify` + `poll` (optionally watching stdout for waybar hangup); other
//! platforms fall back to polling file metadata.

#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::time::Duration;
use std::time::SystemTime;
#[cfg(target_os = "linux")]
use waybill_core::claim::{self, Claim};
#[cfg(target_os = "linux")]
use waybill_core::clock;
#[cfg(target_os = "linux")]
use waybill_core::model::Snapshot;

/// Metadata stamp of `config.toml` to detect edits without reparsing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigStamp(Option<(Option<SystemTime>, u64)>);

pub fn config_stamp() -> ConfigStamp {
    let meta = std::fs::metadata(waybill_core::paths::config_file()).ok();
    ConfigStamp(meta.map(|m| (m.modified().ok(), m.len())))
}

/// Active claims and their last alive state, checked in-process only when
/// `claims/` holds non-person claims.
#[cfg(target_os = "linux")]
pub struct ClaimWatch {
    entries: Vec<(Claim, bool)>,
    has_pid: bool,
    next_quiet: Option<i64>,
}

#[cfg(target_os = "linux")]
impl ClaimWatch {
    pub fn snapshot(now: i64) -> ClaimWatch {
        Self::from_claims(claim::list(), now)
    }

    fn from_claims(claims: Vec<Claim>, now: i64) -> ClaimWatch {
        let my_ns = waybill_core::process::namespace();
        let mut entries = Vec::new();
        let mut has_pid = false;
        let mut next_quiet: Option<i64> = None;
        for c in claims {
            let live = claim::alive(&c, now);
            // Already-dead claims only need re-evaluation if rewritten on disk
            // (caught by WatchKind::Claims via inotify).
            if !c.person && live {
                let tracks_pid =
                    c.pid.is_some() && c.born.is_some() && (c.ns.is_empty() || c.ns == my_ns);
                if tracks_pid {
                    has_pid = true;
                } else {
                    let at = c.touched + claim::QUIET;
                    next_quiet = Some(next_quiet.map_or(at, |cur| cur.min(at)));
                }
                entries.push((c, live));
            }
        }
        ClaimWatch {
            entries,
            has_pid,
            next_quiet,
        }
    }

    pub fn timeout(&self, now: i64) -> Option<Duration> {
        let quiet = self
            .next_quiet
            .map(|at| Duration::from_secs((at - now).max(1) as u64));
        if self.has_pid {
            let pid_tick = Duration::from_secs(5);
            Some(quiet.map_or(pid_tick, |q| q.min(pid_tick)))
        } else {
            quiet
        }
    }

    pub fn any_changed(&self, now: i64) -> bool {
        self.entries
            .iter()
            .any(|(c, was_live)| claim::alive(c, now) != *was_live)
    }
}

/// The longest single wait. The timers here stand still while the machine
/// sleeps, so what falls due by the clock is looked at against the clock at
/// least this often.
#[cfg(target_os = "linux")]
pub const NAP: Duration = Duration::from_secs(60);

/// Seconds until the next UTC hour boundary (at least 1).
#[cfg(target_os = "linux")]
pub fn until_next_hour(now: i64) -> Duration {
    Duration::from_secs((clock::HOUR - now.rem_euclid(clock::HOUR)).max(1) as u64)
}

/// How long until a reading of the list goes out of date by the clock alone
/// (see `Snapshot::outdated`), at least a second.
#[cfg(target_os = "linux")]
pub fn until_outdated(snap: &Snapshot, now: i64) -> Duration {
    let day = (now + snap.offset).div_euclid(clock::DAY) + 1;
    let mut at = day * clock::DAY - snap.offset;
    if let Some(due) = snap.next_due {
        at = at.min(due);
    }
    if snap.error.is_some() {
        at = at.min(snap.now + Snapshot::RETRY);
    }
    Duration::from_secs((at - now).max(1) as u64)
}

#[cfg(target_os = "linux")]
pub enum Wake {
    Changed,
    Timeout,
    Closed,
}

#[cfg(target_os = "linux")]
enum WatchKind {
    Data(PathBuf),
    Notes,
    Claims,
    Config(Vec<std::ffi::OsString>),
    MissingParent(std::ffi::OsString),
}

#[cfg(target_os = "linux")]
pub struct DirWatch {
    fd: std::os::fd::OwnedFd,
    watches: std::collections::HashMap<libc::c_int, Vec<WatchKind>>,
    watch_stdout: bool,
}

#[cfg(target_os = "linux")]
impl DirWatch {
    /// Builds an inotify watcher over the given directories, `config.toml` and
    /// the `taskrc` that names the first of them.
    /// Returns `None` when the list's own folders cannot be watched (no
    /// inotify, or no watches left), so callers can fall back to polling.
    pub fn open(
        data_dir: Option<&Path>,
        notes_dir: Option<&Path>,
        claims_dirs: &[PathBuf],
        taskrc: Option<&Path>,
        watch_stdout: bool,
    ) -> Option<DirWatch> {
        use std::os::fd::FromRawFd;
        // SAFETY: inotify_init1 returns a new fd or -1 on error.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return None;
        }
        // SAFETY: raw is a valid owned fd just returned by inotify_init1.
        let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
        let mut w = DirWatch {
            fd,
            watches: std::collections::HashMap::new(),
            watch_stdout,
        };
        if let Some(d) = data_dir
            && !w.add_dir_or_parent(d, WatchKind::Data(d.to_path_buf()))
        {
            return None;
        }
        if let Some(d) = notes_dir
            && !w.add_dir_or_parent(d, WatchKind::Notes)
        {
            return None;
        }
        for d in claims_dirs {
            w.add_dir_or_parent(d, WatchKind::Claims);
        }
        w.add_config(taskrc);
        Some(w)
    }

    /// Says whether the folder is watched.
    fn add_raw(&mut self, dir: &Path, mask: u32, kind: WatchKind) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let Ok(cpath) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        use std::os::fd::AsRawFd;
        // SAFETY: cpath is NUL-terminated and fd is a live inotify descriptor.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), cpath.as_ptr(), mask) };
        if wd >= 0 {
            self.watches.entry(wd).or_default().push(kind);
        }
        wd >= 0
    }

    /// Says whether the folder, or where it will appear, is watched.
    fn add_dir_or_parent(&mut self, target: &Path, kind: WatchKind) -> bool {
        let dir_mask = libc::IN_MODIFY
            | libc::IN_CLOSE_WRITE
            | libc::IN_MOVED_TO
            | libc::IN_MOVED_FROM
            | libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF
            | libc::IN_MASK_ADD;
        if target.is_dir() {
            return self.add_raw(target, dir_mask, kind);
        }
        // Watch the nearest existing ancestor for creation of the missing child.
        let mut cur = target;
        while let Some(parent) = cur.parent() {
            if parent.is_dir() {
                let Some(child) = cur.file_name() else {
                    return false;
                };
                let parent_mask = libc::IN_CREATE
                    | libc::IN_MOVED_TO
                    | libc::IN_DELETE_SELF
                    | libc::IN_MOVE_SELF
                    | libc::IN_MASK_ADD;
                return self.add_raw(
                    parent,
                    parent_mask,
                    WatchKind::MissingParent(child.to_owned()),
                );
            }
            cur = parent;
        }
        false
    }

    fn add_config(&mut self, taskrc: Option<&Path>) {
        let cfg = waybill_core::paths::config_file();
        let mut by_dir: Vec<(PathBuf, Vec<std::ffi::OsString>)> = Vec::new();
        let mut add = |p: &Path| {
            let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
                return;
            };
            match by_dir.iter_mut().find(|(d, _)| d == dir) {
                Some((_, names)) => names.push(name.to_owned()),
                None => by_dir.push((dir.to_path_buf(), vec![name.to_owned()])),
            }
        };
        for file in [Some(cfg.as_path()), taskrc].into_iter().flatten() {
            add(file);
            if let Ok(target) = std::fs::canonicalize(file)
                && target != file
            {
                add(&target);
            }
        }
        // The suite's theme: `serve` sends its colors to the phone.
        if let Some(theme) = bar_anchor::palette::theme_json_path() {
            add(&theme);
        }
        let mask = libc::IN_MODIFY
            | libc::IN_CLOSE_WRITE
            | libc::IN_MOVED_TO
            | libc::IN_MOVED_FROM
            | libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF
            | libc::IN_MASK_ADD;
        for (dir, names) in by_dir {
            if dir.is_dir() {
                self.add_raw(&dir, mask, WatchKind::Config(names));
            } else {
                self.add_dir_or_parent(&dir, WatchKind::Config(names));
            }
        }
    }

    /// Waits for a relevant filesystem event, `timeout` (or `NAP`, when that
    /// is shorter), or stdout hangup (when `watch_stdout` is enabled).
    /// Returns `(wake, needs_resync)`.
    pub fn wait(
        &self,
        timeout: Duration,
        note_filter: impl Fn(&std::ffi::OsStr) -> bool,
    ) -> (Wake, bool) {
        use std::os::fd::AsRawFd;
        use std::time::Instant;

        let deadline = Instant::now() + timeout.min(NAP);
        let mut fds = Vec::with_capacity(2);
        fds.push(libc::pollfd {
            fd: self.fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        if self.watch_stdout {
            fds.push(libc::pollfd {
                fd: libc::STDOUT_FILENO,
                events: libc::POLLERR,
                revents: 0,
            });
        }
        let mut resync = false;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return (Wake::Timeout, resync);
            }
            // Rounded up: a wait that ends a moment early is not the whole
            // one to whoever asked for it.
            let ms = left.as_micros().div_ceil(1000).min(i32::MAX as u128) as libc::c_int;
            for p in &mut fds {
                p.revents = 0;
            }
            // SAFETY: fds points to a valid slice of pollfd structs.
            let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return (Wake::Timeout, resync);
            }
            if self.watch_stdout
                && fds[1].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
            {
                return (Wake::Closed, resync);
            }
            if rc == 0 {
                return (Wake::Timeout, resync);
            }
            if fds[0].revents & libc::POLLIN != 0 {
                let (changed, dirty) = self.read_events(&note_filter);
                resync |= dirty;
                if changed {
                    // Let a burst of writes settle before reloading once.
                    std::thread::sleep(Duration::from_millis(350));
                    let (_, more) = self.read_events(|_| false);
                    resync |= more;
                    return (Wake::Changed, resync);
                }
                if resync {
                    return (Wake::Changed, true);
                }
            }
        }
    }

    fn read_events(&self, note_filter: impl Fn(&std::ffi::OsStr) -> bool) -> (bool, bool) {
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let ev_size = std::mem::size_of::<libc::inotify_event>();
        let mut buf = [0u8; 4096];
        let mut relevant = false;
        let mut resync = false;
        loop {
            // SAFETY: buf is valid writable memory of length buf.len().
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            let n = n as usize;
            let mut off = 0usize;
            while off + ev_size <= n {
                // SAFETY: off + ev_size <= n and read_unaligned avoids alignment UB.
                let ev = unsafe {
                    std::ptr::read_unaligned(buf.as_ptr().add(off).cast::<libc::inotify_event>())
                };
                let name_len = ev.len as usize;
                let name_end = (off + ev_size + name_len).min(n);
                let name = (name_len > 0).then(|| {
                    let raw = &buf[off + ev_size..name_end];
                    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                    std::ffi::OsStr::from_bytes(&raw[..end])
                });
                off += ev_size + name_len;

                if ev.mask & libc::IN_Q_OVERFLOW != 0 {
                    relevant = true;
                    resync = true;
                    continue;
                }
                let self_moved = ev.mask
                    & (libc::IN_DELETE_SELF
                        | libc::IN_MOVE_SELF
                        | libc::IN_IGNORED
                        | libc::IN_UNMOUNT)
                    != 0;
                let Some(kinds) = self.watches.get(&ev.wd) else {
                    continue;
                };
                for kind in kinds {
                    match kind {
                        WatchKind::Data(dir) => {
                            if self_moved {
                                relevant = true;
                                resync = true;
                            } else if let Some(nm) = name
                                // Every reader closes the journal it opened,
                                // whatever a writer left in it. What changes
                                // the list is a write.
                                && ev.mask & libc::IN_CLOSE_WRITE == 0
                                && !waybill_core::load::reader_file(&dir.join(nm))
                            {
                                relevant = true;
                            }
                        }
                        WatchKind::Notes => {
                            if self_moved {
                                relevant = true;
                                resync = true;
                            } else if let Some(nm) = name
                                && note_filter(nm)
                            {
                                relevant = true;
                            }
                        }
                        WatchKind::Claims => {
                            if self_moved {
                                resync = true;
                            }
                            relevant = true;
                        }
                        WatchKind::Config(names) => {
                            if self_moved
                                || name.is_some_and(|nm| names.iter().any(|w| w.as_os_str() == nm))
                            {
                                relevant = true;
                                resync = true;
                            }
                        }
                        WatchKind::MissingParent(child) => {
                            if self_moved || name == Some(child.as_os_str()) {
                                relevant = true;
                                resync = true;
                            }
                        }
                    }
                }
                if self_moved && ev.mask & libc::IN_IGNORED == 0 {
                    // Linux does not emit IN_IGNORED on directory rename; drop
                    // the stale watch right away before any debounce sleep.
                    // SAFETY: fd is a live inotify descriptor and ev.wd came from it.
                    unsafe {
                        libc::inotify_rm_watch(self.fd.as_raw_fd(), ev.wd);
                    }
                }
            }
        }
        (relevant, resync)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn claim(pid: Option<i32>, born: Option<u64>, touched: i64, person: bool) -> Claim {
        Claim {
            uuid: "u".into(),
            pid,
            born,
            who: "test".into(),
            session: String::new(),
            cwd: String::new(),
            since: touched,
            touched,
            ns: String::new(),
            person,
        }
    }

    /// A reader opens the database's journal for writing and closes it as it
    /// was. Taken for a change, each read brought on the next, for as long
    /// as the last writer had left something in the journal.
    #[test]
    fn reading_a_journal_left_behind_is_not_a_change() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("waybill-wal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wal = dir.join("taskchampion.sqlite3-wal");
        std::fs::write(&wal, "frames a writer left").unwrap();
        let w = DirWatch::open(Some(&dir), None, &[], None, false).unwrap();
        let open = || {
            std::fs::OpenOptions::new()
                .read(true)
                .append(true)
                .open(&wal)
                .unwrap()
        };
        drop(open());
        let (wake, _) = w.wait(Duration::from_millis(300), |_| false);
        assert!(matches!(wake, Wake::Timeout), "a read woke the reader");
        open().write_all(b"more").unwrap();
        let (wake, _) = w.wait(Duration::from_secs(5), |_| false);
        assert!(matches!(wake, Wake::Changed), "a write did not");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn claim_watch_does_not_schedule_timers_for_stale_or_person_claims() {
        let now = 10_000;
        let stale_pid = claim(Some(i32::MAX), Some(1), now, false);
        let stale_touch = claim(None, None, now - claim::QUIET - 10, false);
        let person = claim(None, None, now - claim::QUIET - 10, true);
        let cw = ClaimWatch::from_claims(vec![stale_pid, stale_touch, person], now);
        assert_eq!(cw.timeout(now), None);

        let live_touch = claim(None, None, now - 10, false);
        let cw = ClaimWatch::from_claims(vec![live_touch], now);
        assert_eq!(
            cw.timeout(now),
            Some(Duration::from_secs((claim::QUIET - 10) as u64))
        );

        let me = std::process::id() as i32;
        let (_, _, born) = waybill_core::process::stat(me).unwrap();
        let live_pid = claim(Some(me), Some(born), now, false);
        let cw = ClaimWatch::from_claims(vec![live_pid], now);
        assert_eq!(cw.timeout(now), Some(Duration::from_secs(5)));
    }
}
