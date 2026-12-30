//! The numbers behind the charts: what was added, visited and finished each
//! day, when the work happens, how long tasks live and who they wait on.

use crate::clock::{DAY, HOUR, Zone, day_label, weekday};
use crate::model::{Card, Lane, Outcome, Rules};
use crate::task::{Status, Task};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// How many days the charts cover.
pub const SPAN: usize = 42;

/// Cards closed without being done, by reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Drops {
    pub wont: u32,
    pub invalid: u32,
    pub duplicate: u32,
    /// Deleted with no reason recorded.
    pub dropped: u32,
}

impl Drops {
    pub fn add(&mut self, o: Outcome) {
        match o {
            Outcome::Wont => self.wont += 1,
            Outcome::Invalid => self.invalid += 1,
            Outcome::Duplicate => self.duplicate += 1,
            Outcome::Dropped => self.dropped += 1,
            Outcome::Done => {}
        }
    }

    pub fn get(&self, o: Outcome) -> u32 {
        match o {
            Outcome::Wont => self.wont,
            Outcome::Invalid => self.invalid,
            Outcome::Duplicate => self.duplicate,
            Outcome::Dropped => self.dropped,
            Outcome::Done => 0,
        }
    }

    pub fn total(&self) -> u32 {
        self.wont + self.invalid + self.duplicate + self.dropped
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DayStat {
    pub label: String,
    /// 0 is Monday.
    pub weekday: usize,
    /// Finished: closed as done. Drops are counted apart.
    pub done: u32,
    #[serde(default)]
    pub drops: Drops,
    pub added: u32,
    pub visits: u32,
    /// Open at the end of the day, split by who it waited on.
    pub open_yours: u32,
    pub open_agents: u32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ProjectStat {
    pub name: String,
    pub open: u32,
    pub yours: u32,
    pub doing: u32,
    pub done_week: u32,
    pub done_span: u32,
    /// Dropped over the charts' six weeks.
    #[serde(default)]
    pub dropped_span: u32,
    /// Finished per day over the last two weeks, oldest first.
    pub spark: Vec<u32>,
    /// Rulings over the six weeks that took the asking agent's pick, and
    /// that took another option.
    #[serde(default)]
    pub picks_taken: u32,
    #[serde(default)]
    pub picks_passed: u32,
}

/// A project's picks are trusted once the user has taken this share of
/// them...
pub const TRUST: f32 = 0.9;
/// ...over at least this many rulings.
pub const TRUST_AFTER: u32 = 20;

impl ProjectStat {
    /// The user takes this project's picks so reliably that its agents may
    /// go ahead on them.
    pub fn trusted(&self) -> bool {
        let n = self.picks_taken + self.picks_passed;
        n >= TRUST_AFTER && self.picks_taken as f32 >= TRUST * n as f32
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Bucket {
    pub label: String,
    /// Finished tasks that lived this long.
    pub count: u32,
    /// Dropped tasks that lived this long.
    #[serde(default)]
    pub drops: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct LaneCounts {
    pub ready: u32,
    pub doing: u32,
    pub yours: u32,
    pub held: u32,
    pub parked: u32,
    /// Finished today.
    pub done: u32,
    /// Dropped today.
    #[serde(default)]
    pub dropped: u32,
}

impl LaneCounts {
    pub fn open(&self) -> u32 {
        self.ready + self.doing + self.yours + self.held + self.parked
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Pulse {
    /// One entry per day, oldest first, ending today.
    pub days: Vec<DayStat>,
    /// Visits by weekday (Monday first) and hour, over the last four weeks.
    pub punch: Vec<Vec<u32>>,
    pub projects: Vec<ProjectStat>,
    /// How long finished tasks lived, from added to done.
    pub cycle: Vec<Bucket>,
    pub lanes: LaneCounts,
    pub done_week: u32,
    /// Dropped in the last seven days, by reason.
    #[serde(default)]
    pub dropped_week: Drops,
    pub added_week: u32,
    pub visits_week: u32,
    /// The share of visits that name a commit, 0 to 1.
    pub commit_share: f32,
    pub decisions_open: u32,
    /// Hours a decision stayed open, at the median.
    pub decision_hours: Option<f32>,
    /// How the decisions closed over the six weeks: settled and done, or
    /// dropped (a ruling to leave things as they are closes as won't do).
    #[serde(default)]
    pub decisions_done: u32,
    #[serde(default)]
    pub decisions_dropped: Drops,
    /// How many of the user's tasks hold others up, and how many they hold.
    pub holding: u32,
    pub held_up: u32,
    /// Rulings over the six weeks that took the asking agent's pick, and
    /// that took another option.
    #[serde(default)]
    pub picks_taken: u32,
    #[serde(default)]
    pub picks_passed: u32,
}

const CYCLE: [(&str, i64); 6] = [
    ("under 1 h", HOUR),
    ("1 to 4 h", 4 * HOUR),
    ("4 to 24 h", DAY),
    ("1 to 3 d", 3 * DAY),
    ("3 to 7 d", 7 * DAY),
    ("over 7 d", i64::MAX),
];

/// Whether a visit is the user's ruling on a decision. Keeping or overturning
/// a heads-up is marked the same way, for a fork the task logged as
/// "went ahead: QUESTION: PICK".
fn rules_on_a_decision(t: &Task, visit: &str, you: &str) -> bool {
    use crate::model::{NO_PICK, PASSED_PICK, TOOK_PICK, is_ruling};
    if visit.ends_with(NO_PICK) {
        return is_ruling(visit, you);
    }
    let Some(at) = visit.rfind(PASSED_PICK).or_else(|| {
        visit
            .ends_with(TOOK_PICK)
            .then(|| visit.len() - TOOK_PICK.len())
    }) else {
        return false;
    };
    let said = visit[..at].trim_end();
    let fork = t
        .annotations
        .iter()
        .filter_map(|a| a.description.strip_prefix(crate::agent::WENT_AHEAD))
        .any(|f| {
            f.match_indices(": ")
                .any(|(i, _)| said.ends_with(&format!(" for {}", &f[..i])))
        });
    is_ruling(visit, you) && !fork
}

pub fn build(tasks: &[Task], cards: &[Card], rules: &Rules, now: i64, zone: Zone) -> Pulse {
    let today = zone.day(now);
    let first = today - SPAN as i64 + 1;
    let mut day_starts = [0i64; SPAN + 1];
    for (i, start) in day_starts.iter_mut().enumerate() {
        *start = zone.day_start(first + i as i64);
    }
    let mut ends = [0i64; SPAN];
    for i in 0..SPAN {
        ends[i] = day_starts[i + 1].min(now);
    }
    let slot = |ts: i64| -> Option<usize> {
        if ts < day_starts[0] || ts >= day_starts[SPAN] {
            return None;
        }
        Some(day_starts.partition_point(|&s| s <= ts) - 1)
    };
    let mut days: Vec<DayStat> = (0..SPAN as i64)
        .map(|i| DayStat {
            label: day_label(first + i),
            weekday: weekday(first + i),
            ..Default::default()
        })
        .collect();
    let mut diff_yours = [0i64; SPAN + 1];
    let mut diff_agents = [0i64; SPAN + 1];
    let mut punch = vec![vec![0u32; 24]; 7];
    let mut cycle: Vec<Bucket> = CYCLE
        .iter()
        .map(|(label, _)| Bucket {
            label: (*label).into(),
            count: 0,
            drops: 0,
        })
        .collect();
    let mut projects: BTreeMap<String, ProjectStat> = BTreeMap::new();
    let mut decision_hours: Vec<f32> = Vec::new();
    let (mut visits_span, mut visits_with_commit) = (0u32, 0u32);
    let week = now - 7 * DAY;
    let punch_start = now - 28 * DAY;
    let (mut done_week, mut added_week, mut visits_week) = (0, 0, 0);
    let mut dropped_week = Drops::default();
    let (mut decisions_done, mut decisions_dropped) = (0, Drops::default());

    for t in tasks {
        if t.status == Status::Recurring {
            continue;
        }
        // Open work at the end of each day via difference array, O(log SPAN) per task.
        if t.end.is_none_or(|e| e > ends[0]) && t.entry <= ends[SPAN - 1] {
            let lo = ends.partition_point(|&end| end < t.entry);
            let hi = match t.end {
                None => SPAN,
                Some(e) => ends.partition_point(|&end| end < e),
            };
            if lo < hi {
                let diff = if rules.yours(t) {
                    &mut diff_yours
                } else {
                    &mut diff_agents
                };
                diff[lo] += 1;
                diff[hi] -= 1;
            }
        }
        let name = t.project.clone().unwrap_or_else(|| "(none)".into());
        if let Some(i) = slot(t.entry) {
            days[i].added += 1;
        }
        added_week += u32::from(t.entry >= week);
        // A ruling takes the decision tag off, so its mark is what says this
        // was one. A task filed as its own question was asked when it was
        // added, and one that became a question later logged when.
        let (mut asked, mut ruled) = (t.entry, false);
        for a in &t.annotations {
            let s = slot(a.entry);
            if a.description.starts_with(crate::agent::ASKED) {
                asked = a.entry;
            }
            if rules_on_a_decision(t, &a.description, rules.you()) {
                if s.is_some() {
                    decision_hours.push((a.entry - asked).max(0) as f32 / HOUR as f32);
                }
                (asked, ruled) = (a.entry, true);
            }
            if let Some(i) = s {
                days[i].visits += 1;
                visits_span += 1;
                visits_with_commit += u32::from(!crate::model::shas(&a.description).is_empty());
                if crate::model::is_ruling(&a.description, rules.you()) {
                    let p = projects.entry(name.clone()).or_default();
                    if a.description.contains(crate::model::TOOK_PICK) {
                        p.picks_taken += 1;
                    } else if a.description.contains(crate::model::PASSED_PICK) {
                        p.picks_passed += 1;
                    }
                }
            }
            visits_week += u32::from(a.entry >= week);
            if a.entry >= punch_start {
                let wd = match s {
                    Some(i) => days[i].weekday,
                    None => weekday(zone.day(a.entry)),
                };
                punch[wd][zone.hour(a.entry)] += 1;
            }
        }
        if t.open() {
            let p = projects.entry(name.clone()).or_default();
            p.open += 1;
            p.yours += u32::from(rules.yours(t));
            p.doing += u32::from(t.start.is_some());
        }
        if let (Some(o), Some(end)) = (Outcome::of(t), t.end) {
            if end >= day_starts[0]
                && let Some(i) = slot(end)
            {
                let lived = end - t.entry;
                let bucket = CYCLE.iter().position(|(_, limit)| lived < *limit);
                let tagged = t.has_tag(&rules.decision);
                let decision = tagged || ruled;
                let p = projects.entry(name).or_default();
                if o.dropped() {
                    days[i].drops.add(o);
                    p.dropped_span += 1;
                    if let Some(b) = bucket {
                        cycle[b].drops += 1;
                    }
                    if decision {
                        decisions_dropped.add(o);
                    }
                } else {
                    days[i].done += 1;
                    p.done_span += 1;
                    p.done_week += u32::from(end >= week);
                    if p.spark.is_empty() {
                        p.spark = vec![0; 14];
                    }
                    let back = SPAN - 1 - i;
                    if back < 14 {
                        p.spark[13 - back] += 1;
                    }
                    if let Some(b) = bucket {
                        cycle[b].count += 1;
                    }
                    decisions_done += u32::from(decision);
                }
                // A ruling to leave things be still settled the question.
                if tagged && matches!(o, Outcome::Done | Outcome::Wont) {
                    decision_hours.push((end - asked).max(0) as f32 / HOUR as f32);
                }
            }
            if end >= week {
                if o.dropped() {
                    dropped_week.add(o);
                } else {
                    done_week += 1;
                }
            }
        }
    }

    let (mut open_yours, mut open_agents) = (0i64, 0i64);
    for (i, day) in days.iter_mut().enumerate() {
        open_yours += diff_yours[i];
        open_agents += diff_agents[i];
        day.open_yours = open_yours.max(0) as u32;
        day.open_agents = open_agents.max(0) as u32;
    }

    let mut lanes = LaneCounts::default();
    let mut held_up: HashSet<&str> = HashSet::new();
    let mut holding = 0;
    for c in cards {
        match c.lane {
            Lane::Ready => lanes.ready += 1,
            Lane::Doing => lanes.doing += 1,
            Lane::Yours => lanes.yours += 1,
            Lane::Held => lanes.held += 1,
            Lane::Parked => lanes.parked += 1,
            Lane::Done if c.outcome.is_some_and(Outcome::dropped) => lanes.dropped += 1,
            Lane::Done => lanes.done += 1,
            Lane::Past => {}
        }
        if c.yours && c.asks() && !c.frees.is_empty() {
            holding += 1;
            held_up.extend(c.frees.iter().map(String::as_str));
        }
    }

    let mut projects: Vec<ProjectStat> = projects
        .into_iter()
        .map(|(name, mut p)| {
            p.name = name;
            if p.spark.is_empty() {
                p.spark = vec![0; 14];
            }
            p
        })
        .filter(|p| {
            p.open > 0
                || p.done_span > 0
                || p.dropped_span > 0
                || p.picks_taken + p.picks_passed > 0
        })
        .collect();
    projects.sort_by(|a, b| {
        (b.done_week + b.open, b.done_span)
            .cmp(&(a.done_week + a.open, a.done_span))
            .then(a.name.cmp(&b.name))
    });

    decision_hours.sort_by(f32::total_cmp);
    let picks_taken = projects.iter().map(|p| p.picks_taken).sum();
    let picks_passed = projects.iter().map(|p| p.picks_passed).sum();
    Pulse {
        picks_taken,
        picks_passed,
        days,
        punch,
        projects,
        cycle,
        lanes,
        done_week,
        dropped_week,
        added_week,
        visits_week,
        commit_share: if visits_span == 0 {
            0.0
        } else {
            visits_with_commit as f32 / visits_span as f32
        },
        decisions_open: cards.iter().filter(|c| c.decision && c.asks()).count() as u32,
        decision_hours: (!decision_hours.is_empty())
            .then(|| decision_hours[decision_hours.len() / 2]),
        decisions_done,
        decisions_dropped,
        holding,
        held_up: held_up.len() as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::{NOW, task};
    use crate::task::Annotation;

    #[test]
    fn counts_days_in_the_users_zone() {
        let chicago = Zone::Fixed(-6 * HOUR);
        // Finished at 03:00 UTC on the 18th: the evening of the 17th.
        let mut late = task("late", "Late");
        late.status = Status::Completed;
        late.entry = NOW - 5 * DAY;
        late.end = Some(NOW - 12 * HOUR);
        late.annotations = vec![Annotation {
            entry: NOW - 12 * HOUR,
            description: "done in a1b2c3d".into(),
        }];
        let mut mine = task("mine", "Playtest");
        mine.tags = vec!["me".into()];
        mine.entry = NOW - 2 * DAY;
        let snap = crate::model::build(
            &[late, mine, task("open", "Open")],
            &Default::default(),
            &Rules::default(),
            NOW,
            chicago,
        );
        let p = &snap.pulse;
        assert_eq!(p.days.len(), SPAN);
        let (today, yesterday) = (&p.days[SPAN - 1], &p.days[SPAN - 2]);
        assert_eq!((today.label.as_str(), today.weekday), ("Nov 18", 2));
        assert_eq!((yesterday.done, yesterday.visits, today.done), (1, 1, 0));
        assert_eq!((today.open_yours, today.open_agents), (1, 1));
        assert_eq!(
            p.days[SPAN - 3].open_agents,
            2,
            "the late task was still open on the 16th"
        );
        // 21:00 on a Tuesday.
        assert_eq!(p.punch[1][21], 1);
        assert_eq!(p.cycle[4].count, 1, "five days from added to done");
        assert_eq!(p.commit_share, 1.0);
        assert_eq!((p.lanes.yours, p.lanes.ready, p.lanes.open()), (1, 1, 2));
        assert_eq!(p.projects[0].name, "storefront");
        assert_eq!(
            (
                p.projects[0].open,
                p.projects[0].yours,
                p.projects[0].done_week
            ),
            (2, 1, 1)
        );
        assert_eq!(p.projects[0].spark[12], 1);
    }

    /// A ruling takes the decision tag off, so a decision that was ruled on
    /// is known by its mark, and a fork the agent settled is not one.
    #[test]
    fn a_decision_is_counted_by_its_ruling() {
        let visit = |ago: i64, text: &str| Annotation {
            entry: NOW - ago,
            description: text.into(),
        };
        let mut ruled = task("ruled", "Pick the database");
        ruled.entry = NOW - 10 * HOUR;
        ruled.annotations = vec![visit(4 * HOUR, "me: SQLite (the pick)")];
        (ruled.status, ruled.end) = (Status::Completed, Some(NOW - HOUR));
        let mut again = task("again", "Pick the port");
        again.entry = NOW - 30 * HOUR;
        again.annotations = vec![
            visit(28 * HOUR, "me: 8080 (not the pick: 80)"),
            visit(20 * HOUR, "me: 80 (the pick)"),
        ];
        let mut later = task("later", "Port the store");
        later.entry = NOW - 900 * HOUR;
        later.annotations = vec![
            visit(12 * HOUR, "asked: Which store?"),
            visit(5 * HOUR, "me: Redis (open question)"),
        ];
        let mut fork = task("fork", "Round the totals");
        fork.annotations = vec![
            visit(
                3 * HOUR,
                "went ahead: Which rule: even or up?: Half to even",
            ),
            visit(
                2 * HOUR,
                "me: kept Half to even for Which rule: even or up? (the pick)",
            ),
            visit(
                HOUR,
                "me: Up for Which rule: even or up? (not the pick: Half to even)",
            ),
        ];
        fork.entry = NOW - 90 * HOUR;
        (fork.status, fork.end) = (Status::Completed, Some(NOW - HOUR));
        let snap = crate::model::build(
            &[ruled, again, later, fork],
            &Default::default(),
            &Rules::default(),
            NOW,
            Zone::Fixed(0),
        );
        let p = &snap.pulse;
        assert_eq!(p.decisions_done, 1, "only the one ruled on and then done");
        // Open for 2, 6, 7 and 8 hours.
        assert_eq!(p.decision_hours, Some(7.0));
        assert_eq!((p.picks_taken, p.picks_passed), (3, 2));
    }

    #[test]
    fn drops_are_counted_apart_from_finished_work() {
        let zone = Zone::Fixed(0);
        let closed = |uuid: &str, status: Status, resolution: Option<&str>, lived: i64| {
            let mut t = task(uuid, uuid);
            t.status = status;
            t.end = Some(NOW - HOUR);
            t.entry = NOW - HOUR - lived;
            t.resolution = resolution.map(String::from);
            t
        };
        let mut ruled = closed("ruled", Status::Deleted, Some("wont"), 2 * DAY);
        ruled.tags = vec!["decision".into()];
        let tasks = [
            closed("done", Status::Completed, None, 2 * HOUR),
            closed("wont", Status::Deleted, Some("wont"), 30 * DAY),
            closed("bad", Status::Deleted, Some("invalid"), 2 * HOUR),
            closed("twin", Status::Deleted, Some("duplicate"), 2 * HOUR),
            closed("lost", Status::Deleted, None, 2 * HOUR),
            ruled,
        ];
        let snap = crate::model::build(&tasks, &Default::default(), &Rules::default(), NOW, zone);
        let p = &snap.pulse;
        let today = &p.days[SPAN - 1];
        assert_eq!(today.done, 1, "only the finished task counts as finished");
        assert_eq!(
            today.drops,
            Drops {
                wont: 2,
                invalid: 1,
                duplicate: 1,
                dropped: 1
            }
        );
        assert_eq!((p.done_week, p.dropped_week.total()), (1, 5));
        assert_eq!((p.lanes.done, p.lanes.dropped), (1, 5));
        assert_eq!((p.cycle[1].count, p.cycle[1].drops), (1, 3));
        assert_eq!(p.cycle[5].drops, 1, "the stale drop lived over a week");
        assert_eq!((p.decisions_done, p.decisions_dropped.wont), (0, 1));
        assert_eq!(
            p.decision_hours,
            Some(48.0),
            "a ruling to leave it still settles it"
        );
        assert_eq!(
            (p.projects[0].done_span, p.projects[0].dropped_span),
            (1, 5)
        );
    }

    #[test]
    fn open_counts_and_slots_match_reference_across_window_edges() {
        let zone = Zone::Fixed(-6 * HOUR);
        let today = zone.day(NOW);
        let first = today - SPAN as i64 + 1;
        let end_of = |i: usize| zone.day_start(first + i as i64 + 1).min(NOW);
        let mk = |id: &str, entry: i64, end: Option<i64>, yours: bool, status: Status| {
            let mut t = task(id, id);
            t.entry = entry;
            t.end = end;
            t.status = status;
            if yours {
                t.tags = vec!["me".into()];
            }
            t
        };
        let tasks = [
            mk(
                "edge0",
                end_of(0) - HOUR,
                Some(end_of(0)),
                false,
                Status::Completed,
            ),
            mk(
                "exact01",
                end_of(0),
                Some(end_of(1)),
                true,
                Status::Completed,
            ),
            mk(
                "old",
                zone.day_start(first) - 10 * DAY,
                Some(zone.day_start(first) - DAY),
                false,
                Status::Completed,
            ),
            mk(
                "long",
                zone.day_start(first) - 5 * DAY,
                None,
                true,
                Status::Pending,
            ),
            mk("zero", end_of(5), Some(end_of(5)), false, Status::Deleted),
            mk("rec", zone.day_start(first), None, false, Status::Recurring),
            mk(
                "late",
                zone.day_start(first + 40),
                None,
                false,
                Status::Pending,
            ),
            {
                let mut t = mk(
                    "post",
                    zone.day_start(first) - 20 * DAY,
                    Some(zone.day_start(first) - 10 * DAY),
                    false,
                    Status::Completed,
                );
                t.annotations = vec![Annotation {
                    entry: NOW - HOUR,
                    description: "note in a1b2c3d".into(),
                }];
                t
            },
            {
                let mut t = mk("skew", NOW - 2 * DAY, None, false, Status::Pending);
                t.annotations = vec![Annotation {
                    entry: NOW + 2 * DAY,
                    description: "ahead".into(),
                }];
                t
            },
        ];
        let rules = Rules::default();
        let got = build(&tasks, &[], &rules, NOW, zone);
        assert_eq!(got.days[SPAN - 1].visits, 1, "post-close visit counted");
        assert_eq!(
            got.punch[weekday(zone.day(NOW + 2 * DAY))][zone.hour(NOW + 2 * DAY)],
            1
        );
        for (i, day) in got.days.iter().enumerate() {
            let end = end_of(i);
            let mut exp_y = 0u32;
            let mut exp_a = 0u32;
            for t in tasks.iter().filter(|t| t.status != Status::Recurring) {
                if t.entry <= end && t.end.is_none_or(|e| e > end) {
                    if rules.yours(t) {
                        exp_y += 1;
                    } else {
                        exp_a += 1;
                    }
                }
            }
            assert_eq!(
                (day.open_yours, day.open_agents),
                (exp_y, exp_a),
                "mismatch on day {i} ({})",
                day.label
            );
        }
        // Check DST windows in the machine's local zone (Nov 1 fall-back / Mar 8 spring-forward).
        for now in [1_793_606_400i64, 1_773_043_200i64] {
            let local_today = Zone::Local.day(now);
            let local_first = local_today - SPAN as i64 + 1;
            let local_tasks = [
                mk(
                    "dst-open",
                    Zone::Local.day_start(local_first + 10) - 1,
                    Some(Zone::Local.day_start(local_first + 40)),
                    false,
                    Status::Completed,
                ),
                mk(
                    "dst-mid",
                    Zone::Local.day_start(local_first + 40),
                    None,
                    true,
                    Status::Pending,
                ),
            ];
            let p = build(&local_tasks, &[], &rules, now, Zone::Local);
            for (i, day) in p.days.iter().enumerate() {
                let end = Zone::Local.day_start(local_first + i as i64 + 1).min(now);
                let mut exp_y = 0u32;
                let mut exp_a = 0u32;
                for t in &local_tasks {
                    if t.entry <= end && t.end.is_none_or(|e| e > end) {
                        if rules.yours(t) {
                            exp_y += 1;
                        } else {
                            exp_a += 1;
                        }
                    }
                }
                assert_eq!((day.open_yours, day.open_agents), (exp_y, exp_a));
            }
            let expected_done_slot =
                (Zone::Local.day(Zone::Local.day_start(local_first + 40)) - local_first) as usize;
            assert_eq!(p.days[expected_done_slot].done, 1);
        }
    }
}
