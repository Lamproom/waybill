//! Where Waybill keeps things. Every location can be moved with an
//! environment variable, which tests and development builds use to stay away
//! from an installed copy.

use std::path::PathBuf;

pub fn home() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// A path under the home folder written with `~`, for messages.
pub fn tilde(p: &std::path::Path) -> String {
    match p.strip_prefix(home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        Err(_) => p.display().to_string(),
    }
}

/// Expands a leading `~`.
pub fn expand(s: &str) -> PathBuf {
    let s = s.trim();
    if s == "~" {
        home()
    } else if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        home().join(rest)
    } else {
        PathBuf::from(s)
    }
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn xdg_config() -> PathBuf {
    env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home().join(".config"))
}

pub(crate) fn xdg_data() -> PathBuf {
    env_dir("XDG_DATA_HOME").unwrap_or_else(|| home().join(".local").join("share"))
}

pub fn config_dir() -> PathBuf {
    if let Some(d) = env_dir("WAYBILL_CONFIG_DIR") {
        return d;
    }
    if cfg!(windows) {
        return env_dir("APPDATA")
            .unwrap_or_else(|| home().join("AppData").join("Roaming"))
            .join("waybill");
    }
    // XDG layout on macOS too: it is where developers keep dot-files.
    xdg_config().join("waybill")
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.toml")
}

/// The user's own stylesheet, layered over the theme.
pub fn style_file() -> PathBuf {
    config_dir().join("style.css")
}

/// Per-user directory for claims and the drawer's socket. It is emptied by a
/// reboot, which is the point: a claim does not outlive the session's machine.
pub fn runtime_dir() -> PathBuf {
    if let Some(d) = env_dir("WAYBILL_RUNTIME_DIR") {
        return d;
    }
    // Windows has no per-user temporary folder a reboot empties; claims
    // there are judged by their process, which a reboot ends anyway.
    if cfg!(windows) {
        return env_dir("LOCALAPPDATA")
            .unwrap_or_else(|| home().join("AppData").join("Local"))
            .join("waybill")
            .join("run");
    }
    if let Some(d) = env_dir("XDG_RUNTIME_DIR") {
        return d.join("waybill");
    }
    let base = env_dir("TMPDIR").unwrap_or_else(|| PathBuf::from("/tmp"));
    #[cfg(unix)]
    // SAFETY: getuid has no failure mode.
    let uid = unsafe { libc::getuid() };
    #[cfg(not(unix))]
    let uid = 0;
    base.join(format!("waybill-{uid}"))
}

/// Per-user directory for what has to outlive a reboot: the claims of tasks
/// the user started by hand.
pub fn state_dir() -> PathBuf {
    if let Some(d) = env_dir("WAYBILL_STATE_DIR") {
        return d;
    }
    // A copy kept apart by its runtime folder keeps this apart as well.
    if let Some(d) = env_dir("WAYBILL_RUNTIME_DIR") {
        return d.join("state");
    }
    if cfg!(windows) {
        return env_dir("LOCALAPPDATA")
            .unwrap_or_else(|| home().join("AppData").join("Local"))
            .join("waybill")
            .join("state");
    }
    env_dir("XDG_STATE_HOME")
        .unwrap_or_else(|| home().join(".local").join("state"))
        .join("waybill")
}

/// Writes a file whole: beside it first, then into place, so a crash or a
/// full disk leaves the old text rather than half of the new. A symlink's
/// target is what gets replaced, and it keeps its permissions.
pub fn write_whole(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut name = std::ffi::OsString::from(".");
    name.push(real.file_name().unwrap_or_default());
    name.push(format!(".{}.new", std::process::id()));
    let new = real.with_file_name(name);
    let written = (|| {
        let mut f = std::fs::File::create(&new)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        if let Ok(old) = std::fs::metadata(&real) {
            std::fs::set_permissions(&new, old.permissions())?;
        }
        std::fs::rename(&new, &real)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    written
}

/// Waybar's config directory.
pub fn waybar_dir() -> PathBuf {
    xdg_config().join("waybar")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_write_keeps_the_old_text() {
        let dir = std::env::temp_dir().join(format!("waybill-whole-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.md");
        write_whole(&file, "one").unwrap();
        write_whole(&file, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing left");
        #[cfg(unix)]
        {
            let link = dir.join("link.md");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            write_whole(&link, "three").unwrap();
            assert!(link.symlink_metadata().unwrap().is_symlink());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "three");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
