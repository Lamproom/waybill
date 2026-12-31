//! `waybill`: the command line. Agents work the task list through it
//! (`next`, `visit`, `done`), people ask it questions (`lanes`, `lint`), and
//! waybar runs `waybill bar`.

mod bar;
mod serve;
mod watch;

use anyhow::{Context, bail};
use serde::Serialize;
use std::collections::HashMap;
use waybill_core::act::{self, Change, NewTask};
use waybill_core::agent::{self, Brief, Desk};
use waybill_core::clock::{self, Zone};
use waybill_core::config::Config;
use waybill_core::model::{Lane, Outcome, Snapshot};

const HELP: &str = "\
waybill: a board for Taskwarrior

Working a task (add --json to any of these, or to a Looking command, for JSON):
  waybill next [--project P] [--peek]   Clear abandoned starts, pick the most urgent
                                        ready task and start it under a claim
  waybill start ID [--take]             Start a named task under a claim
  waybill visit ID TEXT...              Log what happened and what is next
  waybill done ID [TEXT...]             Finish it; prints what that freed
  waybill drop ID --wont|--invalid|--dup-of ID [TEXT...]
                                        Close it without doing it, saying why;
                                        works on a task closed as done too
  waybill stop ID [WHY...]              Put it back, unfinished
  waybill show ID                       A task in full: note path, visits, ties
  waybill find [--project P] [--all] WORDS...
                                        Tasks whose title, ref, visits or note
                                        hold every word; --all adds closed ones

Changing the list:
  waybill add [--project P] [--priority H|M|L] [--tag T]... [--ref R]
              [--after ID]... [--note TEXT | --note-file F] [--force] -- TITLE
                                        Add a task; refuses what lint would flag
                                        unless --force
  waybill edit ID [--priority H|M|L] [--tag T]... [--untag T]... [--project P]
              [--title TEXT] [--ref R] [--force]
                                        Change a task; refuses what lint would flag
  waybill note ID [--set TEXT | --set-file F | --append TEXT]
                                        Print a note's path, or replace or add to it
  waybill ask [ID] [--project P] [--priority P] (--pick O [--why TEXT] | --open --why TEXT)
              --option O... [--context TEXT] [-- TITLE]
                                        File a decision for the user: the option you
                                        would take and why, or why it is theirs alone
  waybill ask ID --proceed --pick O [--why TEXT] --option O... -- QUESTION
                                        Note a fork you settled with your pick on
                                        the task you are working, for the user to
                                        look over; keep working
  waybill rule ID TEXT...               Record the user's ruling on a decision
  waybill keep ID                       Keep every heads-up waiting on a task
  waybill overturn ID OPTION...         Overturn a heads-up: file a task to redo
                                        the work with OPTION

Looking:
  waybill glance                        Each project's verdict: send an agent,
                                        your call, your hands, running, waiting
  waybill go PROJECT                    The line that sets a session to work
                                        through a project's ready lane
  waybill lanes                         Each lane's count and its first cards
  waybill queue                         Ranked 10-minute human queue (external feeds + picks)
  waybill lint [--strict]               Open tasks that break the house rules,
                                        and recent drops closed as done
  waybill snapshot                      Everything the board draws, as JSON
  waybill whoami                        Who a claim made here would name
  waybill doctor                        Check Taskwarrior, the config, waybar,
                                        the drawer and the launcher; exits 1
                                        when something is broken

The bar:
  waybill bar                           The waybar module (prints a line per change)
  waybill toggle [--center]             Open or close the Desk drawer; --center
                                        opens it mid-screen, for a key binding
  waybill show [--center]               Open the drawer (with an ID, show prints
                                        that task instead)
  waybill hide                          Close it

The phone:
  waybill serve [--listen ADDR]         Serve the list to the phone app (serve.* in
                                        the config sets the address and HTTPS)
  waybill pair [--url URL] [--new]      Show the link and QR code that pair a
                                        phone; --new unpairs the old one

ID is a task's uuid or its first 8 characters. A value may be written
--project=P. Text that starts with -- goes after a bare --: everything from
there on is words. --demo makes glance, go, lanes, snapshot, bar and serve
read a made-up list. The board itself is `waybill-board`.";

/// Flags that may be given more than once. Any other given twice is refused:
/// only one of its values could count.
const REPEATED: [&str; 4] = ["--tag", "--untag", "--option", "--after"];

/// How many words a command takes, for those that take no text. One more is
/// refused: `next beta` would otherwise start a task of any project.
const WORDS: &[(&str, usize)] = &[
    ("next", 0),
    ("start", 1),
    ("show", 1),
    ("keep", 1),
    ("go", 1),
    ("glance", 0),
    ("lanes", 0),
    ("queue", 0),
    ("lint", 0),
    ("snapshot", 0),
    ("whoami", 0),
    ("doctor", 0),
    ("bar", 0),
    ("toggle", 0),
    ("hide", 0),
    ("serve", 0),
    ("pair", 0),
];

/// What each command takes: flags with a value, then switches. Anything
/// else is refused before the list is touched, so a typo or a `--help`
/// never finishes a task.
const COMMANDS: &[(&str, &[&str], &[&str])] = &[
    ("next", &["--project"], &["--peek", "--json"]),
    ("start", &[], &["--take", "--json"]),
    ("visit", &[], &["--json"]),
    ("done", &[], &["--json"]),
    ("drop", &["--dup-of"], &["--wont", "--invalid", "--json"]),
    ("stop", &[], &["--json"]),
    ("show", &[], &["--center", "--json"]),
    ("find", &["--project"], &["--all", "--json"]),
    (
        "add",
        &[
            "--project",
            "--priority",
            "--tag",
            "--ref",
            "--after",
            "--note",
            "--note-file",
        ],
        &["--force", "--json"],
    ),
    (
        "edit",
        &[
            "--priority",
            "--tag",
            "--untag",
            "--project",
            "--title",
            "--ref",
        ],
        &["--force", "--json"],
    ),
    ("note", &["--set", "--set-file", "--append"], &["--json"]),
    (
        "ask",
        &[
            "--project",
            "--priority",
            "--tag",
            "--pick",
            "--why",
            "--option",
            "--context",
        ],
        &["--open", "--proceed", "--force", "--json"],
    ),
    ("rule", &[], &["--json"]),
    ("keep", &[], &["--json"]),
    ("overturn", &[], &["--json"]),
    ("glance", &[], &["--demo", "--json"]),
    ("go", &[], &["--demo", "--json"]),
    ("lanes", &[], &["--demo", "--json"]),
    ("queue", &[], &["--demo", "--json"]),
    ("lint", &[], &["--strict", "--json"]),
    ("snapshot", &[], &["--demo", "--json"]),
    ("whoami", &[], &["--json"]),
    ("doctor", &[], &["--json"]),
    ("bar", &[], &["--demo"]),
    ("toggle", &[], &["--center"]),
    ("hide", &[], &[]),
    ("serve", &["--listen"], &["--demo"]),
    ("pair", &["--url"], &["--new"]),
];

struct Args {
    values: HashMap<String, Vec<String>>,
    switches: Vec<String>,
    words: Vec<String>,
    /// How many of the words came before a bare `--`.
    before: usize,
    /// `--help` or `-h` was among the flags.
    help: bool,
}

impl Args {
    fn parse(command: &str, raw: &[String]) -> anyhow::Result<Args> {
        let Some((_, valued, switches)) = COMMANDS.iter().find(|c| c.0 == command) else {
            bail!("unknown command {command:?}; try waybill --help");
        };
        let mut a = Args {
            values: HashMap::new(),
            switches: vec![],
            words: vec![],
            before: 0,
            help: false,
        };
        let mut it = raw.iter();
        let mut ended = false;
        while let Some(arg) = it.next() {
            if arg == "--" {
                a.before = a.words.len();
                ended = true;
                a.words.extend(it.cloned());
                break;
            }
            let (name, given) = match arg.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n, Some(v)),
                _ => (arg.as_str(), None),
            };
            if arg == "-h" || arg == "--help" {
                a.help = true;
            } else if valued.contains(&name) {
                let v = match given {
                    Some(v) => v.to_string(),
                    None => it
                        .next()
                        .filter(|v| !v.starts_with("--"))
                        .cloned()
                        .with_context(|| {
                            format!("{name} needs a value ({name}=... for one that starts with --)")
                        })?,
                };
                let values = a.values.entry(name.to_string()).or_default();
                if !values.is_empty() && !REPEATED.contains(&name) {
                    bail!("{name} is given twice; nothing was changed");
                }
                values.push(v);
            } else if switches.contains(&name) && given.is_none() {
                a.switches.push(name.to_string());
            } else if arg.starts_with("--") {
                bail!(
                    "waybill {command} does not take {name}; nothing was changed. Text that \
                     starts with -- goes after a bare --"
                );
            } else {
                a.words.push(arg.clone());
            }
        }
        if !ended {
            a.before = a.words.len();
        }
        if let Some((_, most)) = WORDS.iter().find(|w| w.0 == command)
            && let Some(extra) = a.words.get(*most).filter(|_| !a.help)
        {
            let hint = match command {
                "next" => format!(" (did you mean --project {extra}?)"),
                _ => String::new(),
            };
            bail!("waybill {command} does not take {extra:?}{hint}; nothing was changed");
        }
        Ok(a)
    }

    fn has(&self, switch: &str) -> bool {
        self.switches.iter().any(|s| s == switch)
    }

    fn one(&self, flag: &str) -> Option<&str> {
        self.values
            .get(flag)
            .and_then(|v| v.last())
            .map(String::as_str)
    }

    fn all(&self, flag: &str) -> Vec<String> {
        self.values.get(flag).cloned().unwrap_or_default()
    }

    /// The first word (the task) and the rest joined as text.
    fn id_and_text(&self, what: &str) -> anyhow::Result<(&str, String)> {
        let id = self
            .words
            .first()
            .with_context(|| format!("{what} needs a task: its uuid or first 8 characters"))?;
        Ok((id, self.words[1..].join(" ")))
    }
}

fn print<T: Serialize>(json: bool, value: &T, human: impl FnOnce()) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        human();
    }
    Ok(())
}

fn show_brief(b: &Brief) {
    println!("{}", b.title);
    println!("  uuid      {}", b.uuid);
    let mut line = format!(
        "  project   {}",
        if b.project.is_empty() {
            "(none)"
        } else {
            &b.project
        }
    );
    if !b.priority.is_empty() {
        line.push_str(&format!("   priority {}", b.priority));
    }
    if let Some(r) = &b.reference {
        line.push_str(&format!("   ref {r}"));
    }
    println!("{line}");
    let mut tags = b.tags.clone();
    if b.decision {
        tags.push("decision".into());
    }
    if b.yours {
        tags.push("needs the user".into());
    }
    if !tags.is_empty() {
        println!("  tags      {}", tags.join(", "));
    }
    if let Some(o) = b.outcome {
        let of = match &b.dup_of {
            Some(d) => format!(" of {} {}", &d.uuid[..8.min(d.uuid.len())], d.title),
            None => String::new(),
        };
        println!("  closed    {} {}{of}", o.glyph(), o.name().to_lowercase());
    }
    if let Some(note) = &b.note {
        println!(
            "  note      {note}{}",
            if b.has_note {
                " (read it first)"
            } else {
                " (not written yet)"
            }
        );
    }
    if let Some(h) = &b.hold {
        let who = if h.who.is_empty() {
            "nobody on record"
        } else {
            &h.who
        };
        println!("  held by   {who}");
    }
    for (label, list) in [("frees", &b.frees), ("waits on", &b.waits_on)] {
        for (i, n) in list.iter().enumerate() {
            println!(
                "  {:<9} {} {}",
                if i == 0 { label } else { "" },
                &n.uuid[..8],
                n.title
            );
        }
    }
    for v in b.visits.iter().rev().take(5).rev() {
        println!("  visit     {}", v.text);
    }
    if !b.decision && b.outcome.is_none() {
        println!("  asking    {}", b.asking);
    }
}

/// What one roster row says after its verdict and project.
fn glance_line(s: &Snapshot, g: &waybill_core::model::ProjectGlance) -> String {
    let lead = g
        .lead
        .as_deref()
        .and_then(|u| s.card(u))
        .map(|c| format!("  {} {}", c.short(), c.title))
        .unwrap_or_default();
    format!("{}{lead}", waybill_core::plan::counts(g))
}

fn snapshot(demo: bool) -> Snapshot {
    let now = clock::now();
    if demo {
        return waybill_core::demo::snapshot(now, Zone::Local);
    }
    let desk = desk();
    waybill_core::load::snapshot(&desk.cfg, desk.notes.as_deref(), now, Zone::Local)
}

fn desk() -> Desk {
    // One that did not load is refused by whatever reads or writes next.
    let (cfg, _) = Config::load();
    Desk::open(cfg)
}

fn priority(a: &Args) -> anyhow::Result<Option<char>> {
    match a.one("--priority") {
        None => Ok(None),
        Some(p @ ("H" | "M" | "L")) => Ok(p.chars().next()),
        Some(p) => bail!("--priority is H, M or L, not {p:?}"),
    }
}

fn run() -> anyhow::Result<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = raw.first().cloned() else {
        println!("{HELP}");
        return Ok(());
    };
    match command.as_str() {
        "--version" | "-V" => {
            println!("waybill {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "--help" | "-h" | "help" => {
            println!("{HELP}");
            return Ok(());
        }
        _ => {}
    }
    let a = Args::parse(&command, &raw[1..])?;
    if a.help {
        println!("{HELP}");
        return Ok(());
    }
    let (json, demo, now) = (a.has("--json"), a.has("--demo"), clock::now());
    match command.as_str() {
        "next" => {
            let n = agent::next(&desk(), a.one("--project"), a.has("--peek"), now)?;
            print(json, &n, || {
                for c in &n.cleared {
                    println!(
                        "{} an abandoned start: {} {} ({})",
                        if a.has("--peek") {
                            "Would stop"
                        } else {
                            "Stopped"
                        },
                        &c.uuid[..8],
                        c.title,
                        c.why
                    );
                    println!("  Check its repo for leftover work before resuming it.");
                }
                for s in &n.settled {
                    println!(
                        "Settled heads-ups nobody overturned: {} {}",
                        &s.uuid[..8],
                        s.title
                    );
                }
                for l in &n.long_running {
                    println!(
                        "Started over 12 hours ago, left alone: {} {}",
                        &l.uuid[..8],
                        l.title
                    );
                }
                match &n.task {
                    Some(b) => {
                        println!(
                            "{}",
                            if n.started {
                                "Started:"
                            } else {
                                "Next up (not started):"
                            }
                        );
                        show_brief(b);
                        println!("{} more ready", n.ready);
                    }
                    None => println!("Nothing is ready."),
                }
            })
        }
        "start" => {
            let (id, _) = a.id_and_text("start")?;
            let b = agent::start(&desk(), id, a.has("--take"), now)?;
            print(json, &b, || {
                println!("Started:");
                show_brief(&b);
            })
        }
        // As the sibling apps' `show`: the drawer.
        "show" if a.words.is_empty() && !json => bar::drawer(bar::Ask::Show, a.has("--center")),
        "show" if a.has("--center") => bail!("--center places the drawer; a task has no place"),
        "show" => {
            let (id, _) = a.id_and_text("show")?;
            let desk = desk();
            let snap = desk.snapshot_light(now)?;
            let b = desk.brief(&snap, agent::resolve(&snap, id)?);
            print(json, &b, || show_brief(&b))
        }
        "find" => {
            let desk = desk();
            if a.words.is_empty() {
                bail!("find needs some words to look for");
            }
            let found = agent::find(&desk, &a.words, a.one("--project"), a.has("--all"), now)?;
            print(json, &found, || {
                if found.is_empty() {
                    println!("Nothing matches");
                }
                for f in &found {
                    let lane = match (f.outcome, f.lane) {
                        (Some(Outcome::Done), _) => "done".to_string(),
                        (Some(o), _) => format!("{} {}", o.glyph(), o.id()),
                        (None, Some(l)) => format!("{l:?}").to_lowercase(),
                        _ => "open".to_string(),
                    };
                    println!(
                        "{} {:<14} {:<7} {}",
                        &f.uuid[..8.min(f.uuid.len())],
                        f.project,
                        lane,
                        f.title
                    );
                    println!("         in {}", f.matched.join(", "));
                }
            })
        }
        "visit" => {
            let (id, text) = a.id_and_text("visit")?;
            let n = agent::visit(&desk(), id, &text, now)?;
            print(json, &n, || {
                println!("Logged on {} {}", &n.uuid[..8], n.title)
            })
        }
        "stop" => {
            let (id, why) = a.id_and_text("stop")?;
            let n = agent::stop(&desk(), id, Some(&why), now)?;
            print(json, &n, || {
                println!("Stopped {} {}", &n.uuid[..8], n.title)
            })
        }
        "done" => {
            let (id, text) = a.id_and_text("done")?;
            let c = agent::done(&desk(), id, Some(&text), now)?;
            print(json, &c, || {
                println!("Finished {} {}", &c.task.uuid[..8], c.task.title);
                for f in &c.freed {
                    println!("  freed {} {}", &f.uuid[..8], f.title);
                }
            })
        }
        "drop" => {
            let (id, text) = a.id_and_text("drop")?;
            let of = a.one("--dup-of");
            let reasons = [
                (a.has("--wont"), Outcome::Wont),
                (a.has("--invalid"), Outcome::Invalid),
                (of.is_some(), Outcome::Duplicate),
            ];
            let outcome = match reasons.iter().filter(|(on, _)| *on).collect::<Vec<_>>()[..] {
                [(_, o)] => *o,
                [] => bail!("say why: --wont, --invalid or --dup-of ID"),
                _ => bail!("one reason: --wont, --invalid or --dup-of ID"),
            };
            let d = agent::drop(&desk(), id, outcome, of, Some(&text), now)?;
            print(json, &d, || {
                let was = match d.was {
                    Some(w) => format!(" (was {})", w.name().to_lowercase()),
                    None => String::new(),
                };
                println!(
                    "{} {:<10} {} {}{was}",
                    outcome.glyph(),
                    outcome.name(),
                    &d.task.uuid[..8],
                    d.task.title
                );
                if let Some(o) = &d.dup_of {
                    println!("  of {} {}", &o.uuid[..8], o.title);
                }
                for f in &d.freed {
                    println!(
                        "  freed {} {} (a visit says what was dropped)",
                        &f.uuid[..8],
                        f.title
                    );
                }
            })
        }
        "keep" => {
            let id = a.words.first().context("which task? waybill keep ID")?;
            let n = agent::keep(&desk(), id, now)?;
            print(json, &n, || {
                println!("Kept the picks on {} {}", &n.uuid[..8], n.title)
            })
        }
        "overturn" => {
            let (id, option) = a.id_and_text("overturn")?;
            let o = agent::overturn(&desk(), id, &option, now)?;
            print(json, &o, || {
                println!("Overturned {}: {} instead of {}", o.question, o.now, o.was);
                println!(
                    "  filed     {} {}",
                    &o.follow_up.uuid[..8],
                    o.follow_up.title
                );
            })
        }
        "rule" => {
            let (id, text) = a.id_and_text("rule")?;
            let n = agent::rule(&desk(), id, &text, now)?;
            print(json, &n, || {
                println!("Ruled on {} {}", &n.uuid[..8], n.title)
            })
        }
        "edit" => {
            let (id, rest) = a.id_and_text("edit")?;
            if !rest.is_empty() {
                bail!("edit takes flags, not words: did you mean --title?");
            }
            let mut changes = Vec::new();
            if let Some(p) = priority(&a)? {
                changes.push(Change::Priority(p));
            }
            changes.extend(a.all("--tag").into_iter().map(Change::AddTag));
            changes.extend(a.all("--untag").into_iter().map(Change::DropTag));
            if let Some(p) = a.one("--project") {
                changes.push(Change::Project(p.to_string()));
            }
            if let Some(t) = a.one("--title") {
                changes.push(Change::Title(t.to_string()));
            }
            if let Some(r) = a.one("--ref") {
                changes.push(Change::Ref(r.to_string()));
            }
            let e = agent::edit(&desk(), id, &changes, a.has("--force"), now)?;
            print(json, &e, || {
                println!("Edited {} {}", &e.task.uuid[..8], e.task.title);
                println!("  {}", e.changes.join(", "));
            })
        }
        "note" => {
            let (id, rest) = a.id_and_text("note")?;
            if !rest.is_empty() {
                bail!("note takes --set, --set-file or --append, not words");
            }
            let file = match a.one("--set-file") {
                Some(f) => Some(
                    std::fs::read_to_string(f).with_context(|| format!("could not read {f}"))?,
                ),
                None => None,
            };
            let edit = match (a.one("--set"), file.as_deref(), a.one("--append")) {
                (None, None, None) => agent::NoteEdit::Look,
                (Some(t), None, None) | (None, Some(t), None) => agent::NoteEdit::Set(t),
                (None, None, Some(t)) => agent::NoteEdit::Append(t),
                _ => bail!("give one of --set, --set-file or --append"),
            };
            let n = agent::note(&desk(), id, edit, now)?;
            print(json, &n, || {
                match n.changed {
                    Some(how) => println!("Note {how} on {} {}", &n.task.uuid[..8], n.task.title),
                    None => println!("{}", n.task.title),
                }
                println!(
                    "  note  {}{}",
                    n.path,
                    if n.exists { "" } else { " (not written yet)" }
                );
            })
        }
        "add" => {
            let desk = desk();
            let title = a.words.join(" ");
            let after_ids = a.all("--after");
            let after = if after_ids.is_empty() {
                Vec::new()
            } else {
                let snap = desk.snapshot_light(now)?;
                after_ids
                    .iter()
                    .map(|id| agent::resolve(&snap, id).map(|c| c.uuid.clone()))
                    .collect::<anyhow::Result<Vec<_>>>()?
            };
            let new = NewTask {
                title: title.clone(),
                project: a.one("--project").map(String::from),
                priority: priority(&a)?.or(Some('M')),
                tags: a.all("--tag"),
                reference: a.one("--ref").map(String::from),
                after,
            };
            house_rules(&new, &desk.cfg, a.has("--force"))?;
            if let Some(p) = &new.project {
                act::project_word(p)?;
            }
            // Read before the task is added: a note that is not there must
            // not leave a task behind.
            let note = match (a.one("--note"), a.one("--note-file")) {
                (Some(_), Some(_)) => bail!("give one of --note and --note-file"),
                (Some(text), _) => Some(text.to_string()),
                (None, Some(file)) => Some(
                    std::fs::read_to_string(file)
                        .with_context(|| format!("could not read {file}"))?,
                ),
                _ => None,
            };
            let uuid = act::add(&desk.cfg, &new)?;
            if let (Some(text), Some(dir)) = (&note, &desk.notes) {
                act::write_note(dir, &uuid, &agent::headed(&title, text))?;
            }
            let path = desk
                .notes
                .as_ref()
                .map(|d| act::note_path(d, &uuid).to_string_lossy().into_owned());
            print(
                json,
                &serde_json::json!({ "uuid": uuid, "title": title.trim(), "note": path }),
                || {
                    println!("Added {uuid}");
                    if let Some(p) = &path {
                        println!(
                            "  note  {p}{}",
                            if note.is_some() {
                                ""
                            } else {
                                " (not written yet)"
                            }
                        );
                    }
                },
            )
        }
        "ask" => {
            let desk = desk();
            let mut ask = agent::Ask {
                options: a.all("--option"),
                pick: a.one("--pick").map(String::from),
                why: a.one("--why").map(String::from),
                open: a.has("--open"),
                context: a.one("--context").map(String::from),
            };
            ask.choices()?;
            if a.has("--proceed") {
                let Some(id) = a.words.first() else {
                    bail!(
                        "a heads-up goes on the task you are working: waybill ask ID --proceed ..."
                    );
                };
                let question = a.words[1..].join(" ");
                let asked = agent::heads_up(&desk, id, &question, &ask, now)?;
                return print(json, &asked, || {
                    println!("Went ahead on {}: {}", &asked.uuid[..8], question.trim());
                    println!("  with      {}", asked.pick.as_deref().unwrap_or(""));
                    println!("  {} can keep it or overturn it from the Desk.", desk.you());
                });
            }
            // A task already on the list, with the question after it, or a
            // new decision's title.
            let hex =
                |w: &str| w.len() >= 6 && w.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
            let existing = if a.before >= 1 && a.words.first().is_some_and(|w| hex(w)) {
                let w = a.words[0].as_str();
                // An id alone before the `--` is one, found or not: a typo
                // in it must not file a new decision.
                if a.before == 1 {
                    Some(w)
                } else {
                    let snap = desk.snapshot_light(now)?;
                    agent::resolve(&snap, w).ok().map(|_| w)
                }
            } else {
                None
            };
            let asked = match existing {
                Some(id) => {
                    let question = a.words[1..].join(" ");
                    ask.context = [Some(question), ask.context.take()]
                        .into_iter()
                        .flatten()
                        .filter(|t| !t.trim().is_empty())
                        .reduce(|q, c| format!("{q}\n\n{c}"));
                    agent::ask_about(&desk, id, &ask, now)?
                }
                _ => {
                    let title = a.words.join(" ");
                    if title.trim().is_empty() {
                        bail!("give the decision a title after --, or name an existing task");
                    }
                    let new = NewTask {
                        title,
                        project: a.one("--project").map(String::from),
                        priority: priority(&a)?.or(Some('M')),
                        tags: a.all("--tag"),
                        ..Default::default()
                    };
                    house_rules(&new, &desk.cfg, a.has("--force"))?;
                    agent::ask_new(&desk, new, &ask)?
                }
            };
            print(json, &asked, || {
                println!("Asked {}: {}", desk.you(), asked.title);
                println!("  uuid  {}", asked.uuid);
                for o in &asked.options {
                    let mark = if asked.pick.as_deref() == Some(o) {
                        "  (pick)"
                    } else {
                        ""
                    };
                    println!("  - {o}{mark}");
                }
            })
        }
        "lint" => {
            let desk = desk();
            let tasks = waybill_core::load::export_lint(&desk.cfg)?;
            let mut found = waybill_core::lint::check(&tasks, &desk.cfg);
            found.extend(waybill_core::lint::closes(&tasks, now));
            if let Some(dir) = &desk.notes {
                found.extend(waybill_core::lint::asks(&tasks, &desk.cfg, |u| {
                    act::read_note(dir, u)
                }));
            }
            print(json, &found, || {
                for f in &found {
                    println!(
                        "{} {:<16} {}",
                        &f.uuid[..8.min(f.uuid.len())],
                        f.rule,
                        f.title
                    );
                    println!("         {}", f.message);
                }
                println!(
                    "{} finding{}",
                    found.len(),
                    if found.len() == 1 { "" } else { "s" }
                );
            })?;
            if a.has("--strict") && !found.is_empty() {
                std::process::exit(1);
            }
            Ok(())
        }
        "snapshot" => {
            let s = snapshot(demo);
            println!("{}", serde_json::to_string(&s)?);
            match s.error {
                Some(e) => bail!(e),
                None => Ok(()),
            }
        }
        "glance" => {
            let s = snapshot(demo);
            if let Some(e) = &s.error {
                bail!(e.clone());
            }
            let r = waybill_core::plan::roster(&s);
            print(json, &r, || {
                println!("{}", r.tally());
                for g in r.rows.iter().chain(&r.waiting) {
                    println!(
                        "  {:<11} {:<14} {}",
                        g.verdict.name(),
                        waybill_core::plan::project_name(&g.project),
                        glance_line(&s, g)
                    );
                }
            })
        }
        "go" => {
            let Some(project) = a.words.first() else {
                bail!("which project? waybill go PROJECT");
            };
            let s = snapshot(demo);
            if let Some(e) = &s.error {
                eprintln!("waybill: {e}");
            }
            let trusted = waybill_core::model::glance(&s)
                .iter()
                .any(|g| g.project == *project && g.trusted);
            let line = agent::go_line(project, trusted);
            print(
                json,
                &serde_json::json!({ "project": project, "trusted": trusted, "line": line }),
                || println!("{line}"),
            )
        }
        "lanes" => {
            let s = snapshot(demo);
            if let Some(e) = &s.error {
                bail!(e.clone());
            }
            let lanes = [
                (Lane::Ready, "Ready for agents"),
                (Lane::Doing, "Doing"),
                (Lane::Yours, "Needs you"),
                (Lane::Held, "Held"),
                (Lane::Parked, "Parked"),
                (Lane::Done, "Done today"),
            ];
            if json {
                let all: Vec<serde_json::Value> = lanes
                    .iter()
                    .map(|(lane, name)| {
                        serde_json::json!({ "lane": lane, "name": name, "cards": s.lane(*lane) })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&all)?);
                return Ok(());
            }
            for (lane, name) in lanes {
                let cards = s.lane(lane);
                println!("{name}: {}", cards.len());
                for c in cards.iter().take(5) {
                    let frees = match c.frees.len() {
                        0 => String::new(),
                        n => format!("  frees {n}"),
                    };
                    let mark = match c.outcome {
                        Some(o) if o.dropped() => {
                            format!("  {} {}", o.glyph(), o.name().to_lowercase())
                        }
                        _ => String::new(),
                    };
                    println!("  {} {:<12} {}{frees}{mark}", c.short(), c.project, c.title);
                }
            }
            Ok(())
        }
        "queue" => {
            let mut s = snapshot(demo);
            if demo && s.queue.is_empty() {
                s.queue = waybill_core::feeds::demo_items(s.now);
            }
            if let Some(e) = &s.error {
                bail!(e.clone());
            }
            let plan = waybill_core::plan::now(&s);
            let out = serde_json::json!({
                "external": plan.queue,
                "quick_picks": plan.quick,
                "open_calls": plan.open_calls,
                "hero": plan.hero,
            });
            print(json, &out, || {
                if plan.queue.is_empty() && plan.quick.is_empty() && plan.open_calls.is_empty() {
                    println!("10-minute queue is clear.");
                    return;
                }
                if !plan.queue.is_empty() {
                    println!("External queue ({}, read-only):", plan.queue.len());
                    for item in &plan.queue {
                        let flag = if item.urgent { "!" } else { " " };
                        println!(
                            "  {flag} [{:<10}] ~{}m  unblocks {:<2}  {}",
                            item.source_label, item.est_mins, item.unblocks, item.title
                        );
                        if !item.detail.is_empty() {
                            println!("                 {}", item.detail);
                        }
                    }
                }
                if !plan.quick.is_empty() {
                    println!("Taskwarrior quick clicks ({}):", plan.quick.len());
                    for q in &plan.quick {
                        match q {
                            waybill_core::plan::QuickItem::Pick { uuid, option } => {
                                let title = s.card(uuid).map(|c| c.title.as_str()).unwrap_or(uuid);
                                println!("    [pick      ] {} -> {option}", title);
                            }
                            waybill_core::plan::QuickItem::HeadsUp { uuid } => {
                                let title = s.card(uuid).map(|c| c.title.as_str()).unwrap_or(uuid);
                                println!("    [heads-up  ] {title}");
                            }
                        }
                    }
                }
                if !plan.open_calls.is_empty() {
                    println!("Open decisions ({}):", plan.open_calls.len());
                    for uuid in &plan.open_calls {
                        let title = s.card(uuid).map(|c| c.title.as_str()).unwrap_or(uuid);
                        println!("    [decision  ] {title}");
                    }
                }
            })
        }
        "whoami" => {
            let found = waybill_core::claim::holder();
            let cwd = std::env::current_dir().unwrap_or_default();
            let branch = waybill_core::claim::branch(&cwd);
            print(
                json,
                &serde_json::json!({
                    "pid": found.as_ref().map(|f| f.0),
                    "command": found.as_ref().map(|f| &f.2),
                    "folder": cwd,
                    "branch": branch,
                }),
                || {
                    match &found {
                        Some((pid, _, comm)) => println!("{comm} (pid {pid}) in {}", cwd.display()),
                        None => {
                            println!("a shell with no session above it, in {}", cwd.display())
                        }
                    }
                    if let Some(b) = &branch {
                        println!("branch {b}");
                    }
                },
            )
        }
        "doctor" => {
            let checks = doctor();
            print(json, &checks, || {
                for c in &checks {
                    println!("{}", c.line());
                }
            })?;
            if waybill_core::doctor::failed(&checks) {
                std::process::exit(1);
            }
            Ok(())
        }
        "bar" => bar::run(demo),
        "serve" => serve::run(demo, a.one("--listen")),
        "pair" => serve::pair(a.has("--new"), a.one("--url")),
        "toggle" => bar::drawer(bar::Ask::Toggle, a.has("--center")),
        "hide" => bar::drawer(bar::Ask::Hide, false),
        other => bail!("unknown command {other:?}; try waybill --help"),
    }
}

/// Everything `waybill doctor` checks, in the order it prints them.
fn doctor() -> Vec<waybill_core::doctor::Check> {
    use waybill_core::doctor;
    let (cfg, config) = doctor::config();
    let mut checks = vec![config];
    checks.extend(doctor::taskwarrior(&cfg));
    #[cfg(target_os = "linux")]
    checks.extend(desktop());
    #[cfg(not(target_os = "linux"))]
    checks.push(doctor::not_here(match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        other => other,
    }));
    checks.push(serve::check(&cfg));
    checks
}

/// The Linux desktop's pieces: the waybar module, the compositor, the
/// board, its libraries and its launcher entry.
#[cfg(target_os = "linux")]
fn desktop() -> Vec<waybill_core::doctor::Check> {
    use waybill_core::doctor::{self, Check};
    let mut checks = doctor::bar();
    checks.push(match bar_anchor::compositor() {
        Some(wm) => Check::ok(
            "compositor",
            format!("{wm}: the drawer opens at the clicked icon and the board comes forward"),
        ),
        None => Check::info(
            "compositor",
            "not Hyprland, roadbed, niri or sway; the drawer opens centered",
        ),
    });
    let board = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("waybill-board")))
        .filter(|p| p.exists());
    checks.push(match board {
        Some(p) => Check::ok("board", waybill_core::paths::tilde(&p)),
        None => Check::info(
            "board",
            "waybill-board is not next to waybill; it must be on PATH",
        ),
    });
    checks.extend(doctor::libraries());
    checks.push(doctor::desktop_entry(launcher_path().as_deref()));
    checks
}

/// The `PATH` desktop launchers run programs with: the systemd user
/// manager's, which a login shell's additions (`~/.local/bin`) often miss.
#[cfg(target_os = "linux")]
fn launcher_path() -> Option<String> {
    let out = std::process::Command::new("systemctl")
        .args(["--user", "show-environment"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("PATH=").map(String::from))
}

/// Refuses a task that breaks the house rules `waybill lint` checks, so a
/// bad card never reaches the list. `--force` files it anyway.
fn house_rules(
    new: &NewTask,
    cfg: &waybill_core::config::Config,
    force: bool,
) -> anyhow::Result<()> {
    let problems = waybill_core::lint::new_task(new, cfg);
    if problems.is_empty() || force {
        return Ok(());
    }
    let all: Vec<String> = problems.into_iter().map(|p| p.1).collect();
    bail!("{}; pass --force to add it anyway", all.join("; "))
}

fn main() {
    // `waybill lanes | head` should end quietly, not with a panic.
    // Leave SIGPIPE alone for `waybill serve`, which ignores it.
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() != Some("serve") {
        // SAFETY: restoring a signal's default action before any thread starts.
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        }
    }
    if let Err(e) = run() {
        eprintln!("waybill: {e:#}");
        std::process::exit(1);
    }
}
