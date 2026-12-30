//! Ephemeral, read-only external queue feeds for Waybill's `Now` (`tab 0`) 10-Minute Queue.
//! Reads Signal Box (`credential-broker`) grant requests, Switchyard's `gh-inbox` probe state,
//! and optional user-configured JSON/Markdown/command feeds without touching Taskwarrior.

use crate::clock::{DAY, HOUR, days_from_civil};
use crate::config::{Config, CustomFeedCfg, FeedFormat};
use crate::paths;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const MAX_FEED_BYTES: u64 = 256 * 1024;
const MAX_CUSTOM_ITEMS: usize = 12;
const MAX_MD_ITEMS: usize = 8;
const CMD_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FeedKind {
    Broker,
    Github,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FeedAction {
    OpenUrl { url: String },
    Command { program: String, args: Vec<String> },
    OpenPath { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    pub id: String,
    pub source: FeedKind,
    pub source_label: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default = "default_unblocks")]
    pub unblocks: u32,
    #[serde(default = "default_est_mins")]
    pub est_mins: u16,
    #[serde(default)]
    pub urgent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<i64>,
    #[serde(default)]
    pub action_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<FeedAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

fn default_unblocks() -> u32 {
    1
}

fn default_est_mins() -> u16 {
    5
}

/// Validates that an external feed URL uses `http://` or `https://` only.
pub fn safe_url(raw: &str) -> Option<String> {
    let u = raw.trim();
    if u.starts_with("https://") || u.starts_with("http://") {
        Some(u.to_string())
    } else {
        None
    }
}

/// Parse an RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.frac](Z|+HH:MM|-HH:MM)`) into Unix seconds.
pub fn parse_rfc3339(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() < 20 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b't') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let mo: i64 = s.get(5..7)?.parse().ok()?;
    let d: i64 = s.get(8..10)?.parse().ok()?;
    let h: i64 = s.get(11..13)?.parse().ok()?;
    let mi: i64 = s.get(14..16)?.parse().ok()?;
    let se: i64 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    let rest = s.get(19..)?;
    let tz = &rest[rest.find(['Z', 'z', '+', '-'])?..];
    let offset_secs: i64 = if tz == "Z" || tz == "z" {
        0
    } else {
        let sign = match tz.as_bytes().first()? {
            b'+' => 1_i64,
            b'-' => -1_i64,
            _ => return None,
        };
        let off = &tz[1..];
        let (oh, om) = off.split_once(':')?;
        let oh: i64 = oh.parse().ok()?;
        let om: i64 = om.parse().ok()?;
        if oh > 23 || om > 59 {
            return None;
        }
        sign * (oh * HOUR + om * 60)
    };
    Some(days_from_civil(y, mo, d) * DAY + h * HOUR + mi * 60 + se - offset_secs)
}

fn isolated_env() -> bool {
    std::env::var_os("WAYBILL_RUNTIME_DIR").is_some_and(|v| !v.is_empty())
        || std::env::var_os("WAYBILL_CONFIG_DIR").is_some_and(|v| !v.is_empty())
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Signal Box's open `asks/` directory, or `None` when disabled/isolated without an override.
pub fn broker_asks_dir(cfg: &Config) -> Option<PathBuf> {
    if !cfg.feeds.broker {
        return None;
    }
    if let Some(d) = env_dir("WAYBILL_BROKER_ASKS_DIR") {
        return Some(d);
    }
    if !cfg.feeds.broker_asks_dir.trim().is_empty() {
        return Some(paths::expand(&cfg.feeds.broker_asks_dir));
    }
    if isolated_env() {
        return None;
    }
    if let Some(bh) = env_dir("BROKER_HOME") {
        return Some(bh.join("run").join("asks"));
    }
    #[cfg(windows)]
    {
        env_dir("LOCALAPPDATA")
            .or_else(|| Some(paths::home().join("AppData").join("Local")))
            .map(|d| d.join("broker").join("run").join("asks"))
    }
    #[cfg(not(windows))]
    {
        env_dir("XDG_RUNTIME_DIR").map(|d| d.join("broker").join("asks"))
    }
}

/// Switchyard's state directory holding `probes.json`, or `None` when disabled/isolated.
pub fn switchyard_state_dir(cfg: &Config) -> Option<PathBuf> {
    if !cfg.feeds.github {
        return None;
    }
    if let Some(d) = env_dir("WAYBILL_SWITCHYARD_STATE_DIR") {
        return Some(d);
    }
    if !cfg.feeds.switchyard_state_dir.trim().is_empty() {
        return Some(paths::expand(&cfg.feeds.switchyard_state_dir));
    }
    if isolated_env() {
        return None;
    }
    #[cfg(windows)]
    {
        env_dir("LOCALAPPDATA")
            .or_else(|| Some(paths::home().join("AppData").join("Local")))
            .map(|d| d.join("switchyard").join("state"))
    }
    #[cfg(not(windows))]
    {
        let base =
            env_dir("XDG_STATE_HOME").unwrap_or_else(|| paths::home().join(".local").join("state"));
        Some(base.join("switchyard"))
    }
}

/// Local files and directories whose changes should wake the board/drawer loader.
pub fn watch_targets(cfg: &Config) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(asks) = broker_asks_dir(cfg) {
        out.push(asks);
    }
    if let Some(sy) = switchyard_state_dir(cfg) {
        out.push(sy.join("probes.json"));
    }
    for feed in &cfg.feeds.custom {
        if !feed.file.trim().is_empty() {
            out.push(paths::expand(&feed.file));
        }
    }
    out
}

fn read_bounded(path: &Path) -> Option<String> {
    let f = std::fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    f.take(MAX_FEED_BYTES).read_to_end(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

#[derive(Deserialize)]
struct BrokerAsk {
    #[serde(default)]
    names: Vec<String>,
    #[serde(default, rename = "for")]
    duration: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    opened: String,
    #[serde(default)]
    deadline: String,
    #[serde(default)]
    queued: bool,
    #[serde(default)]
    pid: i32,
    #[serde(default)]
    approver: i32,
}

fn is_numeric_json(name: &str) -> bool {
    name.strip_suffix(".json")
        .is_some_and(|stem| !stem.is_empty() && stem.bytes().all(|b| b.is_ascii_digit()))
}

/// Read open Signal Box grant requests from `dir`, filtering dead owners and expired deadlines.
pub fn read_broker_asks(dir: &Path, now: i64, alive: impl Fn(i32) -> bool) -> Vec<QueueItem> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !is_numeric_json(name_str) || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let Some(raw) = read_bounded(&entry.path()) else {
            continue;
        };
        let Ok(ask) = serde_json::from_str::<BrokerAsk>(&raw) else {
            continue;
        };
        if ask.pid <= 0 {
            continue;
        }
        let owner = if ask.approver > 0 {
            ask.approver
        } else {
            ask.pid
        };
        let deadline = parse_rfc3339(&ask.deadline);
        if deadline.is_some_and(|dl| now > dl + 30) || !alive(owner) {
            continue;
        }
        let opened = parse_rfc3339(&ask.opened);
        let names = if ask.names.is_empty() {
            "secret".to_string()
        } else if ask.names.len() <= 2 {
            ask.names.join(", ")
        } else {
            format!("{} +{} more", ask.names[0], ask.names.len() - 1)
        };
        let title = if ask.duration.is_empty() {
            format!("Approve {names}")
        } else {
            format!("Approve {names} ({})", ask.duration)
        };
        let mut details = Vec::new();
        if !ask.reason.trim().is_empty() {
            details.push(ask.reason.trim().to_string());
        }
        if !ask.cwd.trim().is_empty()
            && let Some(base) = Path::new(&ask.cwd).file_name().and_then(|b| b.to_str())
        {
            details.push(base.to_string());
        }
        if ask.queued {
            details.push("queued behind another prompt".into());
        }
        out.push(QueueItem {
            id: format!("broker:{}", ask.pid),
            source: FeedKind::Broker,
            source_label: "Signal Box".into(),
            title,
            detail: details.join(" · "),
            unblocks: 1,
            est_mins: 1,
            urgent: true,
            since: opened,
            deadline,
            action_label: "Open Signal Box".into(),
            action: Some(FeedAction::Command {
                program: "broker".into(),
                args: vec!["board".into(), "--tab".into(), "asks".into()],
            }),
            url: None,
        });
    }
    out
}

#[derive(Deserialize)]
struct ProbeState {
    #[serde(default)]
    status: String,
    #[serde(default)]
    since: Option<f64>,
    #[serde(default)]
    failing_since: Option<f64>,
    #[serde(default)]
    reason: String,
}

fn parse_unread_count(reason: &str, seen_path: &Path) -> u32 {
    if let Some((lead, _)) = reason.trim().split_once(' ')
        && let Ok(n) = lead.parse::<u32>()
        && n > 0
    {
        return n;
    }
    if let Some(raw) = read_bounded(seen_path) {
        let lines = raw.lines().filter(|l| !l.trim().is_empty()).count();
        if lines > 0 {
            return lines as u32;
        }
    }
    1
}

/// Read unread GitHub notifications surfaced by Switchyard's `gh-inbox` probe.
pub fn read_github_inbox(state_dir: &Path) -> Vec<QueueItem> {
    let probes_path = state_dir.join("probes.json");
    let Some(raw) = read_bounded(&probes_path) else {
        return Vec::new();
    };
    let Ok(map) = serde_json::from_str::<HashMap<String, ProbeState>>(&raw) else {
        return Vec::new();
    };
    let Some(gh) = map.get("gh-inbox") else {
        return Vec::new();
    };
    if gh.status.is_empty() || gh.status.eq_ignore_ascii_case("up") {
        return Vec::new();
    }
    let seen_path = state_dir.join("gh-inbox.seen");
    let count = parse_unread_count(&gh.reason, &seen_path);
    let reason_lc = gh.reason.to_ascii_lowercase();
    let urgent = reason_lc.contains("advisory") || reason_lc.contains("vulnerability");
    let detail = gh
        .reason
        .split_once("unread:")
        .map(|(_, after)| after.trim().to_string())
        .unwrap_or_else(|| gh.reason.trim().to_string());
    let since = gh.failing_since.or(gh.since).map(|s| s as i64);
    let url = "https://github.com/notifications".to_string();
    vec![QueueItem {
        id: "github:gh-inbox".into(),
        source: FeedKind::Github,
        source_label: "GitHub".into(),
        title: if count == 1 {
            "1 unread GitHub notification".into()
        } else {
            format!("{count} unread GitHub notifications")
        },
        detail,
        unblocks: count,
        est_mins: (count.saturating_mul(2)).clamp(2, 10) as u16,
        urgent,
        since,
        deadline: None,
        action_label: "Open notifications".into(),
        action: Some(FeedAction::OpenUrl { url: url.clone() }),
        url: Some(url),
    }]
}

#[derive(Deserialize)]
struct RawCustomItem {
    #[serde(default)]
    id: Option<String>,
    title: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    unblocks: Option<u32>,
    #[serde(default)]
    est_mins: Option<u16>,
    #[serde(default)]
    urgent: Option<bool>,
    #[serde(default)]
    since: Option<i64>,
    #[serde(default)]
    deadline: Option<i64>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    action_label: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawCustomPayload {
    List(Vec<RawCustomItem>),
    Wrapped { items: Vec<RawCustomItem> },
}

fn default_action_for(
    feed: &CustomFeedCfg,
    url: Option<&str>,
    path: Option<&str>,
) -> (String, Option<FeedAction>) {
    if let Some(u) = url.and_then(safe_url) {
        let lbl = if !feed.action_label.trim().is_empty() {
            feed.action_label.trim().to_string()
        } else {
            format!("Open {}", feed.label_or_id())
        };
        return (lbl, Some(FeedAction::OpenUrl { url: u }));
    }
    if let Some(p) = path.map(str::trim).filter(|p| !p.is_empty()) {
        let lbl = if !feed.action_label.trim().is_empty() {
            feed.action_label.trim().to_string()
        } else {
            "Open file".into()
        };
        return (
            lbl,
            Some(FeedAction::OpenPath {
                path: paths::expand(p).to_string_lossy().into_owned(),
            }),
        );
    }
    if !feed.url.trim().is_empty()
        && let Some(u) = safe_url(&feed.url)
    {
        let lbl = if !feed.action_label.trim().is_empty() {
            feed.action_label.trim().to_string()
        } else {
            format!("Open {}", feed.label_or_id())
        };
        return (lbl, Some(FeedAction::OpenUrl { url: u }));
    }
    ("View".into(), None)
}

fn extract_inline_url(text: &str) -> Option<String> {
    for tok in text.split_whitespace() {
        let clean =
            tok.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | ',' | '.'));
        if let Some(u) = safe_url(clean) {
            return Some(u);
        }
    }
    None
}

fn parse_custom_json(feed: &CustomFeedCfg, raw: &str, file_path: Option<&Path>) -> Vec<QueueItem> {
    let Ok(payload) = serde_json::from_str::<RawCustomPayload>(raw) else {
        return Vec::new();
    };
    let list = match payload {
        RawCustomPayload::List(v) => v,
        RawCustomPayload::Wrapped { items } => items,
    };
    let fallback_path = file_path.map(|p| p.to_string_lossy().into_owned());
    list.into_iter()
        .take(MAX_CUSTOM_ITEMS)
        .enumerate()
        .filter(|(_, r)| !r.title.trim().is_empty())
        .map(|(i, r)| {
            let safe = r
                .url
                .as_deref()
                .and_then(safe_url)
                .or_else(|| safe_url(&feed.url));
            let path = r.path.as_deref().or(fallback_path.as_deref());
            let (mut action_label, action) = default_action_for(feed, safe.as_deref(), path);
            if let Some(custom_lbl) = r
                .action_label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                action_label = custom_lbl.to_string();
            }
            QueueItem {
                id: format!(
                    "custom:{}:{}",
                    feed.id,
                    r.id.unwrap_or_else(|| i.to_string())
                ),
                source: FeedKind::Custom,
                source_label: feed.label_or_id().to_string(),
                title: r.title.trim().to_string(),
                detail: r.detail.trim().to_string(),
                unblocks: r.unblocks.unwrap_or(feed.unblocks).max(1),
                est_mins: r.est_mins.unwrap_or(feed.est_mins).clamp(1, 10),
                urgent: r.urgent.unwrap_or(feed.urgent),
                since: r.since,
                deadline: r.deadline,
                action_label,
                action,
                url: safe,
            }
        })
        .collect()
}

fn parse_markdown_checks(feed: &CustomFeedCfg, raw: &str, file_path: &Path) -> Vec<QueueItem> {
    let mut in_fence = false;
    let mut out = Vec::new();
    let fallback = file_path.to_string_lossy().into_owned();
    for (line_no, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let body = trimmed
            .strip_prefix("- [ ] ")
            .or_else(|| trimmed.strip_prefix("* [ ] "));
        let Some(text) = body.map(str::trim).filter(|t| !t.is_empty()) else {
            continue;
        };
        let inline_url = extract_inline_url(text).or_else(|| safe_url(&feed.url));
        let (action_label, action) =
            default_action_for(feed, inline_url.as_deref(), Some(&fallback));
        out.push(QueueItem {
            id: format!("custom:{}:L{}", feed.id, line_no + 1),
            source: FeedKind::Custom,
            source_label: feed.label_or_id().to_string(),
            title: text.to_string(),
            detail: file_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string(),
            unblocks: feed.unblocks.max(1),
            est_mins: feed.est_mins.clamp(1, 10),
            urgent: feed.urgent,
            since: None,
            deadline: None,
            action_label,
            action,
            url: inline_url,
        });
        if out.len() >= MAX_MD_ITEMS {
            break;
        }
    }
    out
}

fn run_feed_command(cmd: &[String]) -> Option<String> {
    let (program, args) = cmd.split_first()?;
    if program.trim().is_empty() {
        return None;
    }
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.by_ref().take(MAX_FEED_BYTES).read_to_end(&mut buf);
        let _ = tx.send(String::from_utf8(buf).ok());
    });
    let deadline = Instant::now() + CMD_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                return rx.recv_timeout(Duration::from_millis(200)).ok().flatten();
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// In-memory TTL cache for optional command-backed custom feeds.
#[derive(Default)]
pub struct FeedCache {
    entries: HashMap<String, (Instant, Vec<QueueItem>)>,
}

impl FeedCache {
    pub fn collect(&mut self, cfg: &Config, now: i64) -> Vec<QueueItem> {
        let mut items = Vec::new();
        if let Some(asks) = broker_asks_dir(cfg) {
            items.extend(read_broker_asks(&asks, now, |pid| {
                crate::process::stat(pid).is_some()
            }));
        }
        if let Some(sy) = switchyard_state_dir(cfg) {
            items.extend(read_github_inbox(&sy));
        }
        for feed in &cfg.feeds.custom {
            items.extend(self.read_custom(feed));
        }
        rank_queue(&mut items);
        items
    }

    fn read_custom(&mut self, feed: &CustomFeedCfg) -> Vec<QueueItem> {
        if !feed.command.is_empty() {
            let ttl = Duration::from_secs(feed.ttl_secs.max(15));
            if let Some((at, cached)) = self.entries.get(&feed.id)
                && at.elapsed() < ttl
            {
                return cached.clone();
            }
            let parsed = run_feed_command(&feed.command)
                .map(|raw| parse_custom_json(feed, &raw, None))
                .unwrap_or_default();
            self.entries
                .insert(feed.id.clone(), (Instant::now(), parsed.clone()));
            return parsed;
        }
        if feed.file.trim().is_empty() {
            return Vec::new();
        }
        let path = paths::expand(&feed.file);
        let Some(raw) = read_bounded(&path) else {
            return Vec::new();
        };
        match feed.format {
            FeedFormat::Json => parse_custom_json(feed, &raw, Some(&path)),
            FeedFormat::MarkdownChecks => parse_markdown_checks(feed, &raw, &path),
        }
    }
}

/// One-shot feed collection for CLI and non-cached callers.
pub fn collect(cfg: &Config, now: i64) -> Vec<QueueItem> {
    FeedCache::default().collect(cfg, now)
}

/// Rank external items by "unblocks the most waiting work in under 10 minutes":
/// urgent blockers first (Signal Box prompts before other urgent items), then exact integer
/// unblocks-per-minute ratio, then higher unblocks, shorter duration, oldest waiting time.
pub fn rank_queue(items: &mut [QueueItem]) {
    items.sort_by(|a, b| {
        b.urgent
            .cmp(&a.urgent)
            .then_with(|| {
                let ab = a.source == FeedKind::Broker;
                let bb = b.source == FeedKind::Broker;
                bb.cmp(&ab)
            })
            .then_with(|| {
                let lhs = u64::from(b.unblocks) * u64::from(a.est_mins.max(1));
                let rhs = u64::from(a.unblocks) * u64::from(b.est_mins.max(1));
                lhs.cmp(&rhs)
            })
            .then_with(|| b.unblocks.cmp(&a.unblocks))
            .then_with(|| a.est_mins.cmp(&b.est_mins))
            .then_with(|| {
                a.since
                    .unwrap_or(i64::MAX)
                    .cmp(&b.since.unwrap_or(i64::MAX))
            })
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Execute a queue card's direct action without invoking a shell.
pub fn run_action(action: &FeedAction) -> Result<String> {
    match action {
        FeedAction::OpenUrl { url } => {
            let safe = safe_url(url).context("refusing non-http(s) URL from feed")?;
            spawn_opener(&safe)?;
            Ok(format!("Opened {safe}"))
        }
        FeedAction::OpenPath { path } => {
            let expanded = paths::expand(path);
            let target = expanded.to_string_lossy().into_owned();
            spawn_opener(&target)?;
            Ok(format!("Opened {}", paths::tilde(&expanded)))
        }
        FeedAction::Command { program, args } => {
            if program.trim().is_empty() {
                bail!("feed command is empty");
            }
            let mut child = Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("could not run `{program}`"))?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(format!("Started {program}"))
        }
    }
}

fn spawn_opener(target: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(target);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", target]);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(target);
        c
    };
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("could not open target")?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Synthetic queue items for `waybill-board --demo --demo-queue`.
pub fn demo_items(now: i64) -> Vec<QueueItem> {
    let mut items = vec![
        QueueItem {
            id: "broker:4242".into(),
            source: FeedKind::Broker,
            source_label: "Signal Box".into(),
            title: "Approve CLOUDFLARE_API_TOKEN (15m)".into(),
            detail: "tender spend read · touch YubiKey".into(),
            unblocks: 2,
            est_mins: 1,
            urgent: true,
            since: Some(now - 90),
            deadline: Some(now + 210),
            action_label: "Open Signal Box".into(),
            action: Some(FeedAction::Command {
                program: "broker".into(),
                args: vec!["board".into(), "--tab".into(), "asks".into()],
            }),
            url: None,
        },
        QueueItem {
            id: "github:gh-inbox".into(),
            source: FeedKind::Github,
            source_label: "GitHub".into(),
            title: "3 unread GitHub notifications".into(),
            detail: "2 PR waybill, 1 Issue tender".into(),
            unblocks: 3,
            est_mins: 6,
            urgent: false,
            since: Some(now - 1800),
            deadline: None,
            action_label: "Open notifications".into(),
            action: Some(FeedAction::OpenUrl {
                url: "https://github.com/notifications".into(),
            }),
            url: Some("https://github.com/notifications".into()),
        },
        QueueItem {
            id: "custom:suno:L1".into(),
            source: FeedKind::Custom,
            source_label: "Suno queue".into(),
            title: "Review 2 ambient boss takes before Friday".into(),
            detail: "suno-queue.md".into(),
            unblocks: 2,
            est_mins: 5,
            urgent: false,
            since: Some(now - 3600),
            deadline: None,
            action_label: "Open queue".into(),
            action: Some(FeedAction::OpenUrl {
                url: "https://suno.com/".into(),
            }),
            url: Some("https://suno.com/".into()),
        },
    ];
    rank_queue(&mut items);
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waybill-feeds-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_rfc3339_with_offsets_and_fractions() {
        let z = parse_rfc3339("2026-12-30T20:00:00Z").unwrap();
        let frac = parse_rfc3339("2026-12-30T20:00:00.123456Z").unwrap();
        let off = parse_rfc3339("2026-12-30T14:00:00-06:00").unwrap();
        assert_eq!(z, frac);
        assert_eq!(z, off);
        assert!(parse_rfc3339("not-a-date").is_none());
    }

    #[test]
    fn reads_broker_asks_and_skips_dead_or_expired() {
        let dir = temp_dir("broker");
        let now = parse_rfc3339("2026-12-30T20:00:00Z").unwrap();
        std::fs::write(
            dir.join("101.json"),
            r#"{"names":["LINODE_PAT"],"for":"15m","reason":"read spend","cwd":"/home/nate/Sites/tender","opened":"2026-12-30T19:59:00Z","deadline":"2026-12-30T20:05:00Z","pid":101,"approver":201}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("102.json"),
            r#"{"names":["OLD"],"for":"15m","opened":"2026-12-30T19:00:00Z","deadline":"2026-12-30T19:50:00Z","pid":102,"approver":202}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("103.json"),
            r#"{"names":["DEAD"],"for":"15m","opened":"2026-12-30T19:59:00Z","deadline":"2026-12-30T20:05:00Z","pid":103,"approver":203}"#,
        )
        .unwrap();
        let items = read_broker_asks(&dir, now, |pid| pid == 201);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "broker:101");
        assert!(items[0].urgent);
        assert_eq!(items[0].est_mins, 1);
        assert!(items[0].title.contains("LINODE_PAT"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_switchyard_github_probe_when_down_only() {
        let dir = temp_dir("github");
        std::fs::write(
            dir.join("probes.json"),
            r#"{"gh-inbox":{"status":"up","since":1798611692.0,"reason":"inbox empty"}}"#,
        )
        .unwrap();
        assert!(read_github_inbox(&dir).is_empty());

        std::fs::write(
            dir.join("probes.json"),
            r#"{"gh-inbox":{"status":"down","since":1798611692.0,"failing_since":1798611800.0,"reason":"3 unread: 2 PR waybill, 1 SecurityAdvisory tender"}}"#,
        )
        .unwrap();
        let items = read_github_inbox(&dir);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].unblocks, 3);
        assert!(items[0].urgent, "security advisory marks urgent");
        assert_eq!(
            items[0].url.as_deref(),
            Some("https://github.com/notifications")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_feeds_reject_unsafe_urls_and_rank_by_leverage() {
        let dir = temp_dir("custom");
        let md = dir.path_buf().join("queue.md");
        let _ = &md;
        let md_path = dir.join("queue.md");
        std::fs::write(
            &md_path,
            "# Queue\n- [x] Done item\n- [ ] Check https://example.com/mr/1\n```md\n- [ ] ignored in fence\n```\n",
        )
        .unwrap();
        let cfg = CustomFeedCfg {
            id: "mrs".into(),
            label: "MRs".into(),
            format: FeedFormat::MarkdownChecks,
            unblocks: 2,
            est_mins: 4,
            ..Default::default()
        };
        let md_items =
            parse_markdown_checks(&cfg, &std::fs::read_to_string(&md_path).unwrap(), &md_path);
        assert_eq!(md_items.len(), 1);
        assert_eq!(md_items[0].url.as_deref(), Some("https://example.com/mr/1"));

        let json_cfg = CustomFeedCfg {
            id: "bad".into(),
            label: "Bad".into(),
            ..Default::default()
        };
        let j_items = parse_custom_json(
            &json_cfg,
            r#"[{"title":"bad link","url":"javascript:alert(1)"}]"#,
            None,
        );
        assert!(j_items[0].url.is_none());
        assert!(j_items[0].action.is_none());

        let mut ranked = vec![
            QueueItem {
                id: "slow".into(),
                source: FeedKind::Custom,
                source_label: "C".into(),
                title: "slow".into(),
                detail: String::new(),
                unblocks: 1,
                est_mins: 8,
                urgent: false,
                since: Some(10),
                deadline: None,
                action_label: String::new(),
                action: None,
                url: None,
            },
            QueueItem {
                id: "fast".into(),
                source: FeedKind::Custom,
                source_label: "C".into(),
                title: "fast".into(),
                detail: String::new(),
                unblocks: 3,
                est_mins: 3,
                urgent: false,
                since: Some(20),
                deadline: None,
                action_label: String::new(),
                action: None,
                url: None,
            },
            QueueItem {
                id: "urgent".into(),
                source: FeedKind::Broker,
                source_label: "Signal Box".into(),
                title: "touch".into(),
                detail: String::new(),
                unblocks: 1,
                est_mins: 1,
                urgent: true,
                since: Some(30),
                deadline: None,
                action_label: String::new(),
                action: None,
                url: None,
            },
        ];
        rank_queue(&mut ranked);
        let ids: Vec<&str> = ranked.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["urgent", "fast", "slow"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    trait PathSelf {
        fn path_buf(&self) -> PathBuf;
    }
    impl PathSelf for PathBuf {
        fn path_buf(&self) -> PathBuf {
            self.clone()
        }
    }
}
