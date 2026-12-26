//! The snapshot every view draws from: tasks sorted into lanes, with what
//! each one waits on and what it would free.

use crate::clock::{DAY, Zone};
use crate::lines::Line;
use crate::pulse::Pulse;
use crate::task::{Status, Task};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Which tags sort a task onto the user's own desk.
#[derive(Debug, Clone, PartialEq)]
pub struct Rules {
    pub hands: Vec<String>,
    pub decision: String,
    pub alarm: String,
    pub heads_up: String,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            hands: vec!["me".into()],
            decision: "decision".into(),
            alarm: "alarm".into(),
            heads_up: "headsup".into(),
        }
    }
}

impl Rules {
    pub fn yours(&self, t: &Task) -> bool {
        t.tags
            .iter()
            .any(|g| self.hands.contains(g) || *g == self.decision)
    }

    /// The name visits use for the user: the first hands tag.
    pub fn you(&self) -> &str {
        self.hands.first().map(String::as_str).unwrap_or("me")
    }
}

/// Where a card sits on the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lane {
    /// An agent can pick it up now.
    Ready,
    /// Started.
    Doing,
    /// Needs the user's hands or a decision.
    Yours,
    /// Waits on another task.
    Held,
    /// Hidden until a later date.
    Parked,
    /// Finished today.
    Done,
    /// Finished earlier this week; kept for the log and the card pane.
    Past,
}

/// How a closed card ended. Only `Done` counts as finished work; the rest
/// are drops, a Taskwarrior delete with a `resolution` saying why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Finished.
    Done,
    /// Real, and the user chose not to do it.
    Wont,
    /// Wrong from the start: already done, can't be reproduced, filed by
    /// mistake.
    Invalid,
    /// Another card covers it.
    Duplicate,
    /// Deleted without a reason, before outcomes existed or by hand.
    Dropped,
}

impl Lane {
    /// Every lane, open ones first.
    pub const ALL: [Lane; 7] = [
        Lane::Ready,
        Lane::Doing,
        Lane::Yours,
        Lane::Held,
        Lane::Parked,
        Lane::Done,
        Lane::Past,
    ];
}

impl Outcome {
    /// The three reasons a card can be dropped for, in the order the board
    /// offers them.
    pub const REASONS: [Outcome; 3] = [Outcome::Wont, Outcome::Invalid, Outcome::Duplicate];
    /// Every outcome, in the order charts and legends list them.
    pub const ALL: [Outcome; 5] = [
        Outcome::Done,
        Outcome::Wont,
        Outcome::Invalid,
        Outcome::Duplicate,
        Outcome::Dropped,
    ];

    /// How a task ended, or `None` while it is open.
    pub fn of(t: &Task) -> Option<Outcome> {
        match t.status {
            Status::Completed => Some(Outcome::Done),
            Status::Deleted => Some(
                t.resolution
                    .as_deref()
                    .and_then(Outcome::parse)
                    .filter(|o| o.dropped())
                    .unwrap_or(Outcome::Dropped),
            ),
            _ => None,
        }
    }

    /// The word stored in the `resolution` field, and used on the wire.
    pub fn id(self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::Wont => "wont",
            Outcome::Invalid => "invalid",
            Outcome::Duplicate => "duplicate",
            Outcome::Dropped => "dropped",
        }
    }

    pub fn parse(s: &str) -> Option<Outcome> {
        Outcome::ALL.into_iter().find(|o| o.id() == s.trim())
    }

    /// What the board calls it.
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Done => "Done",
            Outcome::Wont => "Won't do",
            Outcome::Invalid => "Invalid",
            Outcome::Duplicate => "Duplicate",
            Outcome::Dropped => "Dropped",
        }
    }

    /// A mark that tells the outcomes apart without color.
    pub fn glyph(self) -> &'static str {
        match self {
            Outcome::Done => "●",
            Outcome::Wont => "⊘",
            Outcome::Invalid => "✕",
            Outcome::Duplicate => "⧉",
            Outcome::Dropped => "?",
        }
    }

    /// Closed without being done.
    pub fn dropped(self) -> bool {
        self != Outcome::Done
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Visit {
    pub at: i64,
    pub text: String,
    /// Commit ids the text names.
    #[serde(default)]
    pub shas: Vec<String>,
}

/// Progress across `- [x]` and `- [ ]` checkboxes in a card's note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checks {
    pub done: u16,
    pub total: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub uuid: String,
    pub title: String,
    pub project: String,
    /// 'H', 'M', 'L' or ' '.
    pub priority: char,
    /// Tags other than the hands, decision and alarm tags.
    pub tags: Vec<String>,
    pub yours: bool,
    pub decision: bool,
    /// Something broken to look at first: the lamp is red while one is open.
    #[serde(default)]
    pub alarm: bool,
    /// Waits on at least one open task.
    pub blocked: bool,
    pub lane: Lane,
    pub entry: i64,
    pub started: Option<i64>,
    pub ended: Option<i64>,
    /// How it ended, once it has.
    #[serde(default)]
    pub outcome: Option<Outcome>,
    /// The card a duplicate was dropped in favor of.
    #[serde(default)]
    pub dup_of: Option<String>,
    pub urgency: f64,
    pub reference: Option<String>,
    pub has_note: bool,
    pub visits: Vec<Visit>,
    /// Open tasks that cannot start until this one closes, however far down
    /// the line.
    pub frees: Vec<String>,
    /// Open tasks this one waits on directly.
    pub waits_on: Vec<String>,
    /// Visits per day over the last two weeks, oldest first.
    pub activity: Vec<u16>,
    /// Who holds a started card. Filled in from the claims, after the build.
    #[serde(default)]
    pub hold: Option<crate::claim::Hold>,
    /// On an open decision: the option the agent that asked would take.
    /// Filled in from the note, after the build.
    #[serde(default)]
    pub pick: Option<String>,
    /// On an open decision: the agent left it to the user on purpose, and
    /// said why.
    #[serde(default)]
    pub left_open: bool,
    /// Carries the heads-up tag: its note holds forks to look over.
    #[serde(default)]
    pub flagged: bool,
    /// The forks its agent settled itself that the user has not looked
    /// over, from the last `SETTLE_DAYS`. Filled in from the note.
    #[serde(default)]
    pub heads_ups: Vec<crate::note::HeadsUp>,
    /// On an open decision: the note's `Why:` (when there is a pick) or
    /// `Open:` (when left to the user) line. Filled in from the note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// On an open card of yours: checkbox progress read from its note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Checks>,
}

impl Card {
    /// The first eight characters, as Taskwarrior shortens a uuid.
    pub fn short(&self) -> &str {
        self.uuid.get(..8).unwrap_or(&self.uuid)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Visit,
    /// A visit that records what the user decided.
    Ruling,
    Done,
    /// Closed without being done; `outcome` says why.
    Dropped,
    Added,
}

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub at: i64,
    pub uuid: String,
    pub title: String,
    pub project: String,
    pub kind: Kind,
    pub text: String,
    #[serde(default)]
    pub shas: Vec<String>,
    /// How a closing event ended the task.
    #[serde(default)]
    pub outcome: Option<Outcome>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub now: i64,
    /// Seconds east of UTC, for printing times.
    pub offset: i64,
    /// What the user is called in visits ("nate").
    pub you: String,
    pub cards: Vec<Card>,
    pub lines: Vec<Line>,
    pub log: Vec<Event>,
    pub pulse: Pulse,
    /// Why the task list could not be read, when it could not.
    #[serde(default)]
    pub error: Option<String>,
}

impl Snapshot {
    pub fn failed(now: i64, zone: Zone, error: String) -> Snapshot {
        Snapshot {
            now,
            offset: zone.offset(now),
            error: Some(error),
            ..Default::default()
        }
    }

    /// A lane's cards in the order the board shows them.
    pub fn lane(&self, lane: Lane) -> Vec<&Card> {
        let mut cards: Vec<&Card> = self.cards.iter().filter(|c| c.lane == lane).collect();
        let rank = |p: char| match p {
            'H' => 0,
            'M' => 1,
            'L' => 2,
            _ => 3,
        };
        match lane {
            Lane::Doing => cards.sort_by_key(|c| c.started),
            Lane::Done | Lane::Past => cards.sort_by_key(|c| std::cmp::Reverse(c.ended)),
            // What frees the most comes first, then what was marked urgent.
            Lane::Yours => cards.sort_by(|a, b| {
                (b.frees.len(), a.blocked, rank(a.priority))
                    .cmp(&(a.frees.len(), b.blocked, rank(b.priority)))
                    .then(b.urgency.total_cmp(&a.urgency))
            }),
            _ => cards.sort_by(|a, b| b.urgency.total_cmp(&a.urgency)),
        }
        cards
    }

    pub fn card(&self, uuid: &str) -> Option<&Card> {
        self.cards.iter().find(|c| c.uuid == uuid)
    }
}

/// How a ruling says it took the asking agent's pick.
pub const TOOK_PICK: &str = "(the pick)";
/// How a ruling that took another option starts its mark; the pick follows.
pub const PASSED_PICK: &str = "(not the pick: ";

/// How many days a heads-up waits to be looked over. After that it counts
/// as kept, and `waybill next` writes it down.
pub const SETTLE_DAYS: i64 = 3;

/// The user's day number, from the snapshot's own clock.
fn today(snap: &Snapshot) -> i64 {
    (snap.now + snap.offset).div_euclid(DAY)
}

/// The heads-ups in `md` still waiting on the user on day `today`.
pub fn waiting_heads_ups(md: &str, today: i64) -> Vec<crate::note::HeadsUp> {
    crate::note::heads_ups(md)
        .into_iter()
        .filter(|h| h.closed.is_none() && h.day().is_none_or(|d| today - d < SETTLE_DAYS))
        .collect()
}

/// Fills in what the notes say about choices and checklist progress: each
/// open decision's pick and rationale, the heads-ups waiting on flagged
/// cards, and checkbox counts on open cards of yours. `read` gives a card's
/// note.
pub fn read_choices(snap: &mut Snapshot, read: impl Fn(&Card) -> Option<String>) {
    let day = today(snap);
    for c in snap.cards.iter_mut().filter(|c| {
        c.has_note
            && ((c.yours && c.ended.is_none()) || (c.decision && c.ended.is_none()) || c.flagged)
    }) {
        let Some(md) = read(c) else { continue };
        if c.decision && c.ended.is_none() {
            let ch = crate::note::choices(&md);
            c.left_open = ch.pick.is_none() && ch.open.is_some();
            c.why = if ch.pick.is_some() { ch.why } else { ch.open };
            c.pick = ch.pick;
        }
        if c.yours && c.ended.is_none() {
            let (mut done, mut total) = (0u16, 0u16);
            for block in crate::note::parse(&md) {
                if let crate::note::Block::Bullet {
                    check: Some(checked),
                    ..
                } = block
                {
                    total = total.saturating_add(1);
                    if checked {
                        done = done.saturating_add(1);
                    }
                }
            }
            c.checks = (total > 0).then_some(Checks { done, total });
        }
        if c.flagged {
            c.heads_ups = waiting_heads_ups(&md, day);
        }
    }
}

/// What a project needs, as the roster says it. A project gets the first
/// verdict that fits, in the order listed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Every open decision carries the asking agent's pick: one click
    /// takes them all.
    Picks,
    /// A live session holds one of its cards: leave it be.
    Running,
    /// Ready work and nobody on it: an agent can be sent.
    Send,
    /// An open decision waits on the user.
    Call,
    /// A card only the user can do, and nothing holds it.
    Hands,
    /// Parked, or held by other work: nothing to do yet.
    Waiting,
}

impl Verdict {
    /// The order the roster lists them in.
    pub const ALL: [Verdict; 6] = [
        Verdict::Send,
        Verdict::Picks,
        Verdict::Call,
        Verdict::Hands,
        Verdict::Running,
        Verdict::Waiting,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Verdict::Picks => "picks",
            Verdict::Running => "running",
            Verdict::Send => "send",
            Verdict::Call => "call",
            Verdict::Hands => "hands",
            Verdict::Waiting => "waiting",
        }
    }

    /// What the roster's chip says.
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Picks => "Take picks",
            Verdict::Running => "Running",
            Verdict::Send => "Send Claude",
            Verdict::Call => "Your call",
            Verdict::Hands => "Your hands",
            Verdict::Waiting => "Waiting",
        }
    }
}

/// One project on the roster: how its open cards stand and what it needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectGlance {
    pub project: String,
    pub verdict: Verdict,
    pub ready: usize,
    pub doing: usize,
    /// Open decisions.
    pub decisions: usize,
    /// The user's other cards.
    pub hands: usize,
    pub held: usize,
    pub parked: usize,
    /// The card the verdict is about: the one running, the first ready card
    /// to send, the decision or the hands card that frees the most.
    pub lead: Option<String>,
    /// The open cards the verdict's own work would free: the ready cards'
    /// when sending, the user's cards' when they wait on the user.
    pub frees: usize,
    /// A live session holds one of its cards, whatever the verdict.
    pub running: bool,
    /// Who holds the running card.
    pub who: Option<String>,
    /// The open decisions that carry a pick, each with it.
    pub picks: Vec<Pick>,
    /// Forks its agents settled themselves that wait to be looked over.
    pub heads_ups: usize,
    /// The user nearly always takes its agents' picks (`ProjectStat::trusted`).
    pub trusted: bool,
}

/// A decision and the option its asking agent would take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    pub uuid: String,
    pub option: String,
}

impl ProjectGlance {
    /// Every open card in the project.
    pub fn open(&self) -> usize {
        self.ready + self.doing + self.decisions + self.hands + self.held + self.parked
    }
}

/// A started card counts as running unless its session is known to be
/// gone. Started by the user's own hand, it leaves the project free for an
/// agent.
fn running(c: &Card) -> bool {
    c.lane == Lane::Doing
        && !c.yours
        && c.hold
            .as_ref()
            .is_none_or(|h| h.state != crate::claim::HoldState::Stale && !h.person)
}

/// Every project with an open card, by name, with its verdict.
pub fn glance(s: &Snapshot) -> Vec<ProjectGlance> {
    let mut names: Vec<&str> = s
        .cards
        .iter()
        .filter(|c| c.ended.is_none())
        .map(|c| c.project.as_str())
        .collect();
    names.sort();
    names.dedup();
    let freed = |cards: &[&Card]| {
        let mut all: Vec<&str> = cards
            .iter()
            .flat_map(|c| c.frees.iter().map(String::as_str))
            .collect();
        all.sort();
        all.dedup();
        all.len()
    };
    names
        .into_iter()
        .map(|p| {
            let of = |lane: Lane| -> Vec<&Card> {
                s.lane(lane)
                    .into_iter()
                    .filter(|c| c.project == p)
                    .collect()
            };
            let (ready, doing, yours) = (of(Lane::Ready), of(Lane::Doing), of(Lane::Yours));
            let (decisions, hands): (Vec<&Card>, Vec<&Card>) =
                yours.iter().partition(|c| c.decision);
            let free_hands: Vec<&Card> = hands.iter().filter(|c| !c.blocked).copied().collect();
            let run = doing.iter().find(|c| running(c));
            let picks: Vec<Pick> = decisions
                .iter()
                .filter_map(|c| {
                    Some(Pick {
                        uuid: c.uuid.clone(),
                        option: c.pick.clone()?,
                    })
                })
                .collect();
            let (verdict, lead, frees) = if !decisions.is_empty() && picks.len() == decisions.len()
            {
                (
                    Verdict::Picks,
                    decisions.first().copied(),
                    freed(&decisions),
                )
            } else if let Some(c) = run {
                (Verdict::Running, Some(*c), 0)
            } else if !ready.is_empty() {
                (Verdict::Send, ready.first().copied(), freed(&ready))
            } else if !decisions.is_empty() {
                (Verdict::Call, decisions.first().copied(), freed(&decisions))
            } else if !free_hands.is_empty() {
                (
                    Verdict::Hands,
                    free_hands.first().copied(),
                    freed(&free_hands),
                )
            } else {
                (Verdict::Waiting, None, 0)
            };
            ProjectGlance {
                project: p.to_string(),
                verdict,
                ready: ready.len(),
                doing: doing.len(),
                decisions: decisions.len(),
                hands: hands.len(),
                held: of(Lane::Held).len(),
                parked: of(Lane::Parked).len(),
                lead: lead.map(|c| c.uuid.clone()),
                frees,
                running: run.is_some(),
                who: run
                    .and_then(|c| c.hold.as_ref())
                    .map(|h| h.who.clone())
                    .filter(|w| !w.is_empty()),
                picks,
                heads_ups: s
                    .cards
                    .iter()
                    .filter(|c| c.project == p)
                    .map(|c| c.heads_ups.len())
                    .sum(),
                trusted: s.pulse.projects.iter().any(|x| x.name == p && x.trusted()),
            }
        })
        .collect()
}

/// Commit ids in a visit: hex words of 7 to 12 characters. A word of digits
/// only counts unless it reads as a date.
pub fn shas(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        let n = word.len();
        if !(7..=12).contains(&n) || !word.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if word.bytes().any(|b| b.is_ascii_uppercase()) {
            continue;
        }
        let digits = word.bytes().filter(u8::is_ascii_digit).count();
        let dated = n == 8 && (word.starts_with("19") || word.starts_with("20"));
        if digits == 0 || (digits == n && (dated || n > 8)) {
            continue;
        }
        if !out.iter().any(|s| s == word) {
            out.push(word.to_string());
        }
    }
    out
}

/// True when a visit opens with the user's name: "Nate: ...", "Nate chose ...".
pub fn is_ruling(text: &str, you: &str) -> bool {
    let (t, y) = (text.trim_start(), you.trim());
    !y.is_empty()
        && t.len() > y.len()
        && t.is_char_boundary(y.len())
        && t[..y.len()].eq_ignore_ascii_case(y)
        && t[y.len()..].starts_with(|c: char| c.is_whitespace() || matches!(c, ':' | ',' | '('))
}

/// How far back the log and the closed cards reach.
pub const RECENT: i64 = 7 * DAY;
const LOG_CAP: usize = 2_000;

/// Builds the snapshot. `notes` holds the uuids that have a note file.
pub fn build(
    tasks: &[Task],
    notes: &HashSet<String>,
    rules: &Rules,
    now: i64,
    zone: Zone,
) -> Snapshot {
    let by: HashMap<&str, &Task> = tasks.iter().map(|t| (t.uuid.as_str(), t)).collect();
    let open = |u: &str| by.get(u).is_some_and(|t| t.open());

    // Who waits on whom, among open tasks.
    let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
    for t in tasks.iter().filter(|t| t.open()) {
        for d in t.depends.iter().filter(|d| open(d)) {
            dependents.entry(d.as_str()).or_default().push(&t.uuid);
        }
    }
    let frees = |uuid: &str| -> Vec<String> {
        let mut seen: Vec<&str> = Vec::new();
        let mut stack = vec![uuid];
        while let Some(u) = stack.pop() {
            for v in dependents.get(u).into_iter().flatten() {
                if !seen.contains(v) {
                    seen.push(v);
                    stack.push(v);
                }
            }
        }
        seen.into_iter().map(String::from).collect()
    };

    let today = zone.day(now);
    let today_start = zone.day_start(today);
    let mut cards = Vec::new();
    let mut log = Vec::new();
    for t in tasks {
        let recent_end = t.end.is_some_and(|e| e >= now - RECENT);
        let lane = match t.status {
            Status::Pending | Status::Waiting => {
                let waits = t.depends.iter().any(|d| open(d));
                if t.start.is_some() {
                    Lane::Doing
                } else if t.status == Status::Waiting || t.wait.is_some_and(|w| w > now) {
                    Lane::Parked
                } else if rules.yours(t) {
                    Lane::Yours
                } else if waits {
                    Lane::Held
                } else {
                    Lane::Ready
                }
            }
            // A dropped card sits with the finished ones, marked by its
            // outcome, so the day's closes read in one place.
            Status::Completed | Status::Deleted if t.end.is_some_and(|e| e >= today_start) => {
                Lane::Done
            }
            Status::Completed | Status::Deleted if recent_end => Lane::Past,
            _ => continue,
        };
        let project = t.project.clone().unwrap_or_default();
        let visits: Vec<Visit> = t
            .annotations
            .iter()
            .map(|a| Visit {
                at: a.entry,
                text: a.description.clone(),
                shas: shas(&a.description),
            })
            .collect();
        for v in visits.iter().filter(|v| v.at >= now - RECENT) {
            log.push(Event {
                at: v.at,
                uuid: t.uuid.clone(),
                title: t.description.clone(),
                project: project.clone(),
                kind: if is_ruling(&v.text, rules.you()) {
                    Kind::Ruling
                } else {
                    Kind::Visit
                },
                text: v.text.clone(),
                shas: v.shas.clone(),
                outcome: None,
            });
        }
        let outcome = Outcome::of(t);
        if let (Some(o), Some(end), true) = (outcome, t.end, recent_end) {
            let text = match (o, t.dupof.as_deref().and_then(|u| by.get(u))) {
                (Outcome::Duplicate, Some(other)) => other.description.clone(),
                _ => String::new(),
            };
            log.push(Event {
                at: end,
                uuid: t.uuid.clone(),
                title: t.description.clone(),
                project: project.clone(),
                kind: if o.dropped() {
                    Kind::Dropped
                } else {
                    Kind::Done
                },
                text,
                shas: vec![],
                outcome: Some(o),
            });
        }
        if t.entry >= now - RECENT {
            log.push(Event {
                at: t.entry,
                uuid: t.uuid.clone(),
                title: t.description.clone(),
                project: project.clone(),
                kind: Kind::Added,
                text: String::new(),
                shas: vec![],
                outcome: None,
            });
        }
        let mut activity = vec![0u16; 14];
        for v in &visits {
            let back = today - zone.day(v.at);
            if (0..14).contains(&back) {
                activity[13 - back as usize] += 1;
            }
        }
        cards.push(Card {
            uuid: t.uuid.clone(),
            title: t.description.clone(),
            project,
            priority: t
                .priority
                .as_deref()
                .and_then(|p| p.chars().next())
                .unwrap_or(' '),
            tags: t
                .tags
                .iter()
                .filter(|g| {
                    !rules.hands.contains(g)
                        && **g != rules.decision
                        && **g != rules.alarm
                        && **g != rules.heads_up
                })
                .cloned()
                .collect(),
            yours: rules.yours(t),
            decision: t.has_tag(&rules.decision),
            alarm: t.has_tag(&rules.alarm),
            blocked: t.open() && t.depends.iter().any(|d| open(d)),
            lane,
            entry: t.entry,
            started: t.start,
            ended: t.end,
            outcome,
            dup_of: t
                .dupof
                .clone()
                .filter(|_| outcome == Some(Outcome::Duplicate)),
            urgency: t.urgency,
            reference: t.reference.clone(),
            has_note: notes.contains(&t.uuid),
            visits,
            frees: if t.open() { frees(&t.uuid) } else { vec![] },
            waits_on: t.depends.iter().filter(|d| open(d)).cloned().collect(),
            activity,
            hold: None,
            pick: None,
            left_open: false,
            flagged: t.has_tag(&rules.heads_up),
            heads_ups: Vec::new(),
            why: None,
            checks: None,
        });
    }
    // Newest first; within one second, a close reads above its visit.
    let closing = |k: Kind| matches!(k, Kind::Done | Kind::Dropped);
    log.sort_by(|a, b| b.at.cmp(&a.at).then(closing(b.kind).cmp(&closing(a.kind))));
    log.truncate(LOG_CAP);

    Snapshot {
        now,
        offset: zone.offset(now),
        you: rules.you().to_string(),
        lines: crate::lines::build(tasks, rules, now),
        pulse: crate::pulse::build(tasks, &cards, rules, now, zone),
        cards,
        log,
        error: None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::clock::HOUR;
    use crate::task::Annotation;

    pub fn task(uuid: &str, title: &str) -> Task {
        Task {
            uuid: uuid.into(),
            description: title.into(),
            status: Status::Pending,
            project: Some("storefront".into()),
            priority: Some("M".into()),
            tags: vec![],
            depends: vec![],
            annotations: vec![],
            entry: NOW - 3 * DAY,
            start: None,
            end: None,
            modified: None,
            wait: None,
            due: None,
            urgency: 5.0,
            reference: None,
            resolution: None,
            dupof: None,
        }
    }

    /// 2026-11-18 15:00 UTC, a Wednesday.
    pub const NOW: i64 = 1_795_014_000;

    fn world() -> Vec<Task> {
        let mut playtest = task("play", "Playtest the cart");
        playtest.tags = vec!["me".into()];
        playtest.priority = Some("H".into());
        let mut build = task("build", "Build the receipt");
        build.depends = vec!["play".into()];
        let mut ship = task("ship", "Ship the receipt");
        ship.depends = vec!["build".into(), "old".into()];
        let mut doing = task("doing", "Wire the cart");
        doing.start = Some(NOW - HOUR);
        doing.annotations = vec![
            Annotation {
                entry: NOW - 1800,
                description: "split the loader; parser next (a1b2c3d)".into(),
            },
            Annotation {
                entry: NOW - 600,
                description: "Me: keep the old parser".into(),
            },
        ];
        let mut parked = task("parked", "Someday");
        parked.wait = Some(NOW + 400 * DAY);
        let mut old = task("old", "Draw the cart");
        old.status = Status::Completed;
        old.end = Some(NOW - 2 * HOUR);
        let mut gone = task("gone", "Dropped");
        gone.status = Status::Deleted;
        gone.end = Some(NOW - HOUR);
        gone.resolution = Some("wont".into());
        let mut twin = task("twin", "Draw the cart again");
        twin.status = Status::Deleted;
        twin.end = Some(NOW - 3 * HOUR);
        twin.resolution = Some("duplicate".into());
        twin.dupof = Some("old".into());
        let mut lost = task("lost", "Deleted by hand");
        lost.status = Status::Deleted;
        lost.end = Some(NOW - 30 * HOUR);
        let mut ancient = task("ancient", "Dropped long ago");
        ancient.status = Status::Deleted;
        ancient.end = Some(NOW - 30 * DAY);
        let mut decide = task("decide", "Pick the font");
        decide.tags = vec!["decision".into()];
        vec![
            playtest,
            build,
            ship,
            doing,
            parked,
            old,
            gone,
            twin,
            lost,
            ancient,
            decide,
            task("free", "Fix a typo"),
        ]
    }

    fn snap() -> Snapshot {
        let notes = HashSet::from(["play".to_string()]);
        build(&world(), &notes, &Rules::default(), NOW, Zone::Fixed(0))
    }

    #[test]
    fn lanes() {
        let s = snap();
        let lane = |u: &str| s.card(u).map(|c| c.lane);
        assert_eq!(lane("play"), Some(Lane::Yours));
        assert_eq!(lane("decide"), Some(Lane::Yours));
        assert_eq!(lane("build"), Some(Lane::Held));
        assert_eq!(lane("ship"), Some(Lane::Held));
        assert_eq!(lane("doing"), Some(Lane::Doing));
        assert_eq!(lane("parked"), Some(Lane::Parked));
        assert_eq!(lane("old"), Some(Lane::Done));
        assert_eq!(lane("free"), Some(Lane::Ready));
        assert_eq!(
            lane("gone"),
            Some(Lane::Done),
            "a drop sits with the day's closes"
        );
        assert_eq!(lane("lost"), Some(Lane::Past));
        assert_eq!(
            lane("ancient"),
            None,
            "only the last week's closes have cards"
        );
    }

    #[test]
    fn a_closed_card_says_how_it_ended() {
        let s = snap();
        let outcome = |u: &str| s.card(u).and_then(|c| c.outcome);
        assert_eq!(outcome("old"), Some(Outcome::Done));
        assert_eq!(outcome("gone"), Some(Outcome::Wont));
        assert_eq!(outcome("twin"), Some(Outcome::Duplicate));
        assert_eq!(
            outcome("lost"),
            Some(Outcome::Dropped),
            "no reason recorded"
        );
        assert_eq!(outcome("free"), None);
        assert_eq!(s.card("twin").unwrap().dup_of.as_deref(), Some("old"));
        let twin = s.log.iter().find(|e| e.uuid == "twin").unwrap();
        assert_eq!(
            (twin.kind, twin.outcome, twin.text.as_str()),
            (Kind::Dropped, Some(Outcome::Duplicate), "Draw the cart")
        );
        // A resolution that isn't a reason reads as a plain drop.
        let mut odd = task("odd", "Odd");
        odd.status = Status::Deleted;
        odd.resolution = Some("done".into());
        assert_eq!(Outcome::of(&odd), Some(Outcome::Dropped));
        assert_eq!(Outcome::of(&task("open", "Open")), None);
    }

    #[test]
    fn what_a_card_frees_runs_down_the_line() {
        let s = snap();
        let play = s.card("play").unwrap();
        assert_eq!(play.frees.len(), 2, "the build and the ship behind it");
        assert!(play.has_note && play.yours && !play.blocked);
        let ship = s.card("ship").unwrap();
        assert_eq!(
            ship.waits_on,
            ["build"],
            "a finished dependency no longer holds it"
        );
        // Yours sorts by what it frees.
        assert_eq!(s.lane(Lane::Yours)[0].uuid, "play");
    }

    #[test]
    fn the_log_is_newest_first_and_knows_rulings() {
        let s = snap();
        let doing: Vec<&Event> = s.log.iter().filter(|e| e.uuid == "doing").collect();
        assert_eq!(doing[0].kind, Kind::Ruling);
        assert_eq!(doing[1].kind, Kind::Visit);
        assert_eq!(doing[1].shas, ["a1b2c3d"]);
        assert!(s.log.windows(2).all(|w| w[0].at >= w[1].at));
        assert!(
            s.log
                .iter()
                .any(|e| e.uuid == "old" && e.kind == Kind::Done)
        );
        assert_eq!(s.card("doing").unwrap().activity[13], 2);
    }

    /// A small list per project, each built to land on one verdict.
    fn roster_world() -> Vec<Task> {
        let at = |p: &str, mut t: Task| {
            t.project = Some(p.into());
            t
        };
        let mut run = at("moon", task("run", "Bake the lightmaps"));
        run.start = Some(NOW - HOUR);
        let mut moon_ready = at("moon", task("moon-ready", "Trim the fog"));
        moon_ready.urgency = 9.0;
        let send_a = at("ledger", task("send-a", "Retry webhooks"));
        let mut send_b = at("ledger", task("send-b", "Page the export"));
        send_b.urgency = 7.0;
        let mut send_c = at("ledger", task("send-c", "Backfill history"));
        send_c.depends = vec!["send-a".into()];
        let mut ask = at("atlas", task("ask", "Choose the tiles"));
        ask.tags = vec!["decision".into()];
        let mut tile = at("atlas", task("tile", "Tile the coast"));
        tile.depends = vec!["ask".into()];
        let mut try_it = at("droid", task("try", "Try the gesture"));
        try_it.tags = vec!["me".into()];
        let mut later = at("droid", task("later", "Ship it"));
        later.tags = vec!["me".into()];
        later.depends = vec!["try".into()];
        let mut park = at("home", task("park", "Renew the cert"));
        park.wait = Some(NOW + 3 * DAY);
        let mut blocked = at("home", task("blocked", "Test the backup"));
        blocked.tags = vec!["me".into()];
        blocked.depends = vec!["park".into()];
        let mut mine = at("docs", task("mine", "Reword the intro"));
        mine.start = Some(NOW - HOUR);
        mine.tags = vec!["me".into()];
        let docs_ready = at("docs", task("docs-ready", "Fix anchors"));
        vec![
            run, moon_ready, send_a, send_b, send_c, ask, tile, try_it, later, park, blocked, mine,
            docs_ready,
        ]
    }

    #[test]
    fn each_project_gets_the_first_verdict_that_fits() {
        let mut s = build(
            &roster_world(),
            &HashSet::new(),
            &Rules::default(),
            NOW,
            Zone::Fixed(0),
        );
        let g = glance(&s);
        let of = |g: &[ProjectGlance], p: &str| g.iter().find(|x| x.project == p).unwrap().clone();
        let names: Vec<&str> = g.iter().map(|x| x.project.as_str()).collect();
        assert_eq!(names, ["atlas", "docs", "droid", "home", "ledger", "moon"]);

        let moon = of(&g, "moon");
        assert_eq!(
            (moon.verdict, moon.lead.as_deref(), moon.ready, moon.doing),
            (Verdict::Running, Some("run"), 1, 1),
            "a started card runs the project even with ready work behind it"
        );
        let ledger = of(&g, "ledger");
        assert_eq!(
            (ledger.verdict, ledger.lead.as_deref(), ledger.frees),
            (Verdict::Send, Some("send-b"), 1),
            "the most urgent ready card leads, and the ready cards free the held one"
        );
        assert_eq!((ledger.ready, ledger.held, ledger.open()), (2, 1, 3));
        let atlas = of(&g, "atlas");
        assert_eq!(
            (atlas.verdict, atlas.lead.as_deref(), atlas.frees),
            (Verdict::Call, Some("ask"), 1)
        );
        let droid = of(&g, "droid");
        assert_eq!(
            (droid.verdict, droid.lead.as_deref(), droid.hands),
            (Verdict::Hands, Some("try"), 2),
            "the blocked hands card is counted but does not lead"
        );
        let home = of(&g, "home");
        assert_eq!(
            (home.verdict, home.lead, home.parked, home.hands),
            (Verdict::Waiting, None, 1, 1),
            "a hands card that cannot start yet needs nothing now"
        );
        assert_eq!(
            of(&g, "docs").verdict,
            Verdict::Send,
            "a card the user started leaves the project free for an agent"
        );

        // A pick on every decision makes it one click, even ahead of a
        // running session; a decision without one is still the user's call.
        let mut picked = s.clone();
        picked
            .cards
            .iter_mut()
            .find(|c| c.uuid == "ask")
            .unwrap()
            .pick = Some("Mapbox".into());
        let atlas = of(&glance(&picked), "atlas");
        assert_eq!(
            (
                atlas.verdict,
                atlas.picks.len(),
                atlas.picks[0].option.as_str()
            ),
            (Verdict::Picks, 1, "Mapbox")
        );
        let mut both = roster_world();
        let mut ask2 = task("ask2", "Name the tiles");
        ask2.project = Some("moon".into());
        ask2.tags = vec!["decision".into()];
        both.push(ask2);
        let mut b = build(
            &both,
            &HashSet::new(),
            &Rules::default(),
            NOW,
            Zone::Fixed(0),
        );
        b.cards.iter_mut().find(|c| c.uuid == "ask2").unwrap().pick = Some("Coast".into());
        assert_eq!(of(&glance(&b), "moon").verdict, Verdict::Picks);

        // A session that is gone no longer runs the project.
        let stale = crate::claim::Hold {
            person: false,
            state: crate::claim::HoldState::Stale,
            who: "claude in moon (main)".into(),
            session: String::new(),
        };
        s.cards.iter_mut().find(|c| c.uuid == "run").unwrap().hold = Some(stale);
        assert_eq!(of(&glance(&s), "moon").verdict, Verdict::Send);
        let held = crate::claim::Hold {
            person: false,
            state: crate::claim::HoldState::Held,
            ..s.card("run").unwrap().hold.clone().unwrap()
        };
        s.cards.iter_mut().find(|c| c.uuid == "run").unwrap().hold = Some(held);
        assert_eq!(
            of(&glance(&s), "moon").who.as_deref(),
            Some("claude in moon (main)")
        );
    }

    #[test]
    fn a_decision_carries_its_pick_from_the_note() {
        let mut s = build(
            &roster_world(),
            &HashSet::from(["ask".to_string()]),
            &Rules::default(),
            NOW,
            Zone::Fixed(0),
        );
        read_choices(&mut s, |_| {
            Some("## Options\n\n- Mapbox (pick)\n- Self-host\n\nWhy: no servers to run.\n".into())
        });
        assert_eq!(s.card("ask").unwrap().pick.as_deref(), Some("Mapbox"));
        assert!(!s.card("ask").unwrap().left_open);
        read_choices(&mut s, |_| {
            Some("## Options\n\n- A\n- B\n\nOpen: taste\n".into())
        });
        let ask = s.card("ask").unwrap();
        assert_eq!((ask.pick.as_deref(), ask.left_open), (None, true));
    }

    #[test]
    fn commit_ids() {
        assert_eq!(
            shas("committed as 23922946, 13b995e5 after 2058 tests"),
            ["23922946", "13b995e5"]
        );
        assert_eq!(
            shas("built 5201bd7..b235eeb on 20261109"),
            ["5201bd7", "b235eeb"]
        );
        assert!(shas("decade of defaced facades, 1234567890").is_empty());
    }

    #[test]
    fn rulings() {
        assert!(is_ruling("Nate: full game $5", "nate"));
        assert!(is_ruling("Nate chose map-binding", "nate"));
        assert!(!is_ruling("Nate's laptop failed", "nate"));
        assert!(!is_ruling("Nathan wrote in", "nate"));
        assert!(!is_ruling("re-scoped with Nate", "nate"));
        assert!(!is_ruling("Nate", "nate"));
    }
}
