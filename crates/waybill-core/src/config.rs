//! `~/.config/waybill/config.toml`. Every key is optional.

use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub task: TaskCfg,
    pub notes: NotesCfg,
    pub tags: TagsCfg,
    pub theme: ThemeCfg,
    pub lint: LintCfg,
    pub bar: BarCfg,
    pub board: BoardCfg,
    pub serve: ServeCfg,
    pub feeds: FeedsCfg,
    /// Why `config.toml` did not load, when these are the defaults standing
    /// in for it. Nothing is written then: the defaults name another list.
    #[serde(skip)]
    pub broken: Option<String>,
}

/// `waybill serve`, which the phone app reads the list from.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ServeCfg {
    /// The address to listen on.
    pub listen: String,
    /// The address the phone uses, as `waybill pair` hands it over. Empty
    /// means this machine's LAN address and the listening port.
    pub url: String,
    /// A certificate and its key (PEM) to serve HTTPS with. Without them
    /// the server speaks plain HTTP, fit only for a network you trust.
    pub cert: String,
    pub key: String,
}

impl Default for ServeCfg {
    fn default() -> Self {
        ServeCfg {
            listen: "0.0.0.0:8446".into(),
            url: String::new(),
            cert: String::new(),
            key: String::new(),
        }
    }
}

/// How the board's window behaves.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct BoardCfg {
    /// Open the window fullscreen, over the bar. Off by default: the window
    /// is an ordinary one the compositor places.
    pub fullscreen: bool,
}

/// The house rules `waybill lint` checks open tasks against.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct LintCfg {
    /// The longest a card title may be, in characters.
    pub title: usize,
    /// Tags allowed besides the hands and decision tags.
    pub tags: Vec<String>,
    /// Known projects. Empty means any project is fine. A dotted project
    /// passes when its family is listed.
    pub projects: Vec<String>,
}

impl Default for LintCfg {
    fn default() -> Self {
        LintCfg {
            title: 50,
            tags: vec!["research".into(), "bug".into(), "verify".into()],
            projects: vec![],
        }
    }
}

/// The waybar module.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct BarCfg {
    /// What the module shows. `{lamp}` is a dot, `{you}` the tasks waiting
    /// on you, `{holding}` those that hold others up, `{ready}`, `{doing}`
    /// and `{done}` the lane counts, `{dropped}` the cards dropped today,
    /// `{alarms}` the open alarms, `{send}` the projects an agent can be
    /// sent to.
    pub format: String,
    /// The same, when nothing of yours holds anything up.
    pub format_calm: String,
    /// The same, while an alarm is open.
    pub format_alarm: String,
}

impl Default for BarCfg {
    fn default() -> Self {
        BarCfg {
            format: "● {holding}".into(),
            format_calm: "●".into(),
            format_alarm: "● {alarms}".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TaskCfg {
    /// The Taskwarrior command. May carry arguments (`task rc:~/other.rc`).
    pub command: String,
}

impl Default for TaskCfg {
    fn default() -> Self {
        TaskCfg {
            command: "task".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct NotesCfg {
    /// Folder of `<uuid>.md` notes. Empty means `notes/` under Taskwarrior's
    /// data location.
    pub dir: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TagsCfg {
    /// Tags that mean "this needs a person's hands". An agent leaves these.
    pub hands: Vec<String>,
    /// The tag for a task blocked on a choice.
    pub decision: String,
    /// The tag for something broken that should be looked at first, such as
    /// a nightly job that failed. Any open task with it turns the lamp red.
    pub alarm: String,
    /// The tag on a task whose note holds a fork the agent settled itself
    /// (`waybill ask ID --proceed`), for the user to look over.
    pub heads_up: String,
}

impl Default for TagsCfg {
    fn default() -> Self {
        TagsCfg {
            hands: vec!["me".into()],
            decision: "decision".into(),
            alarm: "alarm".into(),
            heads_up: "headsup".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeCfg {
    /// The font family for the board, the drawer and the charts. None
    /// keeps the drawers' shared one.
    pub font: Option<String>,
    /// Ignored: the board followed the bar's colors with "waybar" until it
    /// took the drawers' shared look. Still read so an older config loads.
    pub from: Option<String>,
    /// Ignored, like `from`: the accent is the shared palette's. Redefine
    /// `@ba_accent` in a style.css to change it.
    pub accent: Option<String>,
}

/// Format of a custom external feed file.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FeedFormat {
    #[default]
    Json,
    MarkdownChecks,
}

/// One optional user-configured lightweight feed for the `Now` 10-Minute Queue.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CustomFeedCfg {
    pub id: String,
    pub label: String,
    pub file: String,
    pub format: FeedFormat,
    /// Optional shell-free argv command returning JSON items (cached by `ttl_secs`).
    pub command: Vec<String>,
    pub ttl_secs: u64,
    pub est_mins: u16,
    pub unblocks: u32,
    pub urgent: bool,
    pub url: String,
    pub action_label: String,
}

impl Default for CustomFeedCfg {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            file: String::new(),
            format: FeedFormat::Json,
            command: Vec::new(),
            ttl_secs: 300,
            est_mins: 5,
            unblocks: 1,
            urgent: false,
            url: String::new(),
            action_label: String::new(),
        }
    }
}

impl CustomFeedCfg {
    pub fn label_or_id(&self) -> &str {
        if !self.label.trim().is_empty() {
            self.label.trim()
        } else if !self.id.trim().is_empty() {
            self.id.trim()
        } else {
            "Feed"
        }
    }
}

/// External read-only human-blocking feeds shown inside `Now` (`tab 0`).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FeedsCfg {
    /// Read pending Signal Box (`credential-broker`) grant requests.
    pub broker: bool,
    /// Read unread GitHub notifications from Switchyard's `gh-inbox` probe.
    pub github: bool,
    /// Optional override for broker's `asks/` directory.
    pub broker_asks_dir: String,
    /// Optional override for Switchyard's state directory.
    pub switchyard_state_dir: String,
    /// Optional user-configured local feeds.
    pub custom: Vec<CustomFeedCfg>,
}

impl Default for FeedsCfg {
    fn default() -> Self {
        Self {
            broker: true,
            github: true,
            broker_asks_dir: String::new(),
            switchyard_state_dir: String::new(),
            custom: Vec::new(),
        }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// The config and, when the file would not load, why. A broken file
    /// falls back to the defaults so the board still opens, marked `broken`
    /// so that nothing is written through them.
    pub fn load() -> (Config, Option<String>) {
        let problem = match std::fs::read(crate::paths::config_file()) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => match Config::parse(&text) {
                    Ok(c) => return (c, None),
                    Err(e) => e,
                },
                Err(_) => "it is not UTF-8 text".to_string(),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Config::default(), None),
            Err(e) => e.to_string(),
        };
        let cfg = Config {
            broken: Some(problem.clone()),
            ..Config::default()
        };
        (cfg, Some(problem))
    }

    /// Refuses a write through a config that did not load.
    pub fn writable(&self) -> anyhow::Result<()> {
        match &self.broken {
            Some(why) => anyhow::bail!(
                "nothing was changed: {} did not load ({})",
                crate::paths::tilde(&crate::paths::config_file()),
                why.trim()
            ),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.task.command, "task");
        assert_eq!(c.tags.hands, ["me"]);
        let c = Config::parse("[tags]\nhands = [\"nate\"]\n[theme]\nfrom = \"none\"").unwrap();
        assert_eq!(c.tags.hands, ["nate"]);
        assert_eq!(c.tags.decision, "decision");
        // An older config's theme keys still load, and change nothing.
        assert_eq!(c.theme.font, None);
        assert!(Config::parse("[theme]\nfrom = \"waybar\"\naccent = \"#88c0d0\"").is_ok());
        assert!(!c.board.fullscreen);
        assert!(
            Config::parse("[board]\nfullscreen = true")
                .unwrap()
                .board
                .fullscreen
        );
        assert!(Config::parse("[tags]\nhand = 1").is_err());
    }
}
