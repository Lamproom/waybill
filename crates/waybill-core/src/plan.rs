//! Where each view puts things: the lanes in board order, the Desk's
//! sections, what the drawer has room for and the headline over both. They
//! are worked out here, once, so the board, the drawer and the phone show
//! the same cards in the same order.

use crate::claim::HoldState;
use crate::model::{Card, Lane, ProjectGlance, Snapshot, Verdict};
use serde::{Serialize, Serializer};

/// The board's lanes, left to right: the lane, its title and what it says
/// when it is empty. Parked cards sit under Held.
pub const LANES: [(Lane, &str, &str); 6] = [
    (
        Lane::Ready,
        "Ready for agents",
        "Nothing is waiting for an agent.",
    ),
    (Lane::Doing, "Doing", "Nothing is started."),
    (Lane::Yours, "Needs you", "Nothing needs your hands."),
    (Lane::Held, "Held", "Nothing waits on another task."),
    (Lane::Parked, "Parked until later", "Nothing is parked."),
    (Lane::Done, "Done today", "Nothing has closed yet today."),
];

/// How many rows the drawer shows below its decisions.
pub const DRAWER_ROWS: usize = 6;

fn uuids<S: Serializer>(cards: &[&Card], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(cards.iter().map(|c| c.uuid.as_str()))
}

/// The sentence over the Desk and the drawer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Headline {
    /// "12 tasks wait on you."
    pub count: String,
    /// "4 of them hold up 8 others.", when any do.
    pub holding: Option<String>,
    /// "Something broke.", while an alarm is open.
    pub broke: Option<String>,
}

pub fn headline(s: &Snapshot) -> Headline {
    let p = &s.pulse;
    let count = match s.on_you() {
        0 => "Nothing is waiting on you.".to_string(),
        1 => "One task waits on you.".to_string(),
        n => format!("{n} tasks wait on you."),
    };
    let holding = (p.holding > 0).then(|| {
        format!(
            "{} of them hold{} up {} other{}.",
            p.holding,
            if p.holding == 1 { "s" } else { "" },
            p.held_up,
            if p.held_up == 1 { "" } else { "s" },
        )
    });
    let broke = match crate::lamp::alarms(s).len() {
        0 => None,
        1 => Some("Something broke.".to_string()),
        n => Some(format!("{n} things broke.")),
    };
    Headline {
        count,
        holding,
        broke,
    }
}

/// The Desk's three sections, each in the order it is shown.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Desk<'a> {
    /// Tasks of yours that free others, the most first.
    #[serde(serialize_with = "uuids")]
    pub frees: Vec<&'a Card>,
    /// Decisions that free nothing (one that does is under `frees`).
    #[serde(serialize_with = "uuids")]
    pub decisions: Vec<&'a Card>,
    /// The rest of your hands, grouped by project, the busiest first.
    #[serde(serialize_with = "uuids")]
    pub hands: Vec<&'a Card>,
    /// Cards whose agents went ahead on a fork, waiting to be looked over,
    /// the oldest first.
    #[serde(serialize_with = "uuids")]
    pub heads_ups: Vec<&'a Card>,
    /// The most any one card frees, for the bars (at least 1).
    pub most: usize,
}

pub fn desk(s: &Snapshot) -> Desk<'_> {
    let yours = s.lane(Lane::Yours);
    let most = yours
        .iter()
        .map(|c| c.frees.len())
        .max()
        .unwrap_or(0)
        .max(1);
    let frees = yours
        .iter()
        .filter(|c| !c.frees.is_empty())
        .copied()
        .collect();
    let decisions = yours
        .iter()
        .filter(|c| c.decision && c.frees.is_empty())
        .copied()
        .collect();
    let rest: Vec<&Card> = yours
        .iter()
        .filter(|c| !c.decision && c.frees.is_empty())
        .copied()
        .collect();
    let mut projects: Vec<&str> = rest.iter().map(|c| c.project.as_str()).collect();
    projects.sort();
    projects.dedup();
    projects.sort_by_key(|p| std::cmp::Reverse(rest.iter().filter(|c| c.project == *p).count()));
    let hands = projects
        .iter()
        .flat_map(|p| rest.iter().filter(move |c| c.project == *p).copied())
        .collect();
    let mut heads_ups: Vec<&Card> = s.cards.iter().filter(|c| !c.heads_ups.is_empty()).collect();
    heads_ups.sort_by(|a, b| {
        let first = |c: &Card| c.heads_ups.iter().map(|h| h.date.clone()).min();
        first(a).cmp(&first(b)).then(a.title.cmp(&b.title))
    });
    Desk {
        frees,
        decisions,
        hands,
        heads_ups,
        most,
    }
}

/// What the drawer (and the phone's widget) has room for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Drawer<'a> {
    /// Open alarms, at most three: something broke.
    #[serde(serialize_with = "uuids")]
    pub alarms: Vec<&'a Card>,
    /// Decisions, at most three: a click settles them.
    #[serde(serialize_with = "uuids")]
    pub decisions: Vec<&'a Card>,
    /// The rest of your tasks, by what they free, to fill the rows.
    #[serde(serialize_with = "uuids")]
    pub rest: Vec<&'a Card>,
    /// How many of yours did not fit.
    pub more: usize,
}

pub fn drawer(s: &Snapshot) -> Drawer<'_> {
    let yours = s.lane(Lane::Yours);
    let alarms: Vec<&Card> = crate::lamp::alarms(s).into_iter().take(3).collect();
    let (decisions, rest): (Vec<&Card>, Vec<&Card>) =
        yours.iter().filter(|c| !c.alarm).partition(|c| c.decision);
    let decisions: Vec<&Card> = decisions.into_iter().take(3).collect();
    let shown = DRAWER_ROWS.saturating_sub(decisions.len());
    let rest: Vec<&Card> = rest.into_iter().take(shown).collect();
    let on_top = alarms.iter().filter(|a| a.lane == Lane::Yours).count();
    let more = yours
        .len()
        .saturating_sub(on_top + decisions.len() + rest.len());
    Drawer {
        alarms,
        decisions,
        rest,
        more,
    }
}

/// What a project is called where its name is shown: tasks need not have one.
pub fn project_name(project: &str) -> &str {
    if project.is_empty() {
        "no project"
    } else {
        project
    }
}

/// The roster: every project with an open card, by what it needs. Each gets
/// a row except the waiting ones, which are only named: nothing can be done
/// about them yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Roster {
    /// Send first, by what the ready work frees; then the user's calls and
    /// hands, by what they hold; then the running ones.
    pub rows: Vec<ProjectGlance>,
    pub waiting: Vec<ProjectGlance>,
    /// The most open cards any one project has, so every bar is drawn to
    /// one scale (at least 1).
    pub most: usize,
}

impl Roster {
    /// How many projects have this verdict.
    pub fn count(&self, v: Verdict) -> usize {
        self.rows
            .iter()
            .chain(&self.waiting)
            .filter(|g| g.verdict == v)
            .count()
    }

    /// The overview's two sentences: where agents can go, then what waits
    /// on the user.
    pub fn headline(&self) -> (String, Option<String>) {
        let n = |v| self.count(v);
        let lead = match n(Verdict::Send) {
            0 => "No project has work an agent can take.".to_string(),
            1 => "One project has work an agent can take.".to_string(),
            k => format!("{k} projects have work an agent can take."),
        };
        let mut rest = Vec::new();
        let mut say = |k: usize, one: &str, many: &str| {
            if k > 0 {
                rest.push(if k == 1 {
                    one.to_string()
                } else {
                    format!("{k} {many}")
                });
            }
        };
        say(
            n(Verdict::Picks),
            "one has picks to take",
            "have picks to take",
        );
        say(n(Verdict::Call), "one needs your call", "need your call");
        say(n(Verdict::Hands), "one needs your hands", "need your hands");
        say(n(Verdict::Running), "one is running", "are running");
        let rest = (!rest.is_empty()).then(|| {
            let mut text = rest.join(", ");
            if let Some(first) = text.get(..1) {
                text = first.to_uppercase() + &text[1..];
            }
            text + "."
        });
        (lead, rest)
    }

    /// "2 to send · 1 call · 1 running", leaving out what has none.
    pub fn tally(&self) -> String {
        let words = [
            (Verdict::Send, "to send"),
            (Verdict::Picks, "with picks"),
            (Verdict::Call, "your call"),
            (Verdict::Hands, "your hands"),
            (Verdict::Running, "running"),
        ];
        let parts: Vec<String> = words
            .iter()
            .map(|&(v, w)| (self.count(v), w))
            .filter(|(n, _)| *n > 0)
            .map(|(n, w)| format!("{n} {w}"))
            .collect();
        if parts.is_empty() {
            "Nothing to send.".to_string()
        } else {
            parts.join(" · ")
        }
    }
}

/// What a project's row says under its bar: the verdict's own count and
/// what it frees, then whatever else waits on the user there.
pub fn counts(g: &ProjectGlance) -> String {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = vec![match g.verdict {
        Verdict::Send => format!("{} ready", g.ready),
        Verdict::Picks => plural(g.picks.len(), "pick", "picks"),
        Verdict::Call => plural(g.decisions, "decision", "decisions"),
        Verdict::Hands => format!("{} of yours", g.hands),
        Verdict::Running => g.who.clone().unwrap_or_else(|| "no claim".to_string()),
        Verdict::Waiting => format!("{} held, {} parked", g.held, g.parked),
    }];
    if g.verdict == Verdict::Picks && g.running {
        parts.push("running".to_string());
    }
    if g.verdict == Verdict::Running && g.ready > 0 {
        parts.push(format!("{} ready behind it", g.ready));
    }
    if g.frees > 0 {
        parts.push(match g.verdict {
            Verdict::Send => format!("frees {}", g.frees),
            _ => format!("holds {}", g.frees),
        });
    }
    if !matches!(g.verdict, Verdict::Call | Verdict::Picks) && g.decisions > 0 {
        parts.push(format!("+{}", plural(g.decisions, "decision", "decisions")));
    }
    if !matches!(g.verdict, Verdict::Hands | Verdict::Waiting) && g.hands > 0 {
        parts.push(format!("+{} of yours", g.hands));
    }
    if g.heads_ups > 0 {
        parts.push(format!("+{}", plural(g.heads_ups, "heads-up", "heads-ups")));
    }
    parts.join(" · ")
}

pub fn roster(s: &Snapshot) -> Roster {
    let mut all = crate::model::glance(s);
    let most = all
        .iter()
        .map(ProjectGlance::open)
        .max()
        .unwrap_or(0)
        .max(1);
    let rank = |v: Verdict| Verdict::ALL.iter().position(|x| *x == v).unwrap_or(0);
    all.sort_by(|a, b| {
        rank(a.verdict)
            .cmp(&rank(b.verdict))
            .then(b.frees.cmp(&a.frees))
            .then(b.ready.cmp(&a.ready))
            .then(b.open().cmp(&a.open()))
            .then(a.project.cmp(&b.project))
    });
    let (waiting, rows): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|g| g.verdict == Verdict::Waiting);
    Roster {
        rows,
        waiting,
        most,
    }
}

/// Summary counts for Tab 0's room strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct RoomCounts {
    pub running: usize,
    pub idle: usize,
    pub clicks: usize,
    pub open_calls: usize,
    pub bottlenecks: usize,
    pub alarms: usize,
    pub stale: usize,
    pub picks_taken: u32,
    pub picks_passed: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub external: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// One candidate move in Tab 0's ordered Hero queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Hero {
    Alarm {
        uuid: String,
    },
    Queue {
        id: String,
    },
    Stale {
        uuid: String,
    },
    Resume {
        uuid: String,
    },
    Pick {
        uuid: String,
        option: String,
    },
    HeadsUp {
        uuid: String,
    },
    Send {
        project: String,
        lead: Option<String>,
        ready: usize,
        frees: usize,
        trusted: bool,
        go: String,
    },
    Hands {
        uuid: String,
    },
    Call {
        uuid: String,
    },
}

/// A 1-click decision pick or heads-up waiting to be looked over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickItem {
    Pick { uuid: String, option: String },
    HeadsUp { uuid: String },
}

/// One ready task drawn as a freight car on the Send card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ReadyCar {
    pub priority: char,
    pub bug: bool,
}

/// An idle project ready to receive an agent session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SendMove {
    pub project: String,
    pub lead: Option<String>,
    pub ready: usize,
    pub yours: usize,
    pub held: usize,
    pub frees: usize,
    pub trusted: bool,
    pub go: String,
    pub cars: Vec<ReadyCar>,
}

/// A started card shown in the live running strip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunEntry {
    pub uuid: String,
    pub stale: bool,
    pub person: bool,
}

/// Everything Tab 0 (`Now`) draws, computed once in the core so desktop and
/// phone recommend the exact same next move.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct NowPlan {
    pub room: RoomCounts,
    pub hero: Vec<Hero>,
    pub alarms: Vec<String>,
    pub stale: Vec<String>,
    pub quick: Vec<QuickItem>,
    pub open_calls: Vec<String>,
    pub send: Vec<SendMove>,
    pub hands: Vec<String>,
    pub running: Vec<RunEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue: Vec<crate::feeds::QueueItem>,
}

fn quick_to_hero(q: &QuickItem) -> Hero {
    match q {
        QuickItem::Pick { uuid, option } => Hero::Pick {
            uuid: uuid.clone(),
            option: option.clone(),
        },
        QuickItem::HeadsUp { uuid } => Hero::HeadsUp { uuid: uuid.clone() },
    }
}

fn send_to_hero(m: &SendMove) -> Hero {
    Hero::Send {
        project: m.project.clone(),
        lead: m.lead.clone(),
        ready: m.ready,
        frees: m.frees,
        trusted: m.trusted,
        go: m.go.clone(),
    }
}

/// Builds the zero-thought `Now` plan from a snapshot.
pub fn now(s: &Snapshot) -> NowPlan {
    now_with_roster(s, &roster(s))
}

/// Builds the zero-thought `Now` plan reusing an already-computed roster.
pub fn now_with_roster(s: &Snapshot, roster: &Roster) -> NowPlan {
    let alarms: Vec<String> = crate::lamp::alarms(s)
        .into_iter()
        .map(|c| c.uuid.clone())
        .collect();

    let running: Vec<RunEntry> = s
        .lane(Lane::Doing)
        .into_iter()
        .map(|c| {
            let stale = c.hold.as_ref().is_some_and(|h| h.state == HoldState::Stale);
            let person = c.hold.as_ref().is_some_and(|h| h.person);
            RunEntry {
                uuid: c.uuid.clone(),
                stale,
                person,
            }
        })
        .collect();

    let stale: Vec<String> = running
        .iter()
        .filter(|r| r.stale && !r.person)
        .map(|r| r.uuid.clone())
        .collect();

    let resumes: Vec<String> = running
        .iter()
        .filter(|r| r.person)
        .map(|r| r.uuid.clone())
        .collect();

    let yours = s.lane(Lane::Yours);
    let mut quick: Vec<QuickItem> = yours
        .iter()
        .filter(|c| c.decision && !c.alarm)
        .filter_map(|c| {
            Some(QuickItem::Pick {
                uuid: c.uuid.clone(),
                option: c.pick.clone()?,
            })
        })
        .collect();
    for c in desk(s).heads_ups {
        if !c.alarm {
            quick.push(QuickItem::HeadsUp {
                uuid: c.uuid.clone(),
            });
        }
    }

    let open_calls: Vec<String> = yours
        .iter()
        .filter(|c| c.decision && !c.alarm && c.pick.is_none())
        .map(|c| c.uuid.clone())
        .collect();

    let ready_cards = s.lane(Lane::Ready);
    let send: Vec<SendMove> = roster
        .rows
        .iter()
        .filter(|g| g.verdict == Verdict::Send)
        .map(|g| {
            let cars = ready_cards
                .iter()
                .filter(|c| c.project == g.project)
                .take(6)
                .map(|c| ReadyCar {
                    priority: c.priority,
                    bug: c.tags.iter().any(|t| t == "bug"),
                })
                .collect();
            SendMove {
                go: crate::agent::go_line(&g.project, g.trusted),
                project: g.project.clone(),
                lead: g.lead.clone(),
                ready: g.ready,
                yours: g.decisions + g.hands,
                held: g.held,
                frees: g.frees,
                trusted: g.trusted,
                cars,
            }
        })
        .collect();

    // Hard guard: never suggest blocked hands tasks on Tab 0.
    let hands_cards: Vec<&Card> = yours
        .iter()
        .filter(|c| !c.decision && !c.alarm && !c.blocked)
        .copied()
        .collect();
    let hands: Vec<String> = hands_cards.iter().map(|c| c.uuid.clone()).collect();
    let (bottlenecks, standalone): (Vec<&Card>, Vec<&Card>) =
        hands_cards.into_iter().partition(|c| !c.frees.is_empty());

    let mut queue = s.queue.clone();
    crate::feeds::rank_queue(&mut queue);

    let mut hero: Vec<Hero> = Vec::new();
    let mut push = |item: Hero| {
        if !hero.contains(&item) {
            hero.push(item);
        }
    };
    // 1. Alarms
    for uuid in &alarms {
        push(Hero::Alarm { uuid: uuid.clone() });
    }
    // 2. Urgent external blockers (e.g. live Signal Box touch request)
    for item in queue.iter().filter(|q| q.urgent) {
        push(Hero::Queue {
            id: item.id.clone(),
        });
    }
    // 3. Stale sessions
    for uuid in &stale {
        push(Hero::Stale { uuid: uuid.clone() });
    }
    // 4. Resume your own starts
    for uuid in &resumes {
        push(Hero::Resume { uuid: uuid.clone() });
    }
    // 5. First quick pick or heads-up
    if let Some(first) = quick.first() {
        push(quick_to_hero(first));
    }
    // 6. Top non-urgent external 10-minute item
    if let Some(first) = queue.iter().find(|q| !q.urgent) {
        push(Hero::Queue {
            id: first.id.clone(),
        });
    }
    // 7. First idle project to send an agent
    if let Some(first) = send.first() {
        push(send_to_hero(first));
    }
    // 8. First unblocked hands bottleneck
    if let Some(first) = bottlenecks.first() {
        push(Hero::Hands {
            uuid: first.uuid.clone(),
        });
    }
    // 9. First open judgment call
    if let Some(first) = open_calls.first() {
        push(Hero::Call {
            uuid: first.clone(),
        });
    }
    // 10. Remaining candidates so Next -> cycles cleanly across everything
    for c in bottlenecks.iter().skip(1) {
        push(Hero::Hands {
            uuid: c.uuid.clone(),
        });
    }
    for q in quick.iter().skip(1) {
        push(quick_to_hero(q));
    }
    for item in queue.iter().filter(|q| !q.urgent).skip(1) {
        push(Hero::Queue {
            id: item.id.clone(),
        });
    }
    for m in send.iter().skip(1) {
        push(send_to_hero(m));
    }
    for uuid in open_calls.iter().skip(1) {
        push(Hero::Call { uuid: uuid.clone() });
    }
    for c in standalone {
        push(Hero::Hands {
            uuid: c.uuid.clone(),
        });
    }

    let room = RoomCounts {
        running: running.len(),
        idle: send.len(),
        clicks: quick.len(),
        open_calls: open_calls.len(),
        bottlenecks: bottlenecks.len(),
        alarms: alarms.len(),
        stale: stale.len(),
        picks_taken: s.pulse.picks_taken,
        picks_passed: s.pulse.picks_passed,
        external: queue.len(),
    };

    NowPlan {
        room,
        hero,
        alarms,
        stale,
        quick,
        open_calls,
        send,
        hands,
        running,
        queue,
    }
}

/// One lane of the board, in order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Column<'a> {
    pub lane: Lane,
    pub title: &'static str,
    pub empty: &'static str,
    #[serde(serialize_with = "uuids")]
    pub cards: Vec<&'a Card>,
}

pub fn columns(s: &Snapshot) -> Vec<Column<'_>> {
    LANES
        .iter()
        .map(|&(lane, title, empty)| Column {
            lane,
            title,
            empty,
            cards: s.lane(lane),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Zone;
    use crate::model::tests::NOW;

    fn demo() -> Snapshot {
        crate::demo::snapshot(NOW, Zone::Fixed(-6 * 3600))
    }

    #[test]
    fn the_desk_holds_every_card_of_yours_once() {
        let s = demo();
        let d = desk(&s);
        let shown = d.frees.len() + d.decisions.len() + d.hands.len();
        assert_eq!(shown, s.lane(Lane::Yours).len());
        assert_eq!(d.frees[0].title, "Playtest the lantern level");
        assert_eq!(d.most, 3);
        assert!(d.decisions.iter().all(|c| c.decision));
        assert_eq!(d.heads_ups.len(), 1);
        assert_eq!(d.heads_ups[0].title, "Batch the invoice export");
        let json = serde_json::to_value(&d).unwrap();
        assert_eq!(json["frees"][0], d.frees[0].uuid.as_str());
    }

    #[test]
    fn the_drawer_fits_its_rows() {
        let s = demo();
        let d = drawer(&s);
        assert!(d.decisions.len() <= 3);
        assert_eq!(d.decisions.len() + d.rest.len(), DRAWER_ROWS);
        assert_eq!(
            d.decisions.len() + d.rest.len() + d.more,
            s.lane(Lane::Yours).len()
        );
        // One shown as an alarm is shown.
        let mut s = demo();
        let i = s.cards.iter().position(|c| c.lane == Lane::Yours).unwrap();
        s.cards[i].alarm = true;
        let d = drawer(&s);
        assert_eq!(
            1 + d.decisions.len() + d.rest.len() + d.more,
            s.lane(Lane::Yours).len()
        );
    }

    #[test]
    fn the_roster_puts_what_can_be_sent_first() {
        let s = demo();
        let r = roster(&s);
        let shown = r.rows.len() + r.waiting.len();
        assert_eq!(shown, crate::model::glance(&s).len());
        let rank = |v: Verdict| Verdict::ALL.iter().position(|x| *x == v).unwrap();
        assert!(
            r.rows
                .windows(2)
                .all(|w| rank(w[0].verdict) <= rank(w[1].verdict)),
            "rows keep the verdicts' order"
        );
        assert!(r.rows.iter().all(|g| g.verdict != Verdict::Waiting));
        assert!(r.waiting.iter().all(|g| g.verdict == Verdict::Waiting));
        assert!(r.rows.iter().all(|g| g.open() <= r.most));
        assert_eq!(r.rows[0].verdict, Verdict::Send);
        assert!(r.tally().contains("to send"));
        assert_eq!(
            r.headline(),
            (
                "3 projects have work an agent can take.".to_string(),
                Some("One has picks to take, 3 are running.".to_string())
            )
        );
        let atlas = r.rows.iter().find(|g| g.project == "atlas").unwrap();
        assert_eq!(counts(atlas), "2 ready · +2 of yours");
    }

    #[test]
    fn the_headline_counts_what_waits() {
        let h = headline(&demo());
        assert_eq!(h.count, "12 tasks wait on you.");
        assert_eq!(h.holding.as_deref(), Some("4 of them hold up 8 others."));
        assert_eq!(h.broke, None);
        // One the user has started still holds up what waits for it.
        let mut s = demo();
        s.cards.retain(|c| c.title == "Playtest the lantern level");
        s.cards[0].lane = Lane::Doing;
        (s.pulse.holding, s.pulse.held_up) = (1, 3);
        assert_eq!(headline(&s).count, "One task waits on you.");
    }

    #[test]
    fn now_on_demo_orders_hero_and_excludes_blocked_hands() {
        let s = demo();
        let n = now(&s);
        let discount = s
            .cards
            .iter()
            .find(|c| c.title == "Pick the launch discount")
            .unwrap();
        let lantern = s
            .cards
            .iter()
            .find(|c| c.title == "Playtest the lantern level")
            .unwrap();
        let blocked_phone = s
            .cards
            .iter()
            .find(|c| c.title == "Checkout: playtest on a real phone")
            .unwrap();
        assert_eq!(
            n.hero[0],
            Hero::Pick {
                uuid: discount.uuid.clone(),
                option: "10% for the first week".into(),
            }
        );
        assert!(matches!(&n.hero[1], Hero::Send { project, .. } if project == "atlas"));
        assert_eq!(
            n.hero[2],
            Hero::Hands {
                uuid: lantern.uuid.clone(),
            }
        );
        assert!(!n.hands.contains(&blocked_phone.uuid));
        assert_eq!(
            lantern.checks,
            Some(crate::model::Checks { done: 2, total: 5 })
        );
        assert!(discount.why.as_deref().is_some_and(|w| !w.is_empty()));
        assert_eq!(n.room.running, 4);
        assert_eq!(n.room.idle, 3);
        assert_eq!(n.room.clicks, 2);
        assert_eq!(n.room.open_calls, 1);
        assert_eq!(n.room.bottlenecks, 3);
        assert_eq!(n.room.alarms, 0);
        assert_eq!(n.room.stale, 0);
    }

    #[test]
    fn now_prioritizes_alarm_stale_resume_and_handles_calm() {
        let mut s = demo();
        let doing_uuids: Vec<String> = s.lane(Lane::Doing).iter().map(|c| c.uuid.clone()).collect();
        let resume_id = doing_uuids[0].clone();
        let stale_id = doing_uuids[1].clone();
        let alarm_id = s
            .cards
            .iter()
            .find(|c| c.ended.is_none() && c.uuid != resume_id && c.uuid != stale_id)
            .unwrap()
            .uuid
            .clone();

        s.cards
            .iter_mut()
            .find(|c| c.uuid == resume_id)
            .unwrap()
            .hold = Some(crate::claim::Hold {
            state: HoldState::Held,
            who: "nate, at the board".into(),
            session: String::new(),
            person: true,
        });
        s.cards
            .iter_mut()
            .find(|c| c.uuid == stale_id)
            .unwrap()
            .hold = Some(crate::claim::Hold {
            state: HoldState::Stale,
            who: "claude".into(),
            session: String::new(),
            person: false,
        });
        s.cards
            .iter_mut()
            .find(|c| c.uuid == alarm_id)
            .unwrap()
            .alarm = true;

        let n = now(&s);
        assert_eq!(
            n.hero[0],
            Hero::Alarm {
                uuid: alarm_id.clone()
            }
        );
        assert_eq!(n.hero[1], Hero::Stale { uuid: stale_id });
        assert_eq!(n.hero[2], Hero::Resume { uuid: resume_id });
        assert_eq!(n.room.alarms, 1);
        assert_eq!(n.room.stale, 1);

        // Calm list with no open cards returns an empty hero queue.
        let calm = Snapshot::default();
        let c = now(&calm);
        assert!(c.hero.is_empty());
        assert_eq!(c.room.alarms, 0);
        assert_eq!(c.room.idle, 0);
        assert_eq!(c.room.external, 0);

        // External queue items suppress calm state and put urgent broker requests ahead of stale tasks.
        let mut with_ext = s.clone();
        with_ext.queue = crate::feeds::demo_items(s.now);
        let e = now(&with_ext);
        assert_eq!(e.room.external, 3);
        assert_eq!(e.hero[0], Hero::Alarm { uuid: alarm_id });
        assert_eq!(
            e.hero[1],
            Hero::Queue {
                id: "broker:4242".into()
            }
        );
        let ext_only = Snapshot {
            queue: crate::feeds::demo_items(1_000),
            ..Default::default()
        };
        assert!(!now(&ext_only).hero.is_empty());
    }
}
