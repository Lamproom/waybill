//! The house rules for a tidy list: short titles, known tags, a project and
//! a priority on every open task, and no drop closed as done.

use crate::config::Config;
use crate::task::Task;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub uuid: String,
    pub title: String,
    pub project: String,
    /// `title-long`, `title-period`, `tag-unknown`, `no-project`,
    /// `project-unknown`, `no-priority`, `done-as-drop` or `ask-no-pick`.
    pub rule: &'static str,
    pub message: String,
}

/// What is wrong with a title on its own, as (rule, message).
pub fn title(title: &str, limit: usize) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let n = title.chars().count();
    if n > limit {
        out.push((
            "title-long",
            format!("the title is {n} characters; keep it to {limit} and put the rest in the note"),
        ));
    }
    if title.trim_end().ends_with('.') {
        out.push(("title-period", "the title ends with a period".to_string()));
    }
    out
}

fn known_project(project: &str, known: &[String]) -> bool {
    known.is_empty()
        || known.iter().any(|k| {
            project == k
                || project
                    .strip_prefix(k.as_str())
                    .is_some_and(|rest| rest.starts_with('.'))
        })
}

fn tag_rules(tags: &[String], cfg: &Config) -> Vec<(&'static str, String)> {
    tags.iter()
        .filter(|tag| {
            !(cfg.tags.hands.contains(tag)
                || **tag == cfg.tags.decision
                || **tag == cfg.tags.alarm
                || **tag == cfg.tags.heads_up
                || cfg.lint.tags.contains(tag))
        })
        .map(|tag| {
            (
                "tag-unknown",
                format!("+{tag} is not one of the list's tags"),
            )
        })
        .collect()
}

fn project_rules(project: &str, cfg: &Config) -> Vec<(&'static str, String)> {
    if project.is_empty() {
        vec![("no-project", "the task has no project".into())]
    } else if !known_project(project, &cfg.lint.projects) {
        vec![(
            "project-unknown",
            format!("{project} is not a known project"),
        )]
    } else {
        vec![]
    }
}

/// What is wrong with one task's shape, as (rule, message): the title
/// rules, then tags, project and priority. `waybill lint` runs it over the
/// open list and `waybill add` over a task before it is filed.
pub fn shape(
    title_text: &str,
    project: &str,
    priority: Option<&str>,
    tags: &[String],
    cfg: &Config,
) -> Vec<(&'static str, String)> {
    let mut out = title(title_text, cfg.lint.title);
    out.extend(tag_rules(tags, cfg));
    out.extend(project_rules(project, cfg));
    if priority.is_none_or(str::is_empty) {
        out.push(("no-priority", "the task has no priority".into()));
    }
    out
}

/// What a change to a task would break. Only the changed field is judged,
/// so editing a card that already breaks a rule elsewhere is not refused.
pub fn change(c: &crate::act::Change, cfg: &Config) -> Vec<(&'static str, String)> {
    use crate::act::Change;
    match c {
        Change::Title(t) => title(
            &t.split_whitespace().collect::<Vec<_>>().join(" "),
            cfg.lint.title,
        ),
        Change::AddTag(t) => tag_rules(std::slice::from_ref(t), cfg),
        Change::Project(p) => project_rules(p.trim(), cfg),
        Change::Priority(' ') => vec![("no-priority", "the task has no priority".into())],
        _ => vec![],
    }
}

/// What is wrong with a task about to be added.
pub fn new_task(new: &crate::act::NewTask, cfg: &Config) -> Vec<(&'static str, String)> {
    let title = new.title.split_whitespace().collect::<Vec<_>>().join(" ");
    let priority = new.priority.map(|p| p.to_string());
    shape(
        &title,
        new.project.as_deref().unwrap_or("").trim(),
        priority.as_deref(),
        &new.tags,
        cfg,
    )
}

/// Words in a closing line that say the work was not done.
const DROP_WORDS: [&str; 18] = [
    "won't do",
    "wont do",
    "not doing",
    "dropped in",
    "dropped as",
    "superseded",
    "duplicate of",
    "dup of",
    "already done",
    "already fixed",
    "already shipped",
    "not wanted",
    "no longer needed",
    "obsolete",
    "moot",
    "can't reproduce",
    "cannot reproduce",
    "closed without",
];

/// Whether `line` holds `words` as whole words: "smooth" is not "moot".
fn says(line: &str, words: &str) -> bool {
    line.match_indices(words).any(|(at, _)| {
        let inside = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        !inside(line[..at].chars().next_back()) && !inside(line[at + words.len()..].chars().next())
    })
}

/// How far back `done-as-drop` looks: long enough to catch a slip, short
/// enough that the backfill's leftovers stay quiet.
pub const DROP_LOOKBACK: i64 = 14 * crate::clock::DAY;

/// How long after a task's end a line still counts as the one it closed
/// with. Taskwarrior moves a line on by a second when that one is taken, and
/// somebody may close first and say why next.
const AFTERWORD: i64 = 60;

/// Tasks closed as done in the last two weeks whose closing line reads like
/// a drop. Fix one with `waybill drop`.
pub fn closes(tasks: &[Task], now: i64) -> Vec<Finding> {
    tasks
        .iter()
        .filter(|t| t.status == crate::task::Status::Completed)
        .filter(|t| t.end.is_some_and(|e| e >= now - DROP_LOOKBACK))
        .filter_map(|t| {
            // What a drop says on the tasks it frees is about the other one,
            // and a pick settled days after the close about that pick.
            let end = t.end? + AFTERWORD;
            let mut said = t.annotations.iter().rev();
            let line = said.find(|a| {
                a.entry <= end && !a.description.starts_with(crate::agent::CAME_FREE)
            })?;
            let line = line.description.to_lowercase().replace('\u{2019}', "'");
            let word = DROP_WORDS.iter().find(|w| says(&line, w))?;
            Some(Finding {
                uuid: t.uuid.clone(),
                title: t.description.clone(),
                project: t.project.clone().unwrap_or_default(),
                rule: "done-as-drop",
                message: format!(
                    "closed as done, but its closing line says {word:?}; if it was not done, `waybill drop {} --wont|--invalid|--dup-of ID`",
                    &t.uuid[..8.min(t.uuid.len())]
                ),
            })
        })
        .collect()
}

/// Open decisions that neither carry the asking agent's pick nor say why
/// they have none. `note` reads a task's note.
pub fn asks(tasks: &[Task], cfg: &Config, note: impl Fn(&str) -> Option<String>) -> Vec<Finding> {
    tasks
        .iter()
        .filter(|t| t.open() && t.has_tag(&cfg.tags.decision))
        .filter_map(|t| {
            let ch = crate::note::choices(&note(&t.uuid).unwrap_or_default());
            if ch.pick.is_some() || ch.open.is_some() {
                return None;
            }
            Some(Finding {
                uuid: t.uuid.clone(),
                title: t.description.clone(),
                project: t.project.clone().unwrap_or_default(),
                rule: "ask-no-pick",
                message: "the decision names no pick; mark the option you would take with \
                          `(pick)` and add a `Why:` line under the options, or say `Open: why` \
                          when it needs the user's judgment"
                    .into(),
            })
        })
        .collect()
}

/// Checks every open task.
pub fn check(tasks: &[Task], cfg: &Config) -> Vec<Finding> {
    let mut out = Vec::new();
    for t in tasks.iter().filter(|t| t.open()) {
        let project = t.project.clone().unwrap_or_default();
        for (rule, message) in shape(
            &t.description,
            &project,
            t.priority.as_deref(),
            &t.tags,
            cfg,
        ) {
            out.push(Finding {
                uuid: t.uuid.clone(),
                title: t.description.clone(),
                project: project.clone(),
                rule,
                message,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::{NOW, task};

    #[test]
    fn a_drop_word_inside_another_word_is_not_one() {
        assert!(says("now moot, see the other card", "moot"));
        assert!(says("moot", "moot"));
        assert!(!says("smoothed the camera follow", "moot"));
        assert!(!says("dropped into the pit", "dropped in"));
    }

    #[test]
    fn a_decision_without_a_pick_is_caught() {
        let cfg = Config::default();
        let mut ask = task("ask", "Pick the font");
        ask.tags = vec!["decision".into()];
        let mut picked = task("picked", "Pick the color");
        picked.tags = vec!["decision".into()];
        let mut open = task("open", "Pick the name");
        open.tags = vec!["decision".into()];
        let tasks = [ask, picked, open, task("plain", "Fix it")];
        let found = asks(&tasks, &cfg, |u| {
            Some(match u {
                "picked" => "## Options\n\n- Red (pick)\n- Blue\n".into(),
                "open" => "## Options\n\n- A\n- B\n\nOpen: taste\n".into(),
                _ => "## Options\n\n- A\n- B\n".into(),
            })
        });
        let flagged: Vec<&str> = found.iter().map(|f| f.uuid.as_str()).collect();
        assert_eq!(flagged, ["ask"]);
        assert_eq!(found[0].rule, "ask-no-pick");
    }

    #[test]
    fn a_drop_closed_as_done_is_caught() {
        use crate::task::{Annotation, Status};
        let closed = |uuid: &str, line: &str, ago: i64| {
            let mut t = task(uuid, uuid);
            t.status = Status::Completed;
            t.end = Some(NOW - ago);
            t.annotations = vec![Annotation {
                entry: NOW - ago,
                description: line.into(),
            }];
            t
        };
        let day = crate::clock::DAY;
        let tasks = [
            closed("drop", "Superseded by the atlas ADR", day),
            closed("smart", "Nate: won\u{2019}t do, keep it", day),
            closed("real", "Shipped in a1b2c3d", day),
            closed("old", "already done in 51c83b0", 30 * day),
        ];
        let uuids: Vec<String> = closes(&tasks, NOW).into_iter().map(|f| f.uuid).collect();
        assert_eq!(uuids, ["drop", "smart"]);
        // Freed by a drop, then done with no closing line of its own.
        let freed = "What this waited on was dropped as won't do: 1a2b3c4d Pick the parts";
        assert!(freed.starts_with(crate::agent::CAME_FREE));
        assert!(closes(&[closed("freed", freed, day)], NOW).is_empty());
        // Its heads-up is settled days later, in a line of its own.
        let later = |line: &str, settled: &str| {
            let mut t = closed("later", line, 5 * day);
            t.annotations.push(Annotation {
                entry: NOW - day,
                description: settled.into(),
            });
            closes(&[t], NOW).len()
        };
        assert_eq!(later("Shipped", "settled: nobody overturned obsolete"), 0);
        assert_eq!(later("superseded by the exporter", "Nate: kept Red"), 1);
    }

    #[test]
    fn house_rules() {
        let mut cfg = Config::default();
        cfg.lint.projects = vec!["storefront".into(), "plos".into()];
        let fine = task("fine", "Wire the victory screen");
        let mut long = task(
            "long",
            "Build surface compound, hive warrens, hub and ring, shattered ground.",
        );
        long.tags = vec![
            "me".into(),
            "decision".into(),
            "bug".into(),
            "urgent".into(),
        ];
        long.project = Some("plos.db".into());
        let mut bare = task("bare", "Loose end");
        bare.project = None;
        bare.priority = None;
        let mut odd = task("odd", "Elsewhere");
        odd.project = Some("plosive".into());
        let mut closed = task(
            "closed",
            "A finished task may be as long as it likes, nobody reads it again.",
        );
        closed.status = crate::task::Status::Completed;
        let found = check(&[fine, long, bare, odd, closed], &cfg);
        let rules: Vec<(&str, &str)> = found.iter().map(|f| (f.uuid.as_str(), f.rule)).collect();
        assert_eq!(
            rules,
            [
                ("long", "title-long"),
                ("long", "title-period"),
                ("long", "tag-unknown"),
                ("bare", "no-project"),
                ("bare", "no-priority"),
                ("odd", "project-unknown"),
            ]
        );
        assert!(found[2].message.contains("+urgent"));
        assert!(title("Short and plain", 50).is_empty());
    }

    #[test]
    fn a_new_task_is_held_to_the_same_rules() {
        use crate::act::NewTask;
        let mut cfg = Config::default();
        cfg.lint.projects = vec!["plos".into()];
        let good = NewTask {
            title: "Wire the  victory screen".into(),
            project: Some("plos.db".into()),
            priority: Some('M'),
            tags: vec!["bug".into(), "me".into(), "decision".into(), "alarm".into()],
            ..Default::default()
        };
        assert!(new_task(&good, &cfg).is_empty());
        let bad = NewTask {
            title: "Wire the victory screen.".into(),
            project: Some("plosive".into()),
            priority: None,
            tags: vec!["urgent".into()],
            ..Default::default()
        };
        let rules: Vec<&str> = new_task(&bad, &cfg).iter().map(|r| r.0).collect();
        assert_eq!(
            rules,
            [
                "title-period",
                "tag-unknown",
                "project-unknown",
                "no-priority"
            ]
        );
        let bare = NewTask {
            title: "Loose end".into(),
            priority: Some('L'),
            ..Default::default()
        };
        let rules: Vec<&str> = new_task(&bare, &cfg).iter().map(|r| r.0).collect();
        assert_eq!(rules, ["no-project"]);
    }

    #[test]
    fn a_change_is_judged_on_its_own_field() {
        use crate::act::Change;
        let mut cfg = Config::default();
        cfg.lint.projects = vec!["plos".into()];
        let rule = |c: Change| {
            change(&c, &cfg)
                .into_iter()
                .map(|r| r.0)
                .collect::<Vec<_>>()
        };
        assert!(rule(Change::Title("Wire the cart".into())).is_empty());
        assert_eq!(
            rule(Change::Title("Wire the cart.".into())),
            ["title-period"]
        );
        assert_eq!(rule(Change::AddTag("urgent".into())), ["tag-unknown"]);
        assert!(rule(Change::AddTag("bug".into())).is_empty());
        assert!(rule(Change::DropTag("urgent".into())).is_empty());
        assert_eq!(rule(Change::Project("etb".into())), ["project-unknown"]);
        assert_eq!(rule(Change::Project(String::new())), ["no-project"]);
        assert!(rule(Change::Project("plos.db".into())).is_empty());
        assert_eq!(rule(Change::Priority(' ')), ["no-priority"]);
        assert!(rule(Change::Priority('H')).is_empty());
    }
}
