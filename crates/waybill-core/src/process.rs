//! What claims need to know about processes, one way per platform: a
//! process's command name, its parent and its start time, this process's
//! parent, and when the machine booted. Linux reads `/proc`, macOS asks
//! `proc_pidinfo` and `sysctl`, and Windows walks a Toolhelp snapshot and
//! reads the process times.
//!
//! A start time only has to tell one process from a later one that got the
//! same pid, so its unit differs by platform: clock ticks since boot on
//! Linux, microseconds since the epoch on macOS, a `FILETIME` on Windows.

/// A process: its command name, its parent's pid and its start time.
pub type Stat = (String, i32, u64);

/// The process that started this one.
pub fn parent() -> i32 {
    #[cfg(unix)]
    // SAFETY: getppid has no failure mode.
    let pid = unsafe { libc::getppid() };
    #[cfg(windows)]
    let pid = stat(std::process::id() as i32).map_or(0, |s| s.1);
    #[cfg(not(any(unix, windows)))]
    let pid = 0;
    pid
}

/// The pid namespace this process is in ("pid:[4026531836]"), or nothing
/// where there is no such thing.
pub fn namespace() -> String {
    #[cfg(target_os = "linux")]
    return std::fs::read_link("/proc/self/ns/pid")
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    #[cfg(not(target_os = "linux"))]
    String::new()
}

/// `/proc/<pid>/stat`: the command, the parent and the start time.
#[cfg(target_os = "linux")]
pub fn stat(pid: i32) -> Option<Stat> {
    parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// The command sits in parentheses and may itself hold spaces and
/// parentheses, so everything is counted from the last `)`.
#[cfg(target_os = "linux")]
fn parse_stat(text: &str) -> Option<Stat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let comm = text.get(open + 1..close)?.to_string();
    let rest: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    // Dead, and only waiting for its parent to notice.
    if matches!(rest.first(), Some(&("Z" | "X" | "x"))) {
        return None;
    }
    // After the command: state, ppid, ... and starttime is the 22nd field.
    Some((
        comm,
        rest.get(1)?.parse().ok()?,
        rest.get(19)?.parse().ok()?,
    ))
}

/// When this machine booted, from `/proc/stat`.
#[cfg(target_os = "linux")]
pub fn boot_time() -> Option<i64> {
    std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()
}

/// `proc_pidinfo`'s BSD info: the name, the parent and the start time.
#[cfg(target_os = "macos")]
pub fn stat(pid: i32) -> Option<Stat> {
    if pid <= 0 {
        return None;
    }
    // SAFETY: proc_bsdinfo is plain data, and proc_pidinfo writes at most
    // `size` bytes into it.
    let info = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let got = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        );
        if got != size {
            return None;
        }
        info
    };
    // `pbi_comm` is cut at 16 bytes; `pbi_name` holds more when it is set.
    let name = c_text(&info.pbi_name);
    let comm = if name.is_empty() {
        c_text(&info.pbi_comm)
    } else {
        name
    };
    Some((
        comm,
        info.pbi_ppid as i32,
        info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
    ))
}

#[cfg(target_os = "macos")]
fn c_text(raw: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = raw
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// When this machine booted, from `sysctl kern.boottime`.
#[cfg(target_os = "macos")]
pub fn boot_time() -> Option<i64> {
    let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
    // SAFETY: timeval is plain data and sysctl writes at most `len` bytes.
    unsafe {
        let mut tv: libc::timeval = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::timeval>();
        let rc = libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            (&mut tv as *mut libc::timeval).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        );
        (rc == 0 && tv.tv_sec > 0).then_some(tv.tv_sec)
    }
}

/// A Toolhelp snapshot gives the name and the parent; the process times
/// give the start. A parent that started after its child is a later
/// process that reused a dead parent's pid, so the chain ends there.
#[cfg(windows)]
pub fn stat(pid: i32) -> Option<Stat> {
    let (comm, parent) = toolhelp(u32::try_from(pid).ok()?)?;
    let born = created(pid as u32)?;
    let parent = match created(parent) {
        Some(p) if p <= born => parent as i32,
        _ => 0,
    };
    Some((comm, parent, born))
}

/// The process's executable name without `.exe`, and its parent's pid.
#[cfg(windows)]
fn toolhelp(pid: u32) -> Option<(String, u32)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: the snapshot handle is closed before returning, and each
    // entry is plain data whose dwSize is set as Process32FirstW asks.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        let mut more = Process32FirstW(snap, &mut entry) != 0;
        while more {
            if entry.th32ProcessID == pid {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
                found = Some((exe_stem(&exe), entry.th32ParentProcessID));
                break;
            }
            more = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        found
    }
}

/// `bash.exe` is `bash`, the way the wrapper list names it.
#[cfg(any(windows, test))]
fn exe_stem(exe: &str) -> String {
    match exe.len().checked_sub(4) {
        Some(cut)
            if exe
                .get(cut..)
                .is_some_and(|e| e.eq_ignore_ascii_case(".exe")) =>
        {
            exe[..cut].to_string()
        }
        _ => exe.to_string(),
    }
}

/// When a running process started, as a `FILETIME`. `None` for a process
/// that has exited or that this user may not look at.
#[cfg(windows)]
fn created(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return None;
    }
    // SAFETY: the handle is closed before returning, and the FILETIMEs are
    // plain data GetProcessTimes fills.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut code = 0u32;
        let running = GetExitCodeProcess(h, &mut code) != 0 && code == STILL_ACTIVE as u32;
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut start, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
        let ok = GetProcessTimes(h, &mut start, &mut exit, &mut kernel, &mut user) != 0;
        CloseHandle(h);
        (running && ok)
            .then(|| (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime))
    }
}

/// When this machine booted: now, less the milliseconds it has been up.
#[cfg(windows)]
pub fn boot_time() -> Option<i64> {
    // SAFETY: GetTickCount64 has no failure mode.
    let up = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    Some(crate::clock::now() - (up / 1000) as i64)
}

/// No way to look at processes here: claims live by their last touch.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn stat(_pid: i32) -> Option<Stat> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn boot_time() -> Option<i64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_a_stat_line_with_a_strange_command() {
        let line = "1521414 (tmux: server (1)) S 1521404 1521404 1521404 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 30545967 1000 200 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 3 0 0";
        assert_eq!(
            parse_stat(line),
            Some(("tmux: server (1)".into(), 1521404, 30545967))
        );
        assert_eq!(parse_stat("garbage"), None);
        // Killed, and not yet waited for by its parent.
        assert_eq!(parse_stat(&line.replacen(") S ", ") Z ", 1)), None);
    }

    #[test]
    fn an_exe_name_loses_its_extension() {
        assert_eq!(exe_stem("bash.exe"), "bash");
        assert_eq!(exe_stem("PWSH.EXE"), "PWSH");
        assert_eq!(exe_stem("claude"), "claude");
        assert_eq!(exe_stem(".exe"), "");
    }

    /// A process can be looked up the way a claim's holder is: it has a
    /// name and the same start time each time it is asked, and a child it
    /// starts finds it as its parent. The test runs itself as that child.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    fn a_child_finds_its_parent() {
        const CHILD: &str = "WAYBILL_PROCESS_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            println!("parent={}", parent());
            return;
        }
        let me = std::process::id() as i32;
        let (comm, _, born) = stat(me).expect("this process");
        assert!(!comm.is_empty());
        assert_eq!(stat(me).map(|s| s.2), Some(born));
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "process::tests::a_child_finds_its_parent",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains(&format!("parent={me}\n")),
            "the child should name {me} as its parent: {text}"
        );
        let boot = boot_time().expect("a boot time");
        assert!(boot > 1_000_000_000 && boot <= crate::clock::now());
    }
}
