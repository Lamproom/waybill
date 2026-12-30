//! The pick-up protocol, as functions: find the next task, start it under a
//! claim, log visits, finish it and say what that freed. The command line is
//! a thin layer over these, and the board uses the same ones, so an agent
//! and a click do exactly the same thing to the list.

use crate::act::{self, Change, NewTask};
use crate::claim::{self, Hold, HoldState};
use crate::clock::{HOUR, Zone, civil_from_days};
use crate::config::Config;
use crate::model::{Card, Lane, Outcome, Snapshot, Visit};
use crate::task::Task;
use anyhow::{Context, bail};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// A config and where its notes live.
pub struct Desk {
    pub cfg: Config,
    pub notes: Option<PathBuf>,
    pub zone: Zone,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Named {
    pub uuid: String,
    pub title: String,
    pub project: String,
}

impl From<&Card> for Named {
    fn from(c: &Card) -> Named {
        Named {
            uuid: c.uuid.clone(),
            title: c.title.clone(),
            project: c.project.clone(),
        }
    }
}

/// Everything a session needs to begin work on a task.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Brief {
    pub uuid: String,
    pub title: String,
    pub project: String,
    pub priority: String,
    pub tags: Vec<String>,
    pub yours: bool,
    pub decision: bool,
    pub lane: Lane,
    /// How it closed, once it has.
    pub outcome: Option<Outcome>,
    /// The card a duplicate gave way to.
    pub dup_of: Option<Named>,
    /// The inline marker in code or docs that points at this task.
    pub reference: Option<String>,
    /// The note's path. Read it before touching code.
    pub note: Option<String>,
    pub has_note: bool,
    pub visits: Vec<Visit>,
    pub frees: Vec<Named>,
    pub waits_on: Vec<Named>,
    pub hold: Option<Hold>,
    /// The house rule for a fork that is the user's, repeated at every
    /// pick-up so the session meets it when it matters.
    pub asking: &'static str,
}

/// What a brief says about asking the user.
pub const ASKING: &str = "When the work forks on a choice that is the user's and the fork is \
    cheap to undo, take your pick and keep working: `waybill ask ID --proceed --pick \"<your \
    pick>\" --why \"...\" --option ... -- \"<the question>\"` notes it on this task for them to \
    look over. Otherwise file it with `waybill ask --pick \"<your pick>\" --why \"...\" --option \
    ...` and move on to other ready work. Leave out --pick only for a choice that needs their \
    judgment: `--open --why \"...\"`. Don't stop to ask in the chat.";

/// A start that `next` found abandoned and stopped.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Left {
    pub uuid: String,
    pub title: String,
    pub project: String,
    /// Who held it, when a claim said.
    pub was: String,
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Next {
    /// The task to work, or nothing when no task is ready.
    pub task: Option<Brief>,
    pub started: bool,
    /// Abandoned starts that were stopped. Check each one's repo for
    /// leftover work before resuming it.
    pub cleared: Vec<Left>,
    /// Started more than twelve hours ago with a session that may still own
    /// them. Tell the user; do not stop them.
    pub long_running: Vec<Named>,
    /// How many other tasks are ready.
    pub ready: usize,
    /// Tasks whose heads-ups waited `SETTLE_DAYS` with nobody overturning
    /// them, now settled as kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settled: Vec<Named>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Closed {
    pub task: Named,
    /// Tasks that waited only on this one and can start now.
    pub freed: Vec<Named>,
}

/// A task closed without being done.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Dropped {
    pub task: Named,
    pub outcome: Outcome,
    /// The task a duplicate gives way to.
    pub dup_of: Option<Named>,
    /// How it had closed before, when this reclassifies a closed task.
    pub was: Option<Outcome>,
    /// Tasks that waited only on this one. Each gets a visit saying what
    /// was dropped, so nobody builds on a plan that changed.
    pub freed: Vec<Named>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Asked {
    pub uuid: String,
    pub title: String,
    pub options: Vec<String>,
    /// The option the asking agent would take.
    pub pick: Option<String>,
}

/// What an agent asks the user: the choices, and either the one it would
/// take and why, or why it leaves the question open.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ask {
    pub options: Vec<String>,
    /// The option the agent would take. It goes first, whether or not it
    /// is also among `options`.
    pub pick: Option<String>,
    /// Why the pick, or why there is none.
    pub why: Option<String>,
    /// No pick: the choice needs the user's judgment.
    pub open: bool,
    /// What hangs on it, in a sentence or two.
    pub context: Option<String>,
}

impl Ask {
    /// The choices in the order the note lists them, the pick first.
    /// Refuses an ask that neither picks nor says why it can't.
    pub fn choices(&self) -> anyhow::Result<Vec<String>> {
        // Each option is one bullet of the note.
        // One typed with the mark on it is not marked twice.
        let clean = |o: &str| {
            let o = act::one_line(o);
            match o.strip_suffix(crate::note::PICK_MARK) {
                Some(plain) => plain.trim_end().to_string(),
                None => o,
            }
        };
        let why = self.why.as_deref().is_some_and(|w| !w.trim().is_empty());
        let mut out: Vec<String> = Vec::new();
        match (&self.pick, self.open) {
            (Some(_), true) => bail!("an ask either has a --pick or is --open, not both"),
            (Some(p), false) => out.push(clean(p)),
            (None, true) if !why => {
                bail!("an open question says why it has no pick: --open --why \"...\"")
            }
            (None, true) => {}
            (None, false) => bail!(
                "say which option you would take with --pick, or leave it to the user with \
                 --open --why \"...\""
            ),
        }
        for o in &self.options {
            let o = clean(o);
            if !o.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(&o)) {
                out.push(o);
            }
        }
        if out.len() < 2 {
            bail!("a decision needs at least two choices, the pick among them");
        }
        Ok(out)
    }

    /// The pick as the note writes it, or `None` on an open question.
    fn picked(&self) -> anyhow::Result<Option<String>> {
        Ok(match self.pick {
            Some(_) => self.choices()?.into_iter().next(),
            None => None,
        })
    }

    /// The note's `## Options` section.
    fn section(&self) -> anyhow::Result<String> {
        let mut out = String::from("## Options\n\n");
        for (i, o) in self.choices()?.iter().enumerate() {
            let mark = if i == 0 && self.pick.is_some() {
                format!(" {}", crate::note::PICK_MARK)
            } else {
                String::new()
            };
            out.push_str(&format!("- {o}{mark}\n"));
        }
        if let Some(why) = self
            .why
            .as_deref()
            .map(act::one_line)
            .filter(|w| !w.is_empty())
        {
            let word = if self.open { "Open" } else { "Why" };
            out.push_str(&format!("\n{word}: {why}\n"));
        }
        Ok(out)
    }
}

/// A card that can still be worked; a closed one is an error.
pub fn open_card<'a>(snap: &'a Snapshot, id: &str) -> anyhow::Result<&'a Card> {
    let card = resolve(snap, id)?;
    match card.outcome {
        Some(o) => bail!(
            "{:?} is already closed as {}",
            card.title,
            o.name().to_lowercase()
        ),
        None if card.ended.is_some() => bail!("{:?} is already closed", card.title),
        None => Ok(card),
    }
}

/// How the line begins that a drop leaves on each task it frees.
pub const CAME_FREE: &str = "What this waited on was dropped as";

impl Desk {
    /// Takes the list's write lock, for a change that reads and then writes.
    pub fn lock(&self) -> anyhow::Result<act::Guard> {
        act::lock(&self.cfg)
    }

    pub fn open(cfg: Config) -> Desk {
        let notes = crate::load::notes_dir(&cfg);
        Desk {
            cfg,
            notes,
            zone: Zone::Local,
        }
    }

    /// The folder of notes, or why there is none.
    pub fn notes_dir(&self) -> anyhow::Result<&Path> {
        if let Some(why) = crate::load::unloaded(&self.cfg) {
            bail!(why);
        }
        self.notes.as_deref().context("there is no notes folder")
    }

    pub fn snapshot(&self, now: i64) -> anyhow::Result<Snapshot> {
        let snap = crate::load::snapshot(&self.cfg, self.notes.as_deref(), now, self.zone);
        match &snap.error {
            Some(e) => bail!("{e}"),
            None => Ok(snap),
        }
    }

    /// Lightweight snapshot for single-task CLI commands: open tasks plus
    /// the last week's closes, without lines, log, pulse history, or scanning
    /// the notes folder.
    pub fn snapshot_light(&self, now: i64) -> anyhow::Result<Snapshot> {
        let snap = crate::load::snapshot_light(&self.cfg, now, self.zone);
        match &snap.error {
            Some(e) => bail!("{e}"),
            None => Ok(snap),
        }
    }

    /// The user's name as visits write it: the first hands tag, capitalized.
    pub fn you(&self) -> String {
        let tag = self
            .cfg
            .tags
            .hands
            .first()
            .map(String::as_str)
            .unwrap_or("me");
        let mut chars = tag.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => "Me".into(),
        }
    }

    pub fn brief(&self, snap: &Snapshot, c: &Card) -> Brief {
        let named = |uuids: &[String]| {
            uuids
                .iter()
                .filter_map(|u| snap.card(u))
                .map(Named::from)
                .collect()
        };
        Brief {
            uuid: c.uuid.clone(),
            title: c.title.clone(),
            project: c.project.clone(),
            priority: c.priority.to_string().trim().to_string(),
            tags: c.tags.clone(),
            yours: c.yours,
            decision: c.decision,
            lane: c.lane,
            outcome: c.outcome,
            dup_of: c.dup_of.as_deref().map(|u| match snap.card(u) {
                Some(d) => Named::from(d),
                None => Named {
                    uuid: u.to_string(),
                    title: String::new(),
                    project: String::new(),
                },
            }),
            reference: c.reference.clone(),
            note: self
                .notes
                .as_ref()
                .map(|d| act::note_path(d, &c.uuid).to_string_lossy().into_owned()),
            has_note: c.has_note
                || self
                    .notes
                    .as_deref()
                    .is_some_and(|d| act::note_path(d, &c.uuid).is_file()),
            visits: c.visits.clone(),
            frees: named(&c.frees),
            waits_on: named(&c.waits_on),
            hold: c.hold.clone(),
            asking: ASKING,
        }
    }
}

/// Finds the one card `id` names: a full uuid, or the start of one.
pub fn resolve<'a>(snap: &'a Snapshot, id: &str) -> anyhow::Result<&'a Card> {
    let id = id.trim().to_ascii_lowercase();
    if id.len() < 6 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        bail!("{id:?} is not a task uuid; give the uuid or its first 8 characters");
    }
    let mut found = snap.cards.iter().filter(|c| c.uuid.starts_with(&id));
    match (found.next(), found.next()) {
        (Some(c), None) => Ok(c),
        (None, _) => bail!("no open or recent task starts with {id}"),
        (Some(_), Some(_)) => bail!("more than one task starts with {id}; give more of the uuid"),
    }
}

impl From<&Task> for Named {
    fn from(t: &Task) -> Named {
        Named {
            uuid: t.uuid.clone(),
            title: t.description.clone(),
            project: t.project.clone().unwrap_or_default(),
        }
    }
}

/// Finds the one task `id` names anywhere in the list, closed long ago
/// included: a full uuid, or the start of one.
pub fn resolve_task<'a>(tasks: &'a [Task], id: &str) -> anyhow::Result<&'a Task> {
    let id = id.trim().to_ascii_lowercase();
    if id.len() < 6 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        bail!("{id:?} is not a task uuid; give the uuid or its first 8 characters");
    }
    let mut found = tasks.iter().filter(|t| t.uuid.starts_with(&id));
    match (found.next(), found.next()) {
        (Some(t), None) => Ok(t),
        (None, _) => bail!("no task starts with {id}"),
        (Some(_), Some(_)) => bail!("more than one task starts with {id}; give more of the uuid"),
    }
}

fn in_project(card: &Card, filter: Option<&str>) -> bool {
    // A family name matches every project under it.
    filter.is_none_or(|f| crate::find::in_family(&card.project, f))
}

/// Searches the list: open tasks, and closed ones too with `closed`. One
/// export feeds both the search and the lanes it reports.
pub fn find(
    desk: &Desk,
    words: &[String],
    project: Option<&str>,
    closed: bool,
    now: i64,
) -> anyhow::Result<Vec<crate::find::Found>> {
    let tasks = if closed {
        crate::load::export(&desk.cfg)?
    } else {
        crate::load::export_open(&desk.cfg)?
    };
    let noted = if closed {
        desk.notes
            .as_deref()
            .map(crate::load::noted)
            .unwrap_or_default()
    } else {
        std::collections::HashSet::new()
    };
    let snap = crate::model::build_light(
        &tasks,
        &noted,
        &crate::load::rules(&desk.cfg),
        now,
        desk.zone,
    );
    let note = |uuid: &str| {
        let dir = desk.notes.as_deref()?;
        if closed && !noted.contains(uuid) {
            return None;
        }
        act::read_note(dir, uuid)
    };
    Ok(crate::find::search(
        &tasks, &snap, note, words, project, closed,
    ))
}

/// What the roster's Send copies: the words that set a fresh session to
/// work through a project's ready lane on its own. A `trusted` project is
/// one whose picks the user nearly always takes.
pub fn go_line(project: &str, trusted: bool) -> String {
    let forks = if trusted {
        "I nearly always take your pick here, so unless a fork is costly to undo, take your \
         pick and keep working: `waybill ask ID --proceed --pick ... --why ...` notes it for \
         me to look over. For one that is costly to undo"
    } else {
        "When a fork is cheap to undo, take your pick and keep working: `waybill ask ID \
         --proceed --pick ... --why ...` notes it for me to look over. Otherwise"
    };
    let start = if project.is_empty() {
        "Work my task list: run `waybill next`".to_string()
    } else {
        format!("Work the {project} project: run `waybill next --project {project}`")
    };
    format!(
        "{start}, finish what it \
         hands you, and keep going until nothing is ready. {forks}, file it with \
         `waybill ask --pick` (the option you would take, with --why) and move on to the next \
         ready task instead of asking me here."
    )
}

/// Clears abandoned starts, then picks the most urgent ready task and (unless
/// `peek`) starts it under a claim.
pub fn next(desk: &Desk, project: Option<&str>, peek: bool, now: i64) -> anyhow::Result<Next> {
    let _one = if peek { None } else { Some(desk.lock()?) };
    let snap = desk.snapshot_light(now)?;
    let mut cleared = Vec::new();
    let mut long_running = Vec::new();
    for c in snap.lane(Lane::Doing) {
        let Some(hold) = &c.hold else { continue };
        // A session that was restarted is the one that started it: its
        // claim moves to this process.
        if hold.state == HoldState::Stale && !hold.person && claim::mine(&hold.session) {
            if !peek {
                claim::keep(&c.uuid, now);
            }
            continue;
        }
        // The user's own starts are never stopped for them.
        if hold.state == HoldState::Stale && !c.yours && !hold.person {
            let why = if hold.who.is_empty() {
                "started before this machine last booted".to_string()
            } else {
                format!("the session that started it is gone ({})", hold.who)
            };
            if !peek {
                // Somebody else may have stopped or finished it just now.
                if act::stop(&desk.cfg, &c.uuid).is_err() {
                    continue;
                }
                act::annotate(
                    &desk.cfg,
                    &c.uuid,
                    &format!("stopped: {why}; check its repo for leftover work before resuming"),
                )?;
                claim::remove(&c.uuid);
            }
            cleared.push(Left {
                uuid: c.uuid.clone(),
                title: c.title.clone(),
                project: c.project.clone(),
                was: hold.who.clone(),
                why,
            });
        } else {
            let last = c
                .visits
                .iter()
                .map(|v| v.at)
                .chain(c.started)
                .max()
                .unwrap_or(now);
            if now - last > 12 * HOUR {
                long_running.push(Named::from(c));
            }
        }
    }
    let settled = if peek {
        Vec::new()
    } else {
        settle(desk, &snap, now)?
    };
    let ready: Vec<&Card> = snap
        .lane(Lane::Ready)
        .into_iter()
        .filter(|c| in_project(c, project))
        .collect();
    let mut task = None;
    let mut failed = None;
    for pick in &ready {
        let mut brief = desk.brief(&snap, pick);
        if !peek {
            // A card that will not start was taken or closed by something
            // outside Waybill since the read: the next one is tried.
            if let Err(e) = act::start(&desk.cfg, &pick.uuid) {
                failed = Some(e);
                continue;
            }
            let claim = claim::take(&pick.uuid, now);
            brief.lane = Lane::Doing;
            brief.hold = Some(claim::judge(now, Some((&claim, true)), None));
        }
        task = Some(brief);
        break;
    }
    if let (None, Some(e)) = (&task, failed) {
        return Err(e);
    }
    Ok(Next {
        started: !peek && task.is_some(),
        ready: ready.len() - usize::from(task.is_some()),
        task,
        cleared,
        long_running,
        settled,
    })
}

/// Starts a named task under a claim. A task a live session holds is left
/// alone unless `take` says to take it over.
pub fn start(desk: &Desk, id: &str, take: bool, now: i64) -> anyhow::Result<Brief> {
    let _one = desk.lock()?;
    let snap = desk.snapshot_light(now)?;
    let card = open_card(&snap, id)?;
    if let Some(hold) = card.hold.as_ref().filter(|h| h.state == HoldState::Held)
        && !take
    {
        bail!(
            "{:?} is held by {}; pass --take to take it over",
            card.title,
            hold.who
        );
    }
    if card.lane != Lane::Doing {
        act::start(&desk.cfg, &card.uuid)?;
    } else if take {
        act::annotate(&desk.cfg, &card.uuid, "taken over by another session")?;
    }
    let claim = claim::take(&card.uuid, now);
    let mut brief = desk.brief(&snap, card);
    brief.lane = Lane::Doing;
    brief.hold = Some(claim::judge(now, Some((&claim, true)), None));
    Ok(brief)
}

/// Stops a started task and drops its claim, with a line saying why.
pub fn stop(desk: &Desk, id: &str, why: Option<&str>, now: i64) -> anyhow::Result<Named> {
    let _one = desk.lock()?;
    let snap = desk.snapshot_light(now)?;
    let card = resolve(&snap, id)?;
    if card.lane != Lane::Doing {
        bail!("{:?} is not started", card.title);
    }
    if let Some(why) = why.filter(|w| !w.trim().is_empty()) {
        act::annotate(&desk.cfg, &card.uuid, why)?;
    }
    act::stop(&desk.cfg, &card.uuid)?;
    claim::remove(&card.uuid);
    Ok(Named::from(card))
}

/// Logs a visit and keeps the claim fresh.
pub fn visit(desk: &Desk, id: &str, text: &str, now: i64) -> anyhow::Result<Named> {
    let _one = desk.lock()?;
    let snap = desk.snapshot_light(now)?;
    let card = resolve(&snap, id)?;
    act::annotate(&desk.cfg, &card.uuid, text)?;
    claim::keep(&card.uuid, now);
    Ok(Named::from(card))
}

/// What `edit` changed, in words.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Edited {
    pub task: Named,
    pub changes: Vec<String>,
}

fn describe(c: &Change) -> String {
    match c {
        Change::Priority(' ') => "priority cleared".into(),
        Change::Priority(p) => format!("priority {p}"),
        Change::AddTag(t) => format!("+{t}"),
        Change::DropTag(t) => format!("-{t}"),
        Change::Wait(w) if w.is_empty() => "shown again".into(),
        Change::Wait(w) => format!("parked until {w}"),
        Change::Project(p) => format!("project {p}"),
        Change::Title(t) => format!("title \"{}\"", act::one_line(t)),
        Change::Ref(r) if r.is_empty() => "ref cleared".into(),
        Change::Ref(r) => format!("ref {r}"),
    }
}

/// Changes an open task's attributes, holding each change to the house
/// rules unless `force`, and logs a visit naming what changed.
pub fn edit(
    desk: &Desk,
    id: &str,
    changes: &[Change],
    force: bool,
    now: i64,
) -> anyhow::Result<Edited> {
    if changes.is_empty() {
        bail!("nothing to change: give --priority, --tag, --untag, --project, --title or --ref");
    }
    let _one = desk.lock()?;
    let snap = desk.snapshot_light(now)?;
    let card = open_card(&snap, id)?;
    if !force {
        let problems: Vec<String> = changes
            .iter()
            .flat_map(|c| crate::lint::change(c, &desk.cfg))
            .map(|p| p.1)
            .collect();
        if !problems.is_empty() {
            bail!("{}; pass --force to change it anyway", problems.join("; "));
        }
    }
    act::modify(&desk.cfg, &card.uuid, changes)?;
    let words: Vec<String> = changes.iter().map(describe).collect();
    act::annotate(
        &desk.cfg,
        &card.uuid,
        &format!("edited: {}", words.join(", ")),
    )?;
    claim::keep(&card.uuid, now);
    let mut task = Named::from(card);
    if let Some(Change::Title(t)) = changes.iter().rev().find(|c| matches!(c, Change::Title(_))) {
        task.title = act::one_line(t);
    }
    if let Some(Change::Project(p)) = changes
        .iter()
        .rev()
        .find(|c| matches!(c, Change::Project(_)))
    {
        task.project = p.clone();
    }
    Ok(Edited {
        task,
        changes: words,
    })
}

/// What `note` did to a task's note.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Noted {
    pub task: Named,
    pub path: String,
    /// Whether the note file exists now.
    pub exists: bool,
    /// `set`, `appended`, or none when only looking.
    pub changed: Option<&'static str>,
    /// The note's text, when it exists.
    pub text: Option<String>,
}

/// How a note should change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NoteEdit<'a> {
    Look,
    Set(&'a str),
    Append(&'a str),
}

/// A note's text under the card's title, unless it opens with a heading of
/// its own.
pub fn headed(title: &str, text: &str) -> String {
    if text.trim_start().starts_with('#') {
        text.to_string()
    } else {
        format!("# {}\n\n{}", title.trim(), text.trim_start())
    }
}

/// What in `old` still waits on the user and is missing from `new`.
fn waiting_section(card: &Card, old: &str, new: &str) -> Option<String> {
    let kept = crate::note::heads_ups(new);
    if let Some(h) = crate::note::heads_ups(old)
        .into_iter()
        .find(|h| h.closed.is_none() && !kept.iter().any(|k| k.question == h.question))
    {
        return Some(format!("an open heads-up ({})", h.question));
    }
    (card.decision
        && card.ended.is_none()
        && !crate::note::options(old).is_empty()
        && crate::note::options(new).is_empty())
    .then(|| "the options of an open decision".to_string())
}

/// Looks at, replaces or adds to a task's note. A note that does not open
/// with a heading gets the card title as one, as `add` does.
pub fn note(desk: &Desk, id: &str, edit: NoteEdit, now: i64) -> anyhow::Result<Noted> {
    let dir = desk.notes_dir()?;
    let _one = match edit {
        NoteEdit::Look => None,
        _ => Some(desk.lock()?),
    };
    let snap = desk.snapshot_light(now)?;
    let card = resolve(&snap, id)?;
    let headed = |text: &str| headed(&card.title, text);
    let changed = match edit {
        NoteEdit::Look => None,
        NoteEdit::Set(t) | NoteEdit::Append(t) if t.trim().is_empty() => {
            bail!("a note needs some words")
        }
        NoteEdit::Set(t) => {
            let old = act::note_text(dir, &card.uuid)?.unwrap_or_default();
            if let Some(lost) = waiting_section(card, &old, t) {
                bail!(
                    "the note holds {lost}, which the new text drops; keep that section in it, or \
                     use --append"
                );
            }
            act::write_note(dir, &card.uuid, &headed(t))?;
            Some("set")
        }
        NoteEdit::Append(t) => {
            match act::note_text(dir, &card.uuid)?.filter(|n| !n.trim().is_empty()) {
                Some(_) => act::append_note(dir, &card.uuid, t)?,
                None => act::write_note(dir, &card.uuid, &headed(t))?,
            }
            Some("appended")
        }
    };
    if changed.is_some() {
        claim::keep(&card.uuid, now);
    }
    let text = act::read_note(dir, &card.uuid);
    Ok(Noted {
        task: Named::from(card),
        path: act::note_path(dir, &card.uuid)
            .to_string_lossy()
            .into_owned(),
        exists: text.is_some(),
        changed,
        text,
    })
}

/// Finishes a task, with an optional closing line, and says what that freed.
pub fn done(desk: &Desk, id: &str, text: Option<&str>, now: i64) -> anyhow::Result<Closed> {
    let _one = desk.lock()?;
    let snap = desk.snapshot_light(now)?;
    let card = open_card(&snap, id)?;
    if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
        act::annotate(&desk.cfg, &card.uuid, text)?;
    }
    act::done(&desk.cfg, &card.uuid)?;
    claim::remove(&card.uuid);
    let freed = snap
        .cards
        .iter()
        .filter(|c| c.waits_on.len() == 1 && c.waits_on[0] == card.uuid)
        .map(Named::from)
        .collect();
    Ok(Closed {
        task: Named::from(card),
        freed,
    })
}

/// Closes a task without doing it, for one of [`Outcome::REASONS`], with an
/// optional closing line. It works on a task closed long ago too: a done
/// becomes a drop and keeps the day it closed, and a drop changes reason.
pub fn drop(
    desk: &Desk,
    id: &str,
    outcome: Outcome,
    dup_of: Option<&str>,
    text: Option<&str>,
    _now: i64,
) -> anyhow::Result<Dropped> {
    let _one = desk.lock()?;
    let tasks = crate::load::export(&desk.cfg)?;
    let t = resolve_task(&tasks, id)?;
    let was = Outcome::of(t);
    let other = dup_of.map(|d| resolve_task(&tasks, d)).transpose()?;
    if outcome == Outcome::Duplicate && other.is_none() {
        bail!("a duplicate needs the task it duplicates: --dup-of ID");
    }
    if other.is_some_and(|o| o.uuid == t.uuid) {
        bail!("a task cannot duplicate itself");
    }
    if was == Some(outcome)
        && (outcome != Outcome::Duplicate || t.dupof == other.map(|o| o.uuid.clone()))
    {
        bail!(
            "{:?} is already closed as {}",
            t.description,
            outcome.name().to_lowercase()
        );
    }
    // Refuse before the closing line is written, not halfway through.
    act::drop_fields_ready(&desk.cfg)?;
    if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
        act::annotate(&desk.cfg, &t.uuid, text)?;
    }
    act::drop_task(
        &desk.cfg,
        &t.uuid,
        outcome,
        other.map(|o| o.uuid.as_str()),
        t.status == crate::task::Status::Deleted,
    )?;
    claim::remove(&t.uuid);

    let open = |u: &str| tasks.iter().any(|x| x.uuid == u && x.open());
    let freed: Vec<&Task> = if t.open() {
        tasks
            .iter()
            .filter(|x| x.open() && x.depends.contains(&t.uuid))
            .filter(|x| x.depends.iter().all(|d| *d == t.uuid || !open(d)))
            .collect()
    } else {
        vec![]
    };
    for f in &freed {
        let line = format!(
            "{CAME_FREE} {}: {} {}",
            outcome.name().to_lowercase(),
            &t.uuid[..8.min(t.uuid.len())],
            t.description
        );
        act::annotate(&desk.cfg, &f.uuid, &line)?;
    }
    Ok(Dropped {
        task: Named::from(t),
        outcome,
        dup_of: other.map(Named::from),
        was,
        freed: freed.into_iter().map(Named::from).collect(),
    })
}

/// Files a new decision for the user: a task of theirs, tagged as a
/// decision, with its options in the note.
pub fn ask_new(desk: &Desk, mut new: NewTask, ask: &Ask) -> anyhow::Result<Asked> {
    let section = ask.section()?;
    let dir = desk.notes_dir()?;
    if let Some(p) = &new.project {
        act::project_word(p)?;
    }
    let _one = desk.lock()?;
    for tag in [desk.cfg.tags.hands.first(), Some(&desk.cfg.tags.decision)]
        .into_iter()
        .flatten()
    {
        if !new.tags.contains(tag) {
            new.tags.push(tag.clone());
        }
    }
    let uuid = act::add(&desk.cfg, &new)?;
    let mut note = format!("# {}\n", new.title.trim());
    if let Some(c) = ask.context.as_deref().filter(|c| !c.trim().is_empty()) {
        note.push_str(&format!("\n{}\n", c.trim()));
    }
    note.push_str(&format!("\n{section}"));
    act::write_note(dir, &uuid, &note)?;
    Ok(Asked {
        uuid,
        title: new.title.trim().to_string(),
        options: ask.choices()?,
        pick: ask.picked()?,
    })
}

/// Turns an existing task into a decision for the user. A started task is
/// put back first: it waits on the user now, and no session holds it.
pub fn ask_about(desk: &Desk, id: &str, ask: &Ask, now: i64) -> anyhow::Result<Asked> {
    let options = ask.section()?;
    let dir = desk.notes_dir()?;
    let _one = desk.lock()?;
    let snap = desk.snapshot_light(now)?;
    let card = open_card(&snap, id)?;
    // Refuse before anything is written, not halfway through.
    act::note_text(dir, &card.uuid)?;
    let mut changes = vec![Change::AddTag(desk.cfg.tags.decision.clone())];
    if let Some(hands) = desk.cfg.tags.hands.first() {
        changes.push(Change::AddTag(hands.clone()));
    }
    act::modify(&desk.cfg, &card.uuid, &changes)?;
    if card.lane == Lane::Doing {
        act::stop(&desk.cfg, &card.uuid)?;
        claim::remove(&card.uuid);
    }
    let mut section = String::new();
    let context = ask.context.as_deref().map_or("", str::trim);
    if !context.is_empty() {
        section.push_str(&format!("{context}\n\n"));
    }
    section.push_str(&options);
    act::append_note(dir, &card.uuid, &section)?;
    // The task is older than its question: this says since when it waits.
    let question = context.lines().next().unwrap_or(&card.title);
    act::annotate(&desk.cfg, &card.uuid, &format!("{ASKED}{question}"))?;
    Ok(Asked {
        uuid: card.uuid.clone(),
        title: card.title.clone(),
        options: ask.choices()?,
        pick: ask.picked()?,
    })
}

/// Records the user's ruling on a decision: a visit in their name, a
/// "Decided" section in the note, and the task handed back to the agents.
pub fn rule(desk: &Desk, id: &str, choice: &str, now: i64) -> anyhow::Result<Named> {
    let choice = act::one_line(choice);
    let choice = choice.as_str();
    if choice.is_empty() {
        bail!("a ruling needs some words");
    }
    let _one = desk.lock()?;
    let snap = desk.snapshot_light(now)?;
    let card = open_card(&snap, id)?;
    // A stale button must not write a second ruling over the first.
    if !card.decision {
        bail!("{:?} is not waiting on a decision", card.title);
    }
    // Refuse before the ruling is logged, not halfway through.
    let mut changes = vec![Change::DropTag(desk.cfg.tags.decision.clone())];
    changes.extend(desk.cfg.tags.hands.iter().cloned().map(Change::DropTag));
    act::check(&changes)?;
    let md = match &desk.notes {
        Some(dir) => act::note_text(dir, &card.uuid)?,
        None => None,
    };
    let pick = card
        .pick
        .clone()
        .or_else(|| crate::note::choices(&md?).pick);
    act::annotate(
        &desk.cfg,
        &card.uuid,
        &format!(
            "{}: {choice}{}",
            desk.you(),
            pick_mark(pick.as_deref(), choice)
        ),
    )?;
    if let Some(dir) = &desk.notes {
        let (y, m, d) = civil_from_days(desk.zone.day(now));
        act::append_note(
            dir,
            &card.uuid,
            &format!("## Decided {y:04}-{m:02}-{d:02}\n\n- {choice}\n"),
        )?;
    }
    act::modify(&desk.cfg, &card.uuid, &changes)?;
    Ok(Named::from(card))
}

/// What a ruling says about the asking agent's pick: " (the pick)" when it
/// took it, " (not the pick: P)" when it took another, " (open question)"
/// when there was none. The Pulse counts decisions by these, and how often
/// the picks are taken.
pub fn pick_mark(pick: Option<&str>, choice: &str) -> String {
    match pick.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) if p.eq_ignore_ascii_case(choice.trim()) => format!(" {}", crate::model::TOOK_PICK),
        Some(p) => format!(" {}{p})", crate::model::PASSED_PICK),
        None => format!(" {}", crate::model::NO_PICK),
    }
}

fn date(desk: &Desk, now: i64) -> String {
    let (y, m, d) = civil_from_days(desk.zone.day(now));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Notes a fork the agent settled itself on the task it is working, for
/// the user to look over: a "Went ahead" section in the note, the heads-up
/// tag and a visit. The agent keeps working on its pick.
pub fn heads_up(
    desk: &Desk,
    id: &str,
    question: &str,
    ask: &Ask,
    now: i64,
) -> anyhow::Result<Asked> {
    if ask.pick.as_deref().is_none_or(|p| p.trim().is_empty()) {
        bail!("a heads-up goes ahead with your pick: give it with --pick");
    }
    if ask.open {
        bail!("a heads-up goes ahead with a pick; an open question is an ask without --proceed");
    }
    let question = act::one_line(question);
    let question = question.as_str();
    if question.is_empty() {
        bail!(
            "say what the fork was after --: waybill ask ID --proceed --pick ... -- \"question\""
        );
    }
    let options = ask.choices()?;
    let pick = options[0].as_str();
    let flag = Change::AddTag(desk.cfg.tags.heads_up.clone());
    act::check(std::slice::from_ref(&flag))?;
    let dir = desk.notes_dir()?;
    let _one = desk.lock()?;
    let snap = desk.snapshot_light(now)?;
    let card = resolve(&snap, id)?;
    let section = crate::note::heads_up_section(
        &date(desk, now),
        question,
        pick,
        &options,
        ask.why.as_deref(),
    );
    act::append_note(dir, &card.uuid, &section)?;
    act::modify(&desk.cfg, &card.uuid, &[flag])?;
    act::annotate(
        &desk.cfg,
        &card.uuid,
        &format!("{WENT_AHEAD}{}: {pick}", question.trim()),
    )?;
    claim::keep(&card.uuid, now);
    Ok(Asked {
        uuid: card.uuid.clone(),
        title: card.title.clone(),
        pick: Some(pick.to_string()),
        options,
    })
}

/// Writes `line` under every heads-up of the card's note that `close`
/// picks, then drops the tag once none waits. Returns the heads-ups closed.
fn close_heads_ups(
    desk: &Desk,
    card: &Card,
    close: impl Fn(&crate::note::HeadsUp) -> Option<String>,
) -> anyhow::Result<Vec<crate::note::HeadsUp>> {
    let dir = desk.notes_dir()?;
    let mut md = act::note_text(dir, &card.uuid)?.unwrap_or_default();
    let open: Vec<crate::note::HeadsUp> = crate::note::heads_ups(&md)
        .into_iter()
        .filter(|h| h.closed.is_none())
        .collect();
    let mut closed = Vec::new();
    for h in &open {
        if let Some(line) = close(h)
            && let Some(next) = crate::note::close_heads_up(&md, h, &line)
        {
            md = next;
            closed.push(h.clone());
        }
    }
    if !closed.is_empty() {
        act::write_note(dir, &card.uuid, &md)?;
    }
    if crate::note::heads_ups(&md)
        .iter()
        .all(|h| h.closed.is_some())
    {
        act::modify(
            &desk.cfg,
            &card.uuid,
            &[Change::DropTag(desk.cfg.tags.heads_up.clone())],
        )?;
    }
    Ok(closed)
}

/// The user keeps every waiting heads-up on a card: each is closed as kept
/// and logged as a ruling that took the pick.
pub fn keep(desk: &Desk, id: &str, now: i64) -> anyhow::Result<Named> {
    let _one = desk.lock()?;
    let snap = desk.snapshot_light(now)?;
    let card = resolve(&snap, id)?;
    let day = date(desk, now);
    let kept = close_heads_ups(desk, card, |_| Some(format!("Kept {day}.")))?;
    if kept.is_empty() {
        bail!("{} has no heads-up waiting", card.short());
    }
    for h in &kept {
        act::annotate(
            &desk.cfg,
            &card.uuid,
            &format!(
                "{}: kept {} for {}{}",
                desk.you(),
                h.pick,
                h.question,
                pick_mark(Some(&h.pick), &h.pick)
            ),
        )?;
    }
    Ok(Named::from(card))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Overturned {
    pub task: Named,
    /// What the agent went ahead with, and what the user wants instead.
    pub question: String,
    pub was: String,
    pub now: String,
    /// The task filed for an agent to redo the work on the user's choice.
    pub follow_up: Named,
}

/// Between an overturn's option and the question it answers, when a card
/// has more than one heads-up: "No :: Keep the legacy endpoint?".
pub const ANSWERS: &str = " :: ";

/// What opens the visit a heads-up logs, before its question and the pick.
pub const WENT_AHEAD: &str = "went ahead: ";

/// What the visit of a question asked about a task already on the list
/// starts with: "asked: QUESTION".
pub const ASKED: &str = "asked: ";

/// The user overturns a heads-up: the fork whose options include `option`
/// is closed as overturned, the ruling is logged, and a task is filed for
/// an agent to redo the work on `option`. While the card is open the new
/// task waits for it. `option` may name its question after [`ANSWERS`],
/// which it must when two waiting forks offer the same option.
pub fn overturn(desk: &Desk, id: &str, option: &str, now: i64) -> anyhow::Result<Overturned> {
    let said = act::one_line(option);
    let _one = desk.lock()?;
    let snap = desk.snapshot_light(now)?;
    let card = resolve(&snap, id)?;
    let dir = desk.notes_dir()?;
    let md = act::note_text(dir, &card.uuid)?.unwrap_or_default();
    // Compared whole, with the question and without it: an option or a
    // question may hold the mark between them.
    let offered = |h: &crate::note::HeadsUp| {
        h.options
            .iter()
            .filter(|o| !o.eq_ignore_ascii_case(&h.pick))
            .find(|o| {
                let o = act::one_line(o);
                let q = act::one_line(&h.question);
                said.eq_ignore_ascii_case(&o)
                    || said.eq_ignore_ascii_case(&format!("{o}{ANSWERS}{q}"))
            })
            .cloned()
    };
    let mut found = crate::note::heads_ups(&md)
        .into_iter()
        .filter(|h| h.closed.is_none())
        .filter_map(|h| offered(&h).map(|o| (h, o)));
    let (h, chosen) = match (found.next(), found.next()) {
        (Some(one), None) => one,
        (None, _) => bail!("no waiting heads-up on {} offers {said:?}", card.short()),
        // Asked twice over: the first one still open.
        (Some(one), Some((other, _))) if other.question == one.0.question => one,
        (Some((h, o)), Some(_)) => bail!(
            "more than one heads-up on {} offers {o:?}; say which: {o}{ANSWERS}{}",
            card.short(),
            h.question
        ),
    };
    let day = date(desk, now);
    let limit = desk.cfg.lint.title.max(20);
    let mut title = format!("Rework: {}", h.question);
    if title.chars().count() > limit {
        title = title
            .chars()
            .take(limit - 1)
            .collect::<String>()
            .trim_end()
            .to_string()
            + "…";
    }
    let new = NewTask {
        title: title.clone(),
        project: Some(card.project.clone()).filter(|p| !p.is_empty()),
        priority: Some('M'),
        after: if card.ended.is_none() {
            vec![card.uuid.clone()]
        } else {
            Vec::new()
        },
        ..Default::default()
    };
    // The rework is filed first: if it cannot be, the fork stays open and
    // can be overturned again.
    let uuid = act::add(&desk.cfg, &new)?;
    act::write_note(
        dir,
        &uuid,
        &format!(
            "# {title}\n\nWhile working {} ({}), an agent went ahead with **{}** on: {}\n\n\
             {} overturned it on {day}: use **{chosen}** instead. Rework whatever was built on the \
             first choice. The fork is under \"Went ahead\" in that task's note.\n",
            card.title,
            card.short(),
            h.pick,
            h.question,
            desk.you(),
        ),
    )?;
    let closed = std::cell::Cell::new(false);
    close_heads_ups(desk, card, |x| {
        (*x == h && !closed.replace(true)).then(|| format!("Overturned {day}: {chosen}."))
    })?;
    act::annotate(
        &desk.cfg,
        &card.uuid,
        &format!(
            "{}: {chosen} for {}{}",
            desk.you(),
            h.question,
            pick_mark(Some(&h.pick), &chosen)
        ),
    )?;
    Ok(Overturned {
        task: Named::from(card),
        question: h.question.clone(),
        was: h.pick.clone(),
        now: chosen,
        follow_up: Named {
            uuid,
            title,
            project: card.project.clone(),
        },
    })
}

/// Settles every heads-up that waited `SETTLE_DAYS` with nobody looking:
/// it is kept, written down as settled, and its card loses the tag once
/// nothing waits.
pub fn settle(desk: &Desk, snap: &Snapshot, now: i64) -> anyhow::Result<Vec<Named>> {
    let Some(dir) = desk.notes.as_ref() else {
        return Ok(Vec::new());
    };
    let _one = desk.lock()?;
    let today = desk.zone.day(now);
    let day = date(desk, now);
    let mut out = Vec::new();
    for c in snap.cards.iter().filter(|c| c.flagged) {
        // One that can't be read is left for later: it must not stop the
        // pick-up this runs in.
        let Ok(Some(md)) = act::note_text(dir, &c.uuid) else {
            continue;
        };
        let due = |h: &crate::note::HeadsUp| {
            h.closed.is_none()
                && h.day()
                    .is_some_and(|d| today - d >= crate::model::SETTLE_DAYS)
        };
        if !crate::note::heads_ups(&md).iter().any(due) {
            continue;
        }
        let settled = close_heads_ups(desk, c, |h| {
            due(h).then(|| format!("Settled {day}: nobody overturned it."))
        })?;
        for h in &settled {
            act::annotate(
                &desk.cfg,
                &c.uuid,
                &format!("settled: nobody overturned {} for {}", h.pick, h.question),
            )?;
        }
        out.push(Named::from(c));
    }
    Ok(out)
}
