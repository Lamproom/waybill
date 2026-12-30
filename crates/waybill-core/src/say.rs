//! What the user can say to the list, from any screen: the actions a card
//! offers, the plain words of the `/` line, what a drop on a lane means and
//! the one function that carries an action out. The board, the drawer and
//! `waybill serve` (the phone) all call these, so a new word or a new
//! button is added here once.

use crate::act::{self, Change, NewTask};
use crate::agent::{self, Desk};
use crate::claim;
use crate::clock;
use crate::model::{Card, Lane, Outcome};
use serde::Serialize;
use std::path::Path;

/// The six views, in the order of their keys (`0` for Now, `1`-`5` for the rest).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Now,
    Board,
    Desk,
    Lines,
    Log,
    Pulse,
}

impl View {
    pub const ALL: [View; 6] = [
        View::Now,
        View::Board,
        View::Desk,
        View::Lines,
        View::Log,
        View::Pulse,
    ];

    pub fn name(self) -> &'static str {
        match self {
            View::Now => "Now",
            View::Board => "Board",
            View::Desk => "Desk",
            View::Lines => "Lines",
            View::Log => "Log",
            View::Pulse => "Pulse",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            View::Now => "now",
            View::Board => "board",
            View::Desk => "desk",
            View::Lines => "lines",
            View::Log => "log",
            View::Pulse => "pulse",
        }
    }

    /// The one question the view answers.
    pub fn question(self) -> &'static str {
        match self {
            View::Now => "What should I do right now?",
            View::Board => "Where is everything right now?",
            View::Desk => "What is waiting on me, and what does it free?",
            View::Lines => "What has to happen in what order?",
            View::Log => "What happened while I was away?",
            View::Pulse => "How is the work flowing?",
        }
    }

    pub fn parse(s: &str) -> Option<View> {
        View::ALL.into_iter().find(|t| t.id() == s)
    }

    pub fn index(self) -> usize {
        View::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Start(String),
    Stop(String),
    /// Finish, with an optional closing line.
    Done(String, String),
    /// Close without doing it, for a reason, with an optional closing
    /// line. A duplicate names the card that covers it (`of`, a uuid or
    /// its start).
    Drop {
        uuid: String,
        outcome: Outcome,
        of: Option<String>,
        text: String,
    },
    Visit(String, String),
    Priority(String, char),
    /// Put the task on the user's desk, or hand it to the agents.
    Hands(String, bool),
    /// Hide until a date; an empty date shows it again.
    Park(String, String),
    /// The user's ruling on a decision.
    Rule(String, String),
    /// Keep every heads-up waiting on the card.
    Keep(String),
    /// Overturn the heads-up that offers this option, and file the rework.
    Overturn(String, String),
    /// Save a note edited from `base`, what it said when it was opened.
    SaveNote {
        uuid: String,
        text: String,
        base: String,
    },
    Add {
        new: NewTask,
        note: String,
        /// Tag the new task for the user's hands.
        mine: bool,
    },
}

/// The user's words carry the user's name, as agents write them.
fn signed(desk: &Desk, text: &str) -> String {
    let you = desk.you();
    if crate::model::is_ruling(text, &you) {
        text.trim().to_string()
    } else {
        format!("{you}: {}", text.trim())
    }
}

fn notes(desk: &Desk) -> anyhow::Result<&Path> {
    desk.notes
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("there is no notes folder"))
}

/// Runs one action and says what happened.
pub fn perform(desk: &Desk, action: Action, now: i64) -> anyhow::Result<String> {
    let cfg = &desk.cfg;
    let _one = desk.lock()?;
    // What the user pressed may be a minute old: these act on an open card
    // only, as it stands now.
    let open = |uuid: &str| -> anyhow::Result<Card> {
        let snap = desk.snapshot_light(now)?;
        agent::open_card(&snap, uuid).cloned()
    };
    Ok(match action {
        Action::Start(uuid) => {
            let c = open(&uuid)?;
            if c.lane == Lane::Doing {
                anyhow::bail!("{:?} is already started", c.title);
            }
            act::start(cfg, &uuid)?;
            claim::take_as(&uuid, &format!("{}, at the board", desk.you()), now);
            "Started".into()
        }
        Action::Stop(uuid) => {
            let c = open(&uuid)?;
            if c.lane != Lane::Doing {
                anyhow::bail!("{:?} is not started", c.title);
            }
            act::stop(cfg, &uuid)?;
            claim::remove(&uuid);
            "Stopped".into()
        }
        Action::Done(uuid, text) => {
            let closed = agent::done(
                desk,
                &uuid,
                Some(&text)
                    .filter(|t| !t.trim().is_empty())
                    .map(|t| signed(desk, t))
                    .as_deref(),
                now,
            )?;
            match closed.freed.len() {
                0 => "Finished".into(),
                1 => format!("Finished. That frees: {}", closed.freed[0].title),
                n => format!("Finished. That frees {n} tasks"),
            }
        }
        Action::Drop {
            uuid,
            outcome,
            of,
            text,
        } => {
            let d = agent::drop(
                desk,
                &uuid,
                outcome,
                of.as_deref(),
                Some(&text)
                    .filter(|t| !t.trim().is_empty())
                    .map(|t| signed(desk, t))
                    .as_deref(),
                now,
            )?;
            let how = outcome.name().to_lowercase();
            match d.freed.len() {
                0 => format!("Dropped as {how}"),
                1 => format!("Dropped as {how}. That frees: {}", d.freed[0].title),
                n => format!("Dropped as {how}. That frees {n} tasks"),
            }
        }
        Action::Visit(uuid, text) => {
            act::annotate(cfg, &uuid, &signed(desk, &text))?;
            claim::touch(&uuid, now);
            "Visit logged".into()
        }
        Action::Priority(uuid, p) => {
            open(&uuid)?;
            act::modify(cfg, &uuid, &[Change::Priority(p)])?;
            format!(
                "Priority {}",
                if p == ' ' {
                    "cleared".to_string()
                } else {
                    p.to_string()
                }
            )
        }
        Action::Hands(uuid, mine) => {
            let c = open(&uuid)?;
            let mut changes: Vec<Change> = if mine {
                cfg.tags
                    .hands
                    .first()
                    .cloned()
                    .map(Change::AddTag)
                    .into_iter()
                    .collect()
            } else {
                cfg.tags
                    .hands
                    .iter()
                    .cloned()
                    .map(Change::DropTag)
                    .collect()
            };
            // A decision is the user's whatever its hands tags say, so
            // handing one over leaves the choice to the agents.
            let undecided = !mine && c.decision;
            if undecided {
                changes.push(Change::DropTag(cfg.tags.decision.clone()));
            }
            act::modify(cfg, &uuid, &changes)?;
            if undecided {
                act::annotate(
                    cfg,
                    &uuid,
                    &format!("{}: no ruling; decide it yourselves", desk.you()),
                )?;
            }
            match (mine, undecided) {
                (true, _) => "It is on your desk",
                (_, true) => "Handed to the agents, with the decision",
                _ => "Handed to the agents",
            }
            .into()
        }
        Action::Park(uuid, until) => {
            open(&uuid)?;
            act::later(cfg, &until)?;
            act::modify(cfg, &uuid, &[Change::Wait(until.clone())])?;
            if until.is_empty() {
                "Back on the board".into()
            } else {
                format!("Parked until {until}")
            }
        }
        Action::Rule(uuid, choice) => {
            agent::rule(desk, &uuid, &choice, now)?;
            format!("Ruled: {}", choice.trim())
        }
        Action::Keep(uuid) => {
            agent::keep(desk, &uuid, now)?;
            "Kept the picks".into()
        }
        Action::Overturn(uuid, option) => {
            let o = agent::overturn(desk, &uuid, &option, now)?;
            format!("Overturned: {}. Filed: {}", o.now, o.follow_up.title)
        }
        Action::SaveNote { uuid, text, base } => {
            if act::save_note(notes(desk)?, &uuid, &text, &base)? {
                "Note saved, with what was added while you wrote".into()
            } else {
                "Note saved".into()
            }
        }
        Action::Add {
            mut new,
            note,
            mine,
        } => {
            if mine && let Some(tag) = cfg.tags.hands.first() {
                new.tags.push(tag.clone());
            }
            if let Some(p) = &new.project {
                act::project_word(p)?;
            }
            let uuid = act::add(cfg, &new)?;
            if !note.trim().is_empty() {
                act::write_note(notes(desk)?, &uuid, &agent::headed(&new.title, &note))?;
            }
            format!("Added: {}", new.title.trim())
        }
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Do(Action),
    View(View),
    /// Open the new-task form with this title.
    New(String),
}

/// The date in "until friday", "5 january", "in 3 days" or "2027-01-05
/// 10:00", as the one word Taskwarrior takes. `today` is the user's day: a
/// month without a year is the next one to come. `None` for words that are
/// not a date it can be sure of, rather than a part of them.
fn until(text: &str, today: i64) -> Option<String> {
    let lower = text.to_lowercase().replace(',', " ");
    let mut words: Vec<&str> = lower.split_whitespace().collect();
    while words
        .first()
        .is_some_and(|w| matches!(*w, "until" | "till" | "for" | "in" | "on"))
    {
        words.remove(0);
    }
    let digits = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit());
    let day = |w: &str| -> Option<i64> {
        let n = ["st", "nd", "rd", "th"]
            .iter()
            .find_map(|end| w.strip_suffix(end))
            .unwrap_or(w);
        (digits(n) && n.len() <= 2).then(|| n.parse().ok())?
    };
    let month = |w: &str| -> Option<i64> {
        const NAMES: [&str; 12] = [
            "january",
            "february",
            "march",
            "april",
            "may",
            "june",
            "july",
            "august",
            "september",
            "october",
            "november",
            "december",
        ];
        let w = if w == "sept" { "sep" } else { w };
        let at = NAMES
            .iter()
            .position(|n| w == *n || (w.len() == 3 && n.starts_with(w)))?;
        Some(at as i64 + 1)
    };
    let dated = |y: i64, m: i64, d: i64| -> Option<String> {
        let real = clock::civil_from_days(clock::days_from_civil(y, m, d)) == (y, m, d);
        real.then(|| format!("{y:04}-{m:02}-{d:02}"))
    };
    match words.as_slice() {
        [one] => Some(one.to_string()),
        [n, unit]
            if digits(n)
                && matches!(
                    unit.trim_end_matches('s'),
                    "min" | "minute" | "hour" | "day" | "week" | "month" | "year"
                ) =>
        {
            Some(format!("{n}{unit}"))
        }
        [date, time]
            if date.len() == 10
                && clock::parse_stamp(&format!("{}T000000Z", date.replace('-', ""))).is_some()
                && time.split_once(':').is_some_and(|(h, m)| {
                    digits(h) && digits(m) && h.len() <= 2 && m.len() == 2
                }) =>
        {
            Some(format!("{date}T{time:0>5}"))
        }
        [a, b, rest @ ..] if rest.len() <= 1 => {
            let (d, m) = match (day(a), month(b), month(a), day(b)) {
                (Some(d), Some(m), _, _) | (_, _, Some(m), Some(d)) => (d, m),
                _ => return None,
            };
            if let [y] = rest {
                return (digits(y) && y.len() == 4)
                    .then(|| dated(y.parse().ok()?, m, d))
                    .flatten();
            }
            let year = clock::civil_from_days(today).0;
            // February 29 can be some years off.
            (year..=year + 8)
                .filter(|&y| clock::days_from_civil(y, m, d) > today)
                .find_map(|y| dated(y, m, d))
        }
        _ => None,
    }
}

/// What `text` means for the open card `uuid`, with the words to show for
/// it. `None` when it is not a command (it is then a search).
pub fn parse(text: &str, uuid: Option<&str>) -> Option<(Command, String)> {
    let text = text.trim();
    let lower = text.to_lowercase();
    // Lowering can change how long a word is, so it is split first.
    let (word, rest) = match text.split_once(char::is_whitespace) {
        Some((w, rest)) => (w.to_lowercase(), rest.trim()),
        None => (lower.clone(), ""),
    };
    let word = word.as_str();
    if let Some(view) = View::parse(&lower) {
        return Some((Command::View(view), format!("Go to {}", view.name())));
    }
    if matches!(word, "new" | "add") && !rest.is_empty() {
        return Some((Command::New(rest.to_string()), format!("New task: {rest}")));
    }
    let uuid = uuid?.to_string();
    let act = |a: Action, say: &str| Some((Command::Do(a), say.to_string()));
    match lower.as_str() {
        "start" => return act(Action::Start(uuid), "Start it"),
        "stop" => return act(Action::Stop(uuid), "Stop it"),
        "h" | "high" | "high priority" => {
            return act(Action::Priority(uuid, 'H'), "Set priority high");
        }
        "m" | "medium" | "medium priority" | "normal" => {
            return act(Action::Priority(uuid, 'M'), "Set priority medium");
        }
        "l" | "low" | "low priority" | "someday maybe" => {
            return act(Action::Priority(uuid, 'L'), "Set priority low");
        }
        "mine" | "take" | "take it" | "needs me" => {
            return act(Action::Hands(uuid, true), "Put it on your desk");
        }
        "agent" | "agents" | "hand to agent" | "hand to agents" | "hand off" => {
            return act(Action::Hands(uuid, false), "Hand it to the agents");
        }
        "keep" | "keep it" | "keep picks" | "keep the picks" | "fine" | "looks fine" => {
            return act(Action::Keep(uuid), "Keep the picks");
        }
        "park" | "someday" => {
            return act(
                Action::Park(uuid, "someday".into()),
                "Park it until someday",
            );
        }
        "unpark" | "show" | "wake" => {
            return act(
                Action::Park(uuid, String::new()),
                "Put it back on the board",
            );
        }
        _ => {}
    }
    if let Some(found) = drop_words(text, &uuid) {
        return Some(found);
    }
    match word {
        "done" | "finish" => Some((
            Command::Do(Action::Done(uuid, rest.to_string())),
            if rest.is_empty() {
                "Finish it".to_string()
            } else {
                format!("Finish it: {rest}")
            },
        )),
        "visit" | "log" | "say" if !rest.is_empty() => Some((
            Command::Do(Action::Visit(uuid, rest.to_string())),
            format!("Log a visit: {rest}"),
        )),
        "overturn" | "instead" if !rest.is_empty() => Some((
            Command::Do(Action::Overturn(uuid, rest.to_string())),
            format!("Overturn: use {rest}"),
        )),
        "rule" | "decide" if !rest.is_empty() => Some((
            Command::Do(Action::Rule(uuid, rest.to_string())),
            format!("Rule: {rest}"),
        )),
        "wait" | "park" => {
            let date = until(rest, clock::Zone::Local.day(clock::now()))?;
            Some((
                Command::Do(Action::Park(uuid, date.clone())),
                format!("Park it until {date}"),
            ))
        }
        _ => None,
    }
}

/// "drop wont <line>", "won't do <line>", "invalid <line>", "duplicate of
/// <id> <line>" and the like: a drop needs its reason, and a duplicate the
/// card that covers it.
fn drop_words(text: &str, uuid: &str) -> Option<(Command, String)> {
    let mut words: Vec<&str> = text.split_whitespace().collect();
    let lower = |w: &str| {
        w.to_lowercase()
            .replace(['\u{2019}', '\''], "")
            .trim_end_matches([':', ','])
            .to_string()
    };
    if words.first().is_some_and(|w| lower(w) == "drop") {
        words.remove(0);
    }
    let first = lower(words.first()?);
    let (outcome, used) = match first.as_str() {
        "wont" if words.get(1).is_some_and(|w| lower(w) == "do") => (Outcome::Wont, 2),
        "wont" | "wontdo" => (Outcome::Wont, 1),
        "invalid" => (Outcome::Invalid, 1),
        "duplicate" | "dup" | "dupe" => (Outcome::Duplicate, 1),
        _ => return None,
    };
    words.drain(..used);
    let mut of = None;
    if outcome == Outcome::Duplicate {
        if words.first().is_some_and(|w| lower(w) == "of") {
            words.remove(0);
        }
        let id = words.first().map(|w| lower(w))?;
        if id.len() < 6 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return None;
        }
        of = Some(id);
        words.remove(0);
    }
    let rest = words.join(" ");
    let say = match (&of, rest.is_empty()) {
        (Some(id), _) => format!("Drop it as a duplicate of {id}"),
        (None, true) => format!("Drop it: {}", outcome.name().to_lowercase()),
        (None, false) => format!("Drop it: {}, {rest}", outcome.name().to_lowercase()),
    };
    Some((
        Command::Do(Action::Drop {
            uuid: uuid.to_string(),
            outcome,
            of,
            text: rest,
        }),
        say,
    ))
}

/// How well `text` matches a card: lower is better, `None` is no match.
/// Every word must appear somewhere in the title, project, tags or uuid.
pub fn score(text: &str, title: &str, project: &str, tags: &[String], uuid: &str) -> Option<usize> {
    let hay_title = title.to_lowercase();
    let mut total = 0;
    for word in text.to_lowercase().split_whitespace() {
        total += if let Some(at) = hay_title.find(word) {
            at
        } else if project.to_lowercase().contains(word)
            || tags.iter().any(|t| t.to_lowercase() == word)
            || uuid.starts_with(word)
        {
            200
        } else {
            return None;
        };
    }
    Some(total)
}

/// What dropping a card from `from` onto `to` means.
pub fn dropped(
    uuid: &str,
    from: Lane,
    yours: bool,
    to: Lane,
) -> Result<Option<Action>, &'static str> {
    let uuid = uuid.to_string();
    Ok(match to {
        _ if from == to => None,
        Lane::Doing => Some(Action::Start(uuid)),
        Lane::Done => Some(Action::Done(uuid, String::new())),
        Lane::Yours if !yours => Some(Action::Hands(uuid, true)),
        Lane::Ready if from == Lane::Doing => Some(Action::Stop(uuid)),
        Lane::Ready if from == Lane::Parked => Some(Action::Park(uuid, String::new())),
        Lane::Ready if yours => Some(Action::Hands(uuid, false)),
        Lane::Held => return Err("A task is held by what it waits on, not by hand."),
        _ => None,
    })
}

/// One button a card offers: what it says, its key on the board, and the
/// words it hands to [`parse`]. A button with `ask` first asks for a line,
/// which goes after the words ("visit" + "tried it" is "visit tried it").
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Offer {
    pub label: String,
    pub key: Option<char>,
    pub words: String,
    pub ask: Option<String>,
    /// The row it sits in: "act", "priority", "decide" or "headsup".
    pub group: &'static str,
    /// "go" for start and finish, "choice" for a decision's options.
    pub style: &'static str,
    /// Already true of the card, like its current priority.
    pub on: bool,
    /// Offers that open under this one, like Drop's reasons. A button with
    /// choices does nothing itself.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Offer>,
}

impl Offer {
    fn new(group: &'static str, label: &str, key: char, words: &str) -> Offer {
        Offer {
            label: label.into(),
            key: Some(key),
            words: words.into(),
            ask: None,
            group,
            style: "",
            on: false,
            choices: Vec::new(),
        }
    }

    fn asking(mut self, hint: &str) -> Offer {
        self.ask = Some(hint.into());
        self
    }

    fn styled(mut self, style: &'static str) -> Offer {
        self.style = style;
        self
    }

    /// The words to parse once the user has answered `ask`.
    pub fn with(&self, line: &str) -> String {
        format!("{} {}", self.words, line.trim()).trim().to_string()
    }

    /// The action this button runs, given the line it asked for.
    pub fn action(&self, uuid: &str, line: &str) -> Option<Action> {
        match parse(&self.with(line), Some(uuid))?.0 {
            Command::Do(a) => Some(a),
            _ => None,
        }
    }
}

/// Drop, and the three reasons it opens. Their keys only work while it is
/// open, so `w` there is "won't do" and not Park.
pub fn drop_offer() -> Offer {
    let mut o = Offer::new("act", "Drop", 'x', "drop").styled("drop");
    o.choices = vec![
        Offer::new("drop", "Won't do", 'w', "drop wont do")
            .asking("Why not, in a line, or just Enter")
            .styled("wont"),
        Offer::new("drop", "Invalid", 'i', "drop invalid")
            .asking("What makes it invalid, or just Enter")
            .styled("invalid"),
        Offer::new("drop", "Duplicate of…", 'u', "drop duplicate of")
            .asking("The id of the card that covers it, then why")
            .styled("duplicate"),
    ];
    o
}

/// The key that takes a decision's pick: Enter.
pub const PICK_KEY: char = '\n';

/// Every button an open card offers, in the order the card pane shows
/// them. `options` are a decision's choices, from its note. A finished card
/// offers nothing.
pub fn offers(c: &Card, options: &[String]) -> Vec<Offer> {
    match c.outcome {
        // A finished card can still turn out to be a drop.
        Some(Outcome::Done) => return vec![drop_offer()],
        Some(_) => return Vec::new(),
        None => {}
    }
    let mut out = vec![
        if c.lane == Lane::Doing {
            Offer::new("act", "Stop", 's', "stop")
        } else {
            Offer::new("act", "Start", 's', "start").styled("go")
        },
        Offer::new("act", "Done", 'd', "done")
            .asking("A closing line, or just Enter")
            .styled("go"),
        drop_offer(),
        Offer::new("act", "Visit", 'v', "visit").asking("What happened, and what is next"),
        if c.lane == Lane::Parked {
            Offer::new("act", "Unpark", 'w', "unpark")
        } else {
            Offer::new("act", "Park", 'w', "park").asking("Until when: friday, 2026-12-01, someday")
        },
    ];
    for (p, key, words) in [('H', 'h', "high"), ('M', 'm', "medium"), ('L', 'l', "low")] {
        let mut o = Offer::new("priority", &p.to_string(), key, words);
        o.on = c.priority == p;
        out.push(o);
    }
    out.push(if c.yours {
        Offer::new("priority", "Hand to agents", 't', "hand to agent")
    } else {
        Offer::new("priority", "Take it", 't', "mine")
    });
    if c.decision {
        // The asking agent's pick goes first, on Enter; the rest take a, b
        // and c.
        let pick = c
            .pick
            .as_deref()
            .and_then(|p| options.iter().find(|o| o.as_str() == p));
        let mut keys = ['a', 'b', 'c'].into_iter();
        for option in pick
            .into_iter()
            .chain(options.iter().filter(|o| Some(*o) != pick))
        {
            let mut o =
                Offer::new("decide", option, 'a', &format!("rule {option}")).styled("choice");
            if Some(option) == pick {
                o.key = Some(PICK_KEY);
                o.style = "pick";
            } else {
                o.key = keys.next();
            }
            out.push(o);
        }
        let label = if options.is_empty() {
            "Write the ruling"
        } else {
            "Something else"
        };
        out.push(Offer::new("decide", label, 'o', "rule").asking("Your ruling, in your words"));
    }
    // Forks its agent settled itself: keep them all, or overturn one with
    // another of its options.
    if !c.heads_ups.is_empty() {
        out.push(Offer::new("headsup", "Keep the picks", 'k', "keep").styled("pick"));
        let several = c.heads_ups.len() > 1;
        for h in &c.heads_ups {
            for option in h.options.iter().filter(|o| **o != h.pick) {
                let label = if several {
                    format!("{}: {option}", h.question)
                } else {
                    option.clone()
                };
                let mut o = Offer::new(
                    "headsup",
                    &format!("Overturn: {label}"),
                    'k',
                    &format!("overturn {}", h.overturn_with(option)),
                )
                .styled("choice");
                o.key = None;
                out.push(o);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(text: &str) -> Option<Action> {
        match parse(text, Some("u"))?.0 {
            Command::Do(a) => Some(a),
            _ => None,
        }
    }

    #[test]
    fn a_date_is_read_whole_or_not_at_all() {
        let today = clock::days_from_civil(2026, 12, 30);
        for (said, meant) in [
            ("friday", "friday"),
            ("until 2026-12-31", "2026-12-31"),
            ("until 5 january", "2027-01-05"),
            ("January 5th", "2027-01-05"),
            ("31 dec", "2026-12-31"),
            ("30 dec", "2027-12-30"),
            ("5 Jan 2028", "2028-01-05"),
            ("29 feb", "2028-02-29"),
            ("in 3 days", "3days"),
            ("2027-01-05 9:00", "2027-01-05T09:00"),
        ] {
            assert_eq!(until(said, today).as_deref(), Some(meant), "{said}");
        }
        for said in ["", "until", "31 feb", "after the release", "friday 10:00"] {
            assert_eq!(until(said, today), None, "{said}");
        }
    }

    #[test]
    fn plain_words_act_on_the_open_card() {
        assert_eq!(
            act("high priority"),
            Some(Action::Priority("u".into(), 'H'))
        );
        assert_eq!(act("Low"), Some(Action::Priority("u".into(), 'L')));
        assert_eq!(act("hand to agent"), Some(Action::Hands("u".into(), false)));
        assert_eq!(act("mine"), Some(Action::Hands("u".into(), true)));
        assert_eq!(
            act("wait until Friday"),
            Some(Action::Park("u".into(), "friday".into()))
        );
        assert_eq!(
            act("park"),
            Some(Action::Park("u".into(), "someday".into()))
        );
        assert_eq!(
            act("done Shipped in a1b2c3d"),
            Some(Action::Done("u".into(), "Shipped in a1b2c3d".into()))
        );
        assert_eq!(act("done"), Some(Action::Done("u".into(), String::new())));
        assert_eq!(
            act("visit Tried it, feels slow"),
            Some(Action::Visit("u".into(), "Tried it, feels slow".into()))
        );
        assert_eq!(
            act("rule Keep 4 s"),
            Some(Action::Rule("u".into(), "Keep 4 s".into()))
        );
        let drop = |o: Outcome, of: Option<&str>, text: &str| {
            Some(Action::Drop {
                uuid: "u".into(),
                outcome: o,
                of: of.map(String::from),
                text: text.into(),
            })
        };
        assert_eq!(act("drop wont"), drop(Outcome::Wont, None, ""));
        let wont = &drop_offer().choices[0];
        assert_eq!(
            wont.action("u", "Do we even need this?"),
            drop(Outcome::Wont, None, "Do we even need this?"),
            "the prompt's line is kept whole"
        );
        assert_eq!(
            act("visit ẞ é"),
            Some(Action::Visit("u".into(), "ẞ é".into()))
        );
        for odd in ["SPAẞ x", "ẞ é", "\u{130}\u{130} é"] {
            assert_eq!(act(odd), None, "{odd} is a search, not a crash");
        }
        assert_eq!(
            act("Won\u{2019}t do: plans changed"),
            drop(Outcome::Wont, None, "plans changed")
        );
        assert_eq!(
            act("invalid fixed in a1b2c3d"),
            drop(Outcome::Invalid, None, "fixed in a1b2c3d")
        );
        assert_eq!(
            act("drop duplicate of 1A2B3C4D same work"),
            drop(Outcome::Duplicate, Some("1a2b3c4d"), "same work")
        );
        assert_eq!(act("duplicate"), None, "a duplicate needs its card");
        assert_eq!(act("duplicate of the cart"), None);
        assert_eq!(act("drop"), None, "a drop needs its reason");
        assert_eq!(act("netplay"), None, "anything else is a search");
        assert_eq!(act("wait until"), None);
    }

    #[test]
    fn some_words_need_no_card() {
        assert_eq!(
            parse("pulse", None).map(|c| c.0),
            Some(Command::View(View::Pulse))
        );
        assert_eq!(
            parse("new Fix the typo", None).map(|c| c.0),
            Some(Command::New("Fix the typo".into()))
        );
        assert_eq!(parse("high", None), None, "nothing is open to act on");
    }

    #[test]
    fn search_wants_every_word() {
        let tags = vec!["bug".to_string()];
        let s = |q: &str| {
            score(
                q,
                "Netplay: lobby and discovery",
                "detour-33",
                &tags,
                "c5f00fc0-aaaa",
            )
        };
        assert_eq!(s("netplay"), Some(0));
        assert!(s("lobby") > s("netplay"));
        assert_eq!(s("lobby detour"), Some(209));
        assert_eq!(s("bug"), Some(200));
        assert_eq!(s("c5f0"), Some(200));
        assert_eq!(s("lobby kepler"), None);
    }

    #[test]
    fn a_drop_does_what_the_lane_means() {
        let d = |from, yours, to| dropped("u", from, yours, to);
        assert_eq!(
            d(Lane::Ready, false, Lane::Doing),
            Ok(Some(Action::Start("u".into())))
        );
        assert_eq!(
            d(Lane::Doing, false, Lane::Ready),
            Ok(Some(Action::Stop("u".into())))
        );
        assert_eq!(
            d(Lane::Yours, true, Lane::Ready),
            Ok(Some(Action::Hands("u".into(), false)))
        );
        assert_eq!(
            d(Lane::Ready, false, Lane::Yours),
            Ok(Some(Action::Hands("u".into(), true)))
        );
        assert_eq!(
            d(Lane::Parked, false, Lane::Ready),
            Ok(Some(Action::Park("u".into(), String::new())))
        );
        assert_eq!(
            d(Lane::Yours, true, Lane::Done),
            Ok(Some(Action::Done("u".into(), String::new())))
        );
        assert_eq!(d(Lane::Ready, false, Lane::Ready), Ok(None));
        assert_eq!(d(Lane::Doing, true, Lane::Yours), Ok(None), "already yours");
        assert!(d(Lane::Ready, false, Lane::Held).is_err());
    }

    fn card(lane: Lane, yours: bool, decision: bool) -> Card {
        let mut c = crate::demo::snapshot(crate::model::tests::NOW, crate::clock::Zone::Fixed(0))
            .cards
            .into_iter()
            .find(|c| c.ended.is_none())
            .unwrap();
        c.uuid = "u".into();
        (c.lane, c.yours, c.decision, c.priority) = (lane, yours, decision, 'M');
        c.pick = None;
        c
    }

    #[test]
    fn every_offer_is_words_the_line_understands() {
        let options = vec!["Keep 4 s".to_string(), "Lower it to 2 s".to_string()];
        for c in [
            card(Lane::Ready, false, false),
            card(Lane::Doing, false, false),
            card(Lane::Parked, false, false),
            card(Lane::Yours, true, true),
        ] {
            for o in offers(&c, &options).iter().flat_map(|o| {
                if o.choices.is_empty() {
                    vec![o.clone()]
                } else {
                    o.choices.clone()
                }
            }) {
                let line = match (&o.ask, o.style) {
                    (Some(_), "duplicate") => "c5f00fc0 same work",
                    (Some(_), _) => "friday",
                    (None, _) => "",
                };
                assert!(o.action("u", line).is_some(), "{o:?} parses to nothing");
            }
        }
    }

    #[test]
    fn a_card_offers_what_fits_it() {
        let labels = |c: &Card| -> Vec<String> {
            offers(c, &["Keep 4 s".to_string()])
                .into_iter()
                .map(|o| o.label)
                .collect()
        };
        let ready = labels(&card(Lane::Ready, false, false));
        assert_eq!(
            ready,
            [
                "Start", "Done", "Drop", "Visit", "Park", "H", "M", "L", "Take it"
            ]
        );
        let doing = labels(&card(Lane::Doing, false, false));
        assert_eq!(doing[0], "Stop");
        let decision = labels(&card(Lane::Yours, true, true));
        assert!(decision.ends_with(&["Keep 4 s".to_string(), "Something else".to_string()]));
        assert!(decision.contains(&"Hand to agents".to_string()));
        let c = card(Lane::Yours, true, true);
        let rule = offers(&c, &["Keep 4 s".to_string()])
            .into_iter()
            .find(|o| o.label == "Keep 4 s")
            .unwrap();
        assert_eq!(rule.key, Some('a'));
        assert_eq!(
            rule.action("u", ""),
            Some(Action::Rule("u".into(), "Keep 4 s".into()))
        );
        let m = offers(&c, &[])
            .into_iter()
            .find(|o| o.label == "M")
            .unwrap();
        assert!(m.on, "the card's own priority is lit");
        let mut done = c.clone();
        done.ended = Some(1);
        done.outcome = Some(Outcome::Done);
        let later = offers(&done, &[]);
        assert_eq!(later.len(), 1, "a finished card can still be dropped");
        assert_eq!(later[0].label, "Drop");
        let keys: Vec<char> = later[0].choices.iter().filter_map(|o| o.key).collect();
        assert_eq!(keys, ['w', 'i', 'u']);
        done.outcome = Some(Outcome::Wont);
        assert!(offers(&done, &[]).is_empty());
    }

    #[test]
    fn a_heads_up_is_kept_or_overturned() {
        let mut c = card(Lane::Doing, false, false);
        c.heads_ups = vec![crate::note::HeadsUp {
            question: "Pick the rounding rule".into(),
            date: "2026-11-29".into(),
            pick: "Round half to even".into(),
            options: vec![
                "Round half to even".into(),
                "Odd cent to the largest".into(),
            ],
            why: None,
            closed: None,
        }];
        let h: Vec<Offer> = offers(&c, &[])
            .into_iter()
            .filter(|o| o.group == "headsup")
            .collect();
        assert_eq!(h[0].label, "Keep the picks");
        assert_eq!(h[0].action("u", ""), Some(Action::Keep("u".into())));
        assert_eq!(h[1].label, "Overturn: Odd cent to the largest");
        assert_eq!(
            h[1].action("u", ""),
            Some(Action::Overturn(
                "u".into(),
                "Odd cent to the largest :: Pick the rounding rule".into()
            ))
        );
        assert_eq!(h.len(), 2, "no button to overturn to the pick itself");
    }

    #[test]
    fn the_pick_comes_first_on_enter() {
        let mut c = card(Lane::Yours, true, true);
        c.pick = Some("Lower it to 2 s".into());
        let options = ["Keep 4 s".to_string(), "Lower it to 2 s".to_string()];
        let decide: Vec<Offer> = offers(&c, &options)
            .into_iter()
            .filter(|o| o.group == "decide")
            .collect();
        let shown: Vec<(&str, Option<char>, &str)> = decide
            .iter()
            .map(|o| (o.label.as_str(), o.key, o.style))
            .collect();
        assert_eq!(
            shown[..2],
            [
                ("Lower it to 2 s", Some(PICK_KEY), "pick"),
                ("Keep 4 s", Some('a'), "choice"),
            ]
        );
        assert_eq!(
            decide[0].action("u", ""),
            Some(Action::Rule("u".into(), "Lower it to 2 s".into()))
        );
    }
}
