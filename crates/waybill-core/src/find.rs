//! Searching the list before adding to it. Every word must appear somewhere
//! in a task (title, ref, project, visits or note), case aside, so a search
//! narrows as words are added.

use crate::model::{Lane, Outcome, Snapshot};
use crate::task::{Status, Task};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    pub uuid: String,
    pub title: String,
    pub project: String,
    /// `open`, `done` or `dropped`.
    pub status: &'static str,
    /// How a closed task ended.
    pub outcome: Option<Outcome>,
    /// The board lane, for open and recently closed tasks.
    pub lane: Option<Lane>,
    /// When a closed task closed.
    pub end: Option<i64>,
    /// Where the words turned up: `title`, `ref`, `project`, `visit`, `note`.
    pub matched: Vec<&'static str>,
}

/// Whether `project` is `filter` or sits under it (`plos` takes `plos.db`).
pub fn in_family(project: &str, filter: &str) -> bool {
    project == filter
        || project
            .strip_prefix(filter)
            .is_some_and(|r| r.starts_with('.'))
}

/// Open tasks first, most urgent first; then (with `closed`) closed ones,
/// finished and dropped, latest first. `note` gives a task's note text.
pub fn search(
    tasks: &[Task],
    snap: &Snapshot,
    note: impl Fn(&str) -> Option<String>,
    words: &[String],
    project: Option<&str>,
    closed: bool,
) -> Vec<Found> {
    let words: Vec<String> = words
        .iter()
        .flat_map(|w| w.split_whitespace())
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let lanes: HashMap<&str, Lane> = snap
        .cards
        .iter()
        .map(|c| (c.uuid.as_str(), c.lane))
        .collect();
    let mut hits: Vec<(&Task, Found)> = Vec::new();
    for t in tasks {
        let outcome = Outcome::of(t);
        let done = outcome.is_some();
        if !(t.open() || (closed && done)) || t.status == Status::Recurring {
            continue;
        }
        let proj = t.project.as_deref().unwrap_or("");
        if project.is_some_and(|f| !in_family(proj, f)) {
            continue;
        }
        let title_lc = t.description.to_lowercase();
        let ref_lc = t.reference.as_deref().map(str::to_lowercase);
        let proj_lc = proj.to_lowercase();
        let visits_lc: Vec<String> = t
            .annotations
            .iter()
            .map(|a| a.description.to_lowercase())
            .collect();

        let (mut hit_title, mut hit_ref, mut hit_proj, mut hit_visit) =
            (false, false, false, false);
        let mut remaining: Vec<&str> = Vec::new();
        for w in &words {
            let ws = w.as_str();
            let in_title = title_lc.contains(ws);
            let in_ref = ref_lc.as_deref().is_some_and(|r| r.contains(ws));
            let in_proj = proj_lc.contains(ws);
            let in_visit = visits_lc.iter().any(|v| v.contains(ws));
            hit_title |= in_title;
            hit_ref |= in_ref;
            hit_proj |= in_proj;
            hit_visit |= in_visit;
            if !(in_title || in_ref || in_proj || in_visit) {
                remaining.push(ws);
            }
        }
        // Only read the note file when at least one word missed the cheap fields.
        let hit_note = if remaining.is_empty() {
            false
        } else {
            let Some(text) = note(&t.uuid) else {
                continue;
            };
            let note_lc = text.to_lowercase();
            if !remaining.iter().all(|w| note_lc.contains(w)) {
                continue;
            }
            true
        };
        let mut matched = Vec::with_capacity(5);
        if hit_title {
            matched.push("title");
        }
        if hit_ref {
            matched.push("ref");
        }
        if hit_proj {
            matched.push("project");
        }
        if hit_visit {
            matched.push("visit");
        }
        if hit_note {
            matched.push("note");
        }
        hits.push((
            t,
            Found {
                uuid: t.uuid.clone(),
                title: t.description.clone(),
                project: proj.to_string(),
                status: match outcome {
                    None => "open",
                    Some(Outcome::Done) => "done",
                    Some(_) => "dropped",
                },
                outcome,
                lane: lanes.get(t.uuid.as_str()).copied(),
                end: if done { t.end } else { None },
                matched,
            },
        ));
    }
    hits.sort_by(|(a, _), (b, _)| {
        b.open()
            .cmp(&a.open())
            // An open task has no end, and a closed one's urgency is history.
            .then(b.end.cmp(&a.end))
            .then(b.urgency.total_cmp(&a.urgency))
    });
    hits.into_iter().map(|(_, f)| f).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::task;

    #[test]
    fn every_word_must_land_somewhere() {
        let mut cart = task("cart", "Wire the cart total");
        cart.project = Some("plos.db".into());
        cart.reference = Some("checkout".into());
        cart.urgency = 2.0;
        let mut loot = task("loot", "Roll loot tables");
        loot.project = Some("etb".into());
        loot.urgency = 9.0;
        let mut old = task("old", "Wire the old cart");
        old.status = Status::Completed;
        old.end = Some(5);
        let mut gone = task("gone", "Wire a deleted cart");
        gone.status = Status::Deleted;
        // Closed first, however urgent it was.
        (gone.end, gone.urgency) = (Some(4), 9.0);
        let tasks = [cart, loot, old, gone];
        let snap = Snapshot::failed(0, crate::clock::Zone::Fixed(0), String::new());
        let note = |u: &str| (u == "loot").then(|| "The CART drop table".to_string());
        let w = |s: &str| vec![s.to_string()];

        let found = search(&tasks, &snap, note, &w("cart"), None, false);
        let uuids: Vec<&str> = found.iter().map(|f| f.uuid.as_str()).collect();
        // The more urgent open task first; closed ones left out.
        assert_eq!(uuids, ["loot", "cart"]);
        assert_eq!(found[0].matched, ["note"]);

        let found = search(&tasks, &snap, note, &w("wire CHECKOUT"), None, false);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].matched, ["title", "ref"]);

        let found = search(&tasks, &snap, note, &w("wire cart"), None, true);
        let uuids: Vec<&str> = found.iter().map(|f| f.uuid.as_str()).collect();
        assert_eq!(
            uuids,
            ["cart", "old", "gone"],
            "a drop is a closed task too"
        );
        assert_eq!(found[1].status, "done");
        assert_eq!(
            (found[2].status, found[2].outcome),
            ("dropped", Some(Outcome::Dropped))
        );

        assert!(search(&tasks, &snap, note, &w("cart"), Some("plos"), false).len() == 1);
        assert!(search(&tasks, &snap, note, &w("cart"), Some("plo"), false).is_empty());
        assert!(search(&tasks, &snap, note, &[], None, true).is_empty());
    }

    #[test]
    fn notes_are_read_only_when_cheap_fields_miss_a_word() {
        let mut hit = task("hit", "Wire the cart total");
        hit.reference = Some("checkout".into());
        let miss = task("miss", "Roll loot tables");
        let tasks = [hit, miss];
        let snap = Snapshot::failed(0, crate::clock::Zone::Fixed(0), String::new());
        let calls = std::cell::RefCell::new(Vec::<String>::new());
        let note = |u: &str| {
            calls.borrow_mut().push(u.to_string());
            (u == "miss").then(|| "cart note".to_string())
        };
        let found = search(
            &tasks,
            &snap,
            note,
            &["wire".into(), "cart".into()],
            None,
            false,
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].uuid, "hit");
        assert_eq!(found[0].matched, ["title"]);
        assert_eq!(
            *calls.borrow(),
            ["miss"],
            "note must not be read when title already matched every word"
        );
    }
}
