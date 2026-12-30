//! The whole protocol against a real `task` binary and a throwaway
//! database. Skipped without Taskwarrior 3 (never
//! in CI, outside Windows).

use std::path::{Path, PathBuf};
use std::sync::Once;
use waybill_core::act::{self, Change, NewTask};
use waybill_core::agent::{self, Ask, Desk, NoteEdit};
use waybill_core::claim::{self, Claim, HoldState};
use waybill_core::clock::{self, Zone};
use waybill_core::config::Config;
use waybill_core::model::{Card, Kind, Lane, Outcome};
use waybill_core::say::{self, Action};

/// A throwaway folder for one test, or `None` without Taskwarrior 3 to test
/// against. The builder image the pre-push checks run in has it, so a skip
/// there is a failure: a test nobody runs looks just like one that passes.
fn scratch(name: &str) -> Option<PathBuf> {
    static RUNTIME: Once = Once::new();
    RUNTIME.call_once(|| {
        let run = std::env::temp_dir().join(format!("waybill-e2e-run-{}", std::process::id()));
        // Claims and the write lock go to a throwaway folder too.
        // SAFETY: every test comes through here before it reads the
        // environment or starts a process, and waits for this to finish.
        unsafe { std::env::set_var("WAYBILL_RUNTIME_DIR", run) };
    });
    let three = std::process::Command::new("task")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.stdout.starts_with(b"3"));
    if !three {
        assert!(
            cfg!(windows) || std::env::var_os("LAMPROOM_BUILDER").is_none(),
            "the builder image needs Taskwarrior 3 for this test"
        );
        eprintln!("skipped: no Taskwarrior 3");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("waybill-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    Some(dir)
}

/// A list with every field the taskrc should define.
fn full(dir: &Path) -> Desk {
    let desk = desk(dir);
    let rc = dir.join("taskrc");
    let text = std::fs::read_to_string(&rc).unwrap();
    std::fs::write(
        rc,
        text + "uda.resolution.type=string\nuda.dupof.type=string\n",
    )
    .unwrap();
    desk
}

fn file(desk: &Desk, title: &str, tags: &[&str]) -> String {
    act::add(
        &desk.cfg,
        &NewTask {
            title: title.into(),
            project: Some("storefront".into()),
            priority: Some('M'),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..Default::default()
        },
    )
    .unwrap()
}

fn card(desk: &Desk, uuid: &str) -> Card {
    desk.snapshot(clock::now())
        .unwrap()
        .card(uuid)
        .unwrap()
        .clone()
}

fn pick(pick: &str, other: &str) -> Ask {
    Ask {
        options: vec![other.into()],
        pick: Some(pick.into()),
        why: Some("it is the usual one".into()),
        ..Default::default()
    }
}

fn says(r: anyhow::Result<impl std::fmt::Debug>, words: &str) {
    let e = r.unwrap_err().to_string();
    assert!(e.contains(words), "{e:?} does not say {words:?}");
}

fn desk(dir: &Path) -> Desk {
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(
        dir.join("taskrc"),
        format!(
            "data.location={}\nuda.ref.type=string\nuda.ref.label=Ref\nnews.version=3.5.0\n",
            dir.join("data").display()
        ),
    )
    .unwrap();
    let mut cfg = Config::default();
    cfg.task.command = format!("task rc:{}", dir.join("taskrc").display());
    Desk {
        notes: Some(dir.join("data/notes")),
        cfg,
        zone: Zone::Local,
    }
}

#[test]
fn an_agent_and_a_person_work_a_list() {
    let Some(dir) = scratch("protocol") else {
        return;
    };
    let desk = desk(&dir);
    let cfg = &desk.cfg;
    let now = clock::now();

    let add = |title: &str, tags: &[&str], after: &[&str], priority: char| {
        act::add(
            cfg,
            &NewTask {
                title: title.into(),
                project: Some("storefront".into()),
                priority: Some(priority),
                tags: tags.iter().map(|t| t.to_string()).collect(),
                reference: Some("cart".into()),
                after: after.iter().map(|u| u.to_string()).collect(),
            },
        )
        .unwrap()
    };
    let play = add("Playtest the cart", &["me"], &[], 'H');
    let build = add("Build the receipt", &[], &[&play], 'M');
    let free = add("Fix a typo: it's wrong -- everywhere", &[], &[], 'L');
    assert!(act::is_uuid(&play) && play != build);

    let snap = desk.snapshot(now).unwrap();
    assert_eq!(snap.card(&play).unwrap().lane, Lane::Yours);
    assert_eq!(
        snap.card(&play).unwrap().frees,
        std::slice::from_ref(&build)
    );
    assert_eq!(snap.card(&build).unwrap().lane, Lane::Held);
    let typo = snap.card(&free).unwrap();
    assert_eq!(typo.title, "Fix a typo: it's wrong -- everywhere");
    assert_eq!(typo.reference.as_deref(), Some("cart"));

    // Looking first changes nothing.
    let peek = agent::next(&desk, None, true, now).unwrap();
    assert_eq!(peek.task.as_ref().unwrap().uuid, free);
    assert!(!peek.started);
    assert_eq!(
        desk.snapshot(now).unwrap().card(&free).unwrap().lane,
        Lane::Ready
    );

    // The agent picks the only ready task, and it is held under a claim.
    let next = agent::next(&desk, Some("storefront"), false, now).unwrap();
    let brief = next.task.unwrap();
    assert_eq!(
        (brief.uuid.as_str(), next.started, next.ready),
        (free.as_str(), true, 0)
    );
    assert!(
        brief
            .note
            .as_deref()
            .unwrap()
            .ends_with(&format!("{free}.md"))
    );
    let snap = desk.snapshot(now).unwrap();
    let held = snap.card(&free).unwrap();
    assert_eq!(held.lane, Lane::Doing);
    assert_eq!(held.hold.as_ref().unwrap().state, HoldState::Held);
    assert!(
        agent::next(&desk, None, false, now).unwrap().task.is_none(),
        "nothing else is ready"
    );
    assert!(
        agent::start(&desk, &free[..8], false, now).is_err(),
        "a held task is not taken by accident"
    );

    agent::visit(&desk, &free[..8], "fixed in a1b2c3d;\n  docs next", now).unwrap();
    let closed = agent::done(&desk, &free, Some("done (a1b2c3d)"), now).unwrap();
    assert!(closed.freed.is_empty());
    let snap = desk.snapshot(now).unwrap();
    let finished = snap.card(&free).unwrap();
    assert_eq!(finished.lane, Lane::Done);
    assert_eq!(finished.visits.len(), 2);
    assert_eq!(finished.visits[0].text, "fixed in a1b2c3d; docs next");
    assert!(
        claim::list().iter().all(|c| c.uuid != free),
        "finishing drops the claim"
    );

    // The person finishes their playtest, which frees the build.
    let closed = agent::done(&desk, &play, None, now).unwrap();
    assert_eq!(closed.freed.len(), 1);
    assert_eq!(closed.freed[0].uuid, build);
    assert_eq!(
        desk.snapshot(now).unwrap().card(&build).unwrap().lane,
        Lane::Ready
    );

    // A start whose session is gone is cleared by the next pick.
    act::start(cfg, &build).unwrap();
    assert_eq!(
        desk.snapshot(now)
            .unwrap()
            .card(&build)
            .unwrap()
            .hold
            .as_ref()
            .unwrap()
            .state,
        HoldState::Unclaimed
    );
    claim::write_in(
        &claim::dir(),
        &Claim {
            uuid: build.clone(),
            pid: Some(i32::MAX),
            born: Some(1),
            who: "claude in storefront (main)".into(),
            session: String::new(),
            cwd: String::new(),
            since: now,
            touched: now,
            ns: String::new(),
            person: false,
        },
    )
    .unwrap();
    let next = agent::next(&desk, None, false, now).unwrap();
    assert_eq!(next.cleared.len(), 1);
    assert!(next.cleared[0].why.contains("claude in storefront"));
    assert!(
        next.task.is_none(),
        "the cleared task waits for a look at its repo"
    );
    let snap = desk.snapshot(now).unwrap();
    let cleared = snap.card(&build).unwrap();
    assert_eq!(cleared.lane, Lane::Ready);
    assert!(
        cleared
            .visits
            .last()
            .unwrap()
            .text
            .starts_with("stopped: the session")
    );

    // An agent asks; the person rules; the task goes back to the agents.
    let asked = agent::ask_new(
        &desk,
        NewTask {
            title: "Pick the launch discount".into(),
            project: Some("storefront".into()),
            priority: Some('M'),
            ..Default::default()
        },
        &agent::Ask {
            options: vec!["No discount".into()],
            pick: Some("10% for a week".into()),
            why: Some("It worked last time.".into()),
            context: Some("Launch is Friday.".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let note = act::read_note(desk.notes.as_ref().unwrap(), &asked.uuid).unwrap();
    let choices = waybill_core::note::choices(&note);
    assert_eq!(choices.options, ["10% for a week", "No discount"]);
    assert_eq!(choices.pick.as_deref(), Some("10% for a week"));
    assert_eq!(choices.why.as_deref(), Some("It worked last time."));
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&asked.uuid).unwrap();
    assert!(card.decision && card.yours && card.has_note);
    assert_eq!(
        card.pick.as_deref(),
        Some("10% for a week"),
        "the read fills in the pick"
    );
    agent::rule(&desk, &asked.uuid, "10% for a week", now).unwrap();
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&asked.uuid).unwrap();
    assert!(!card.decision && !card.yours);
    assert_eq!(card.lane, Lane::Ready);
    assert_eq!(
        card.visits[0].text, "Me: 10% for a week (the pick)",
        "the ruling says it took the pick, for the take rate"
    );
    assert!(
        snap.log
            .iter()
            .any(|e| e.uuid == asked.uuid && e.kind == Kind::Ruling)
    );
    assert!(
        act::read_note(desk.notes.as_ref().unwrap(), &asked.uuid)
            .unwrap()
            .contains("## Decided 2")
    );

    // Changes by hand: priority, a tag, a wait.
    act::modify(
        cfg,
        &build,
        &[
            Change::Priority('H'),
            Change::AddTag("me".into()),
            Change::Wait("someday".into()),
        ],
    )
    .unwrap();
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&build).unwrap();
    assert_eq!(
        (card.priority, card.yours, card.lane),
        ('H', true, Lane::Parked)
    );
    act::modify(
        cfg,
        &build,
        &[Change::Wait(String::new()), Change::DropTag("me".into())],
    )
    .unwrap();
    assert_eq!(
        desk.snapshot(now).unwrap().card(&build).unwrap().lane,
        Lane::Ready
    );

    // An edit holds each change to the house rules and logs what it did.
    let refused = agent::edit(
        &desk,
        &build[..8],
        &[Change::AddTag("urgent".into())],
        false,
        now,
    );
    assert!(refused.unwrap_err().to_string().contains("+urgent"));
    let edited = agent::edit(
        &desk,
        &build[..8],
        &[
            Change::Title("Build the receipt: +bug project:x status:deleted".into()),
            Change::Ref(String::new()),
            Change::AddTag("bug".into()),
        ],
        false,
        now,
    )
    .unwrap();
    assert_eq!(
        edited.changes,
        [
            "title \"Build the receipt: +bug project:x status:deleted\"",
            "ref cleared",
            "+bug",
        ]
    );
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&build).unwrap();
    assert_eq!(
        card.title,
        "Build the receipt: +bug project:x status:deleted"
    );
    assert_eq!(
        (card.project.as_str(), card.lane),
        ("storefront", Lane::Ready)
    );
    assert_eq!(card.reference, None);
    assert_eq!(card.tags, ["bug"]);
    assert!(
        card.visits
            .last()
            .unwrap()
            .text
            .starts_with("edited: title")
    );

    // A note: looking writes nothing, set heads it with the title, append adds.
    use waybill_core::agent::NoteEdit;
    let looked = agent::note(&desk, &build[..8], NoteEdit::Look, now).unwrap();
    assert!(!looked.exists && looked.changed.is_none());
    assert!(looked.path.ends_with(&format!("{build}.md")));
    assert!(agent::note(&desk, &build[..8], NoteEdit::Append("  "), now).is_err());
    agent::note(&desk, &build[..8], NoteEdit::Append("Context first."), now).unwrap();
    let set = agent::note(&desk, &build, NoteEdit::Set("Print the receipt."), now).unwrap();
    assert_eq!(set.changed, Some("set"));
    let appended = agent::note(
        &desk,
        &build[..8],
        NoteEdit::Append("## Found\n\nThe printer."),
        now,
    )
    .unwrap();
    assert_eq!(
        appended.text.as_deref(),
        Some(
            "# Build the receipt: +bug project:x status:deleted\n\nPrint the receipt.\n\n## Found\n\nThe printer.\n"
        )
    );
    assert!(desk.snapshot(now).unwrap().card(&build).unwrap().has_note);

    // A drop needs its fields in the taskrc, or Taskwarrior would write
    // `resolution:wont` over the title. Without them it refuses, untouched.
    let ship = add("Ship the receipt", &[], &[&build], 'M');
    let refused = agent::drop(
        &desk,
        &build[..8],
        Outcome::Wont,
        None,
        Some("not now"),
        now,
    );
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("uda.resolution.type")
    );
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&build).unwrap();
    assert!(card.outcome.is_none() && card.title.starts_with("Build the receipt"));
    assert!(
        card.visits.iter().all(|v| v.text != "not now"),
        "nothing half done"
    );
    let rc = dir.join("taskrc");
    let mut text = std::fs::read_to_string(&rc).unwrap();
    text.push_str("uda.resolution.type=string\nuda.dupof.type=string\n");
    std::fs::write(&rc, text).unwrap();

    // Dropping an open task frees what waits on it and tells it why.
    let dropped = agent::drop(
        &desk,
        &build[..8],
        Outcome::Wont,
        None,
        Some("not now"),
        now,
    )
    .unwrap();
    assert_eq!((dropped.was, dropped.freed.len()), (None, 1));
    assert_eq!(dropped.freed[0].uuid, ship);
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&build).unwrap();
    assert_eq!((card.lane, card.outcome), (Lane::Done, Some(Outcome::Wont)));
    assert_eq!(card.visits.last().unwrap().text, "not now");
    assert_eq!(snap.pulse.lanes.dropped, 1);
    let ship_card = snap.card(&ship).unwrap();
    assert_eq!(ship_card.lane, Lane::Ready);
    assert!(ship_card.visits[0].text.contains("dropped as won't do"));
    assert!(
        snap.log.iter().any(|e| e.uuid == build
            && e.kind == Kind::Dropped
            && e.outcome == Some(Outcome::Wont))
    );

    // A task closed as done can turn out to be a drop: it keeps its close
    // time. A duplicate names the card that covers it.
    let before = desk.snapshot(now).unwrap().card(&free).unwrap().ended;
    let d = agent::drop(
        &desk,
        &free[..8],
        Outcome::Duplicate,
        Some(&ship[..8]),
        None,
        now,
    )
    .unwrap();
    assert_eq!(d.was, Some(Outcome::Done));
    assert_eq!(
        d.dup_of.as_ref().map(|n| n.uuid.as_str()),
        Some(ship.as_str())
    );
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&free).unwrap();
    assert_eq!(card.outcome, Some(Outcome::Duplicate));
    assert_eq!(card.dup_of.as_deref(), Some(ship.as_str()));
    assert_eq!(card.ended, before, "reclassifying keeps the day it closed");
    // A drop can change reason, but not to the one it has.
    assert!(agent::drop(&desk, &build, Outcome::Wont, None, None, now).is_err());
    agent::drop(&desk, &build, Outcome::Invalid, None, None, now).unwrap();
    assert_eq!(
        desk.snapshot(now).unwrap().card(&build).unwrap().outcome,
        Some(Outcome::Invalid)
    );
    assert!(
        agent::done(&desk, &build, None, now).is_err(),
        "a drop is closed"
    );

    // An agent settles two forks itself and keeps working; the person
    // overturns one, which files the rework, and keeps the other.
    let wire = add("Wire the cart", &[], &[], 'M');
    let fork = |question: &str, pick: &str, other: &str| {
        agent::heads_up(
            &desk,
            &wire[..8],
            question,
            &agent::Ask {
                options: vec![other.into()],
                pick: Some(pick.into()),
                why: Some("it is what the ledger does".into()),
                ..Default::default()
            },
            now,
        )
        .unwrap()
    };
    fork(
        "Pick the rounding rule",
        "Round half to even",
        "Odd cent to the largest line",
    );
    fork("Name the total column", "total", "sum");
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&wire).unwrap();
    assert_eq!(card.lane, Lane::Ready, "a heads-up blocks nothing");
    assert!(card.flagged && card.tags.is_empty());
    assert_eq!(card.heads_ups.len(), 2);
    assert_eq!(card.heads_ups[0].pick, "Round half to even");
    assert!(
        agent::heads_up(&desk, &wire, "Q", &agent::Ask::default(), now).is_err(),
        "a heads-up needs a pick"
    );

    let o = agent::overturn(&desk, &wire[..8], "odd cent to the largest line", now).unwrap();
    assert_eq!(o.now, "Odd cent to the largest line");
    let snap = desk.snapshot(now).unwrap();
    let rework = snap.card(&o.follow_up.uuid).unwrap();
    assert_eq!(
        (rework.lane, rework.waits_on.as_slice()),
        (Lane::Held, std::slice::from_ref(&wire)),
        "the rework waits for the task it changes"
    );
    let card = snap.card(&wire).unwrap();
    assert_eq!(card.heads_ups.len(), 1, "one still waits");
    assert!(card.flagged);
    assert!(
        card.visits
            .iter()
            .any(|v| v.text.ends_with("(not the pick: Round half to even)"))
    );
    agent::keep(&desk, &wire[..8], now).unwrap();
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&wire).unwrap();
    assert!(
        card.heads_ups.is_empty() && !card.flagged,
        "nothing waits, so no tag"
    );
    assert!(
        agent::keep(&desk, &wire, now).is_err(),
        "nothing left to keep"
    );
    let p = snap
        .pulse
        .projects
        .iter()
        .find(|p| p.name == "storefront")
        .unwrap();
    assert_eq!((p.picks_taken, p.picks_passed), (2, 1));

    // One nobody looks at settles after three days, at the next pick.
    fork("Pick the cart icon", "a basket", "a bag");
    let later = now + (waybill_core::model::SETTLE_DAYS + 1) * clock::DAY;
    assert!(
        desk.snapshot(later)
            .unwrap()
            .card(&wire)
            .unwrap()
            .heads_ups
            .is_empty(),
        "an old heads-up no longer waits"
    );
    let n = agent::next(&desk, Some("nothing-here"), false, later).unwrap();
    assert_eq!(n.settled.len(), 1);
    let snap = desk.snapshot(later).unwrap();
    assert!(!snap.card(&wire).unwrap().flagged);
    let md = act::read_note(desk.notes.as_ref().unwrap(), &wire).unwrap();
    assert!(md.contains("Settled "), "{md}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn text_goes_in_word_for_word() {
    let Some(dir) = scratch("text") else { return };
    let desk = full(&dir);
    let texts = [
        "urgency",
        "status",
        "\"quoted\"",
        "'single'",
        "\"a\" and \"b\"",
        "strip \\u001b[31m from the log",
        "C:\\new\\table",
        ";/x/\\u001ba+tag",
        "U+001b is escape",
        "path/U+12345",
        "ends in \\",
        "due:friday +x project:y",
        "the --force flag",
        "rc.data.location=/tmp",
        "2+2 is (four)",
        "héllo 😀 ‘x’",
    ];
    for text in texts {
        let uuid = file(&desk, text, &[]);
        assert_eq!(card(&desk, &uuid).title, text, "added");
        act::modify(&desk.cfg, &uuid, &[Change::Title("plain".into())]).unwrap();
        act::modify(
            &desk.cfg,
            &uuid,
            &[Change::Title(text.into()), Change::AddTag("bug".into())],
        )
        .unwrap();
        act::annotate(&desk.cfg, &uuid, "before").unwrap();
        act::annotate(&desk.cfg, &uuid, text).unwrap();
        let c = card(&desk, &uuid);
        assert_eq!(c.title, text, "edited");
        assert!(
            c.visits.iter().any(|v| v.text == text),
            "{text}: {:?}",
            c.visits
        );
        assert!(c.visits.iter().any(|v| v.text == "before"), "{text}");
        assert_eq!(
            (c.tags, c.project.as_str()),
            (vec!["bug".into()], "storefront")
        );
    }
    // A pasted color code never reaches the list, and one that got there
    // some other way does not hide it.
    let uuid = file(&desk, "tests \u{1b}[31mred\u{1b}[0m", &[]);
    assert_eq!(card(&desk, &uuid).title, "tests [31mred [0m");
    act::annotate(&desk.cfg, &uuid, "\u{1b}[32mok\u{7}").unwrap();
    assert_eq!(card(&desk, &uuid).visits[0].text, "[32mok");
    let raw = std::process::Command::new("task")
        .arg(format!("rc:{}", dir.join("taskrc").display()))
        .args([
            "rc.confirmation=off",
            uuid.as_str(),
            "annotate",
            "--",
            "raw \u{1b}[31m",
        ])
        .output()
        .unwrap();
    assert!(raw.status.success());
    assert!(
        card(&desk, &uuid)
            .visits
            .iter()
            .any(|v| v.text.contains("[31m"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fields_the_taskrc_lacks_and_names_it_owns_are_refused() {
    let Some(dir) = scratch("fields") else { return };
    let desk = full(&dir);
    let uuid = file(&desk, "Precious title", &[]);
    std::fs::write(
        dir.join("taskrc"),
        format!(
            "data.location={}\nnews.version=3.5.0\n",
            dir.join("data").display()
        ),
    )
    .unwrap();
    let edit = |c: Change| agent::edit(&desk, &uuid, &[c], true, clock::now());
    says(edit(Change::Ref("cart".into())), "uda.ref.type");
    says(edit(Change::AddTag("2fa".into())), "not a tag");
    says(
        edit(Change::Project("status".into())),
        "Taskwarrior's fields",
    );
    let mut new = NewTask {
        title: "Marked".into(),
        reference: Some("cart".into()),
        ..Default::default()
    };
    says(act::add(&desk.cfg, &new), "uda.ref.type");
    new.reference = Some("description".into());
    says(act::add(&desk.cfg, &new), "Taskwarrior's fields");
    let snap = desk.snapshot(clock::now()).unwrap();
    assert_eq!(snap.cards.len(), 1);
    assert_eq!(snap.cards[0].title, "Precious title");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_closed_card_stays_closed() {
    let Some(dir) = scratch("closed") else { return };
    let desk = full(&dir);
    let now = clock::now();
    let (a, b) = (file(&desk, "Finish me", &[]), file(&desk, "Drop me", &[]));
    agent::done(&desk, &a, None, now).unwrap();
    agent::drop(&desk, &b, Outcome::Wont, None, None, now).unwrap();
    for u in [&a, &b] {
        for action in [
            Action::Start(u.clone()),
            Action::Stop(u.clone()),
            Action::Hands(u.clone(), true),
            Action::Priority(u.clone(), 'H'),
            Action::Park(u.clone(), "friday".into()),
            Action::Rule(u.clone(), "X".into()),
            Action::Done(u.clone(), String::new()),
        ] {
            let words = format!("{action:?}");
            let r = say::perform(&desk, action, now);
            assert!(r.is_err(), "{words} went through on a closed card");
        }
        says(agent::start(&desk, u, true, now), "already closed");
        says(
            agent::ask_about(&desk, u, &pick("A", "B"), now),
            "already closed",
        );
        // Closed between the read and the start.
        assert!(act::start(&desk.cfg, u).is_err());
        let c = card(&desk, u);
        assert!(c.ended.is_some() && c.started.is_none());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sessions_at_once_get_different_tasks() {
    let Some(dir) = scratch("race") else { return };
    let desk = full(&dir);
    for i in 0..5 {
        file(&desk, &format!("Task {i}"), &[]);
    }
    let now = clock::now();
    let got: Vec<Option<String>> = std::thread::scope(|s| {
        let runs: Vec<_> = (0..6)
            .map(|_| {
                s.spawn(|| {
                    let n = agent::next(&desk, None, false, now).unwrap();
                    n.task.map(|t| t.uuid)
                })
            })
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let mut taken: Vec<&String> = got.iter().flatten().collect();
    taken.sort();
    taken.dedup();
    assert_eq!(taken.len(), 5, "five tasks, each taken once: {got:?}");

    // Visits and note additions made at once are all kept.
    let uuid = taken[0].clone();
    std::thread::scope(|s| {
        for i in 0..6 {
            let (desk, uuid) = (&desk, &uuid);
            s.spawn(move || {
                agent::visit(desk, uuid, &format!("visit {i}"), now).unwrap();
                let more = format!("addition {i}");
                agent::note(desk, uuid, agent::NoteEdit::Append(&more), now).unwrap();
            });
        }
    });
    let c = card(&desk, &uuid);
    let note = act::read_note(desk.notes.as_ref().unwrap(), &uuid).unwrap();
    for i in 0..6 {
        assert!(c.visits.iter().any(|v| v.text == format!("visit {i}")));
        assert!(note.contains(&format!("addition {i}")), "{note}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_second_question_is_its_own() {
    let Some(dir) = scratch("ask") else { return };
    let desk = full(&dir);
    let now = clock::now();
    let uuid = file(&desk, "Pick the database", &[]);
    agent::start(&desk, &uuid, false, now).unwrap();
    agent::ask_about(&desk, &uuid, &pick("Keep 4 s", "Lower it"), now).unwrap();
    let c = card(&desk, &uuid);
    assert_eq!(
        c.lane,
        Lane::Yours,
        "a question on a started task reaches the user"
    );
    assert!(claim::list().iter().all(|x| x.uuid != uuid));
    agent::rule(&desk, &uuid, "Keep 4 s", now).unwrap();
    says(
        agent::rule(&desk, &uuid, "Lower it", now),
        "not waiting on a decision",
    );
    let visits = card(&desk, &uuid).visits;
    let mut said: Vec<&str> = visits.iter().map(|v| v.text.as_str()).collect();
    said.sort_unstable();
    assert_eq!(
        said,
        ["Me: Keep 4 s (the pick)", "asked: Pick the database"],
        "when it was asked, and one ruling"
    );

    agent::ask_about(&desk, &uuid, &pick("Use Postgres", "Use SQLite"), now).unwrap();
    assert_eq!(card(&desk, &uuid).pick.as_deref(), Some("Use Postgres"));
    says(
        agent::note(&desk, &uuid, agent::NoteEdit::Set("Start over."), now),
        "open decision",
    );
    // Handing over an open decision hands over the choice with it.
    let said = say::perform(&desk, Action::Hands(uuid.clone(), false), now).unwrap();
    assert_eq!(said, "Handed to the agents, with the decision");
    let c = card(&desk, &uuid);
    assert!(!c.decision && !c.yours);
    assert_eq!(c.lane, Lane::Ready);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_overturn_names_its_fork() {
    let Some(dir) = scratch("overturn") else {
        return;
    };
    let desk = full(&dir);
    let now = clock::now();
    let uuid = file(&desk, "Wire the cart", &[]);
    for q in ["Round half to even?", "Keep the legacy endpoint?"] {
        agent::heads_up(&desk, &uuid, q, &pick("Yes", "No"), now).unwrap();
    }
    says(agent::overturn(&desk, &uuid, "No", now), "say which");
    says(
        agent::note(&desk, &uuid, agent::NoteEdit::Set("Start over."), now),
        "open heads-up",
    );
    // The button on the second fork overturns the second fork.
    let offer = say::offers(&card(&desk, &uuid), &[])
        .into_iter()
        .rfind(|o| o.label.starts_with("Overturn"))
        .unwrap();
    let said = say::perform(&desk, offer.action(&uuid, "").unwrap(), now).unwrap();
    assert!(said.contains("Rework: Keep the legacy endpoint?"), "{said}");
    let left = card(&desk, &uuid).heads_ups;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].question, "Round half to even?");

    // A project whose name has a space keeps its rework.
    let spaced = act::add(
        &desk.cfg,
        &NewTask {
            title: "Plant the beds".into(),
            project: Some("Home Garden".into()),
            ..Default::default()
        },
    )
    .unwrap();
    agent::heads_up(&desk, &spaced, "Raised beds?", &pick("Yes", "No"), now).unwrap();
    let o = agent::overturn(&desk, &spaced, "No", now).unwrap();
    assert_eq!(card(&desk, &o.follow_up.uuid).project, "Home Garden");
    // What the user types is still one word.
    let add = Action::Add {
        new: NewTask {
            title: "x".into(),
            project: Some("my project".into()),
            ..Default::default()
        },
        note: String::new(),
        mine: false,
    };
    says(say::perform(&desk, add, now), "not a project name");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_action_does_what_it_says() {
    let Some(dir) = scratch("actions") else {
        return;
    };
    let desk = full(&dir);
    let now = clock::now();
    let uuid = file(&desk, "Build the receipt", &[]);
    let run = |a: Action| say::perform(&desk, a, now);

    assert_eq!(run(Action::Start(uuid.clone())).unwrap(), "Started");
    let c = card(&desk, &uuid);
    assert_eq!(c.lane, Lane::Doing);
    assert!(c.hold.as_ref().is_some_and(|h| h.person));
    says(run(Action::Start(uuid.clone())), "already started");
    // The user's own start is theirs to stop, however long it runs, and
    // leaves the project free for an agent.
    let later = now + 30 * claim::QUIET;
    let snap = desk.snapshot(later).unwrap();
    assert!(!waybill_core::model::glance(&snap)[0].running);
    let n = agent::next(&desk, None, false, later).unwrap();
    assert!(n.cleared.is_empty());
    assert_eq!(card(&desk, &uuid).lane, Lane::Doing);
    assert_eq!(run(Action::Stop(uuid.clone())).unwrap(), "Stopped");
    says(run(Action::Stop(uuid.clone())), "not started");

    run(Action::Priority(uuid.clone(), 'H')).unwrap();
    run(Action::Hands(uuid.clone(), true)).unwrap();
    let c = card(&desk, &uuid);
    assert_eq!((c.priority, c.yours, c.lane), ('H', true, Lane::Yours));
    run(Action::Hands(uuid.clone(), false)).unwrap();
    assert_eq!(card(&desk, &uuid).lane, Lane::Ready);

    run(Action::Park(uuid.clone(), "someday".into())).unwrap();
    assert_eq!(card(&desk, &uuid).lane, Lane::Parked);
    for past in ["now", "yesterday", "2020-01-01"] {
        says(run(Action::Park(uuid.clone(), past.into())), "not later");
    }
    says(
        run(Action::Park(uuid.clone(), "blursday".into())),
        "not a date",
    );
    run(Action::Park(uuid.clone(), String::new())).unwrap();
    assert_eq!(card(&desk, &uuid).lane, Lane::Ready);

    run(Action::Visit(uuid.clone(), "tried it".into())).unwrap();
    assert_eq!(
        card(&desk, &uuid).visits.last().unwrap().text,
        "Me: tried it"
    );
    let save = |text: &str, base: &str| Action::SaveNote {
        uuid: uuid.clone(),
        text: text.into(),
        base: base.into(),
    };
    run(save("# Receipt", "")).unwrap();
    let note = || act::read_note(desk.notes.as_ref().unwrap(), &uuid).unwrap();
    assert_eq!(note(), "# Receipt\n");
    says(
        run(save("# Other", "# Something else")),
        "nothing was saved",
    );
    assert_eq!(note(), "# Receipt\n");

    let said = run(Action::Add {
        new: NewTask {
            title: "Photograph the box".into(),
            project: Some("storefront".into()),
            ..Default::default()
        },
        note: "From above.".into(),
        mine: true,
    })
    .unwrap();
    assert_eq!(said, "Added: Photograph the box");
    let snap = desk.snapshot(now).unwrap();
    let added = snap
        .cards
        .iter()
        .find(|c| c.title == "Photograph the box")
        .unwrap();
    assert!(added.yours && added.has_note);

    run(Action::Done(uuid.clone(), "shipped".into())).unwrap();
    let c = card(&desk, &uuid);
    assert_eq!(c.outcome, Some(Outcome::Done));
    assert_eq!(c.visits.last().unwrap().text, "Me: shipped");
    let gone = added.uuid.clone();
    run(Action::Drop {
        uuid: gone.clone(),
        outcome: Outcome::Invalid,
        of: None,
        text: "no box".into(),
    })
    .unwrap();
    assert_eq!(card(&desk, &gone).outcome, Some(Outcome::Invalid));
    says(
        agent::drop(
            &desk,
            &uuid,
            Outcome::Duplicate,
            Some(&uuid),
            Some("because"),
            now,
        ),
        "duplicate itself",
    );
    assert_eq!(
        card(&desk, &uuid).visits.len(),
        2,
        "nothing was logged first"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bootstrapped_default_taskrc_works_with_taskwarrior() {
    let Some(dir) = scratch("bootstrap") else {
        return;
    };
    let rc = dir.join("config/task/taskrc");
    let data = dir.join("data/task");
    assert!(waybill_core::load::write_default_taskrc(&rc, &data).unwrap());
    let mut cfg = Config::default();
    cfg.task.command = format!("task rc:{}", rc.display());
    // What Waybill runs once it has written a taskrc, to make the list.
    let first = std::process::Command::new("task")
        .args([&format!("rc:{}", rc.display()), "_version"])
        .output();
    assert!(first.unwrap().status.success());
    assert!(waybill_core::load::export_bar(&cfg).unwrap().is_empty());
    let checks = waybill_core::doctor::taskwarrior(&cfg);
    assert!(
        !waybill_core::doctor::failed(&checks),
        "doctor checks failed: {checks:?}"
    );
    let uuid = act::add(
        &cfg,
        &NewTask {
            title: "First task on new machine".into(),
            project: Some("ops".into()),
            priority: Some('M'),
            reference: Some("boot-1".into()),
            ..Default::default()
        },
    )
    .unwrap();
    act::drop_task(&cfg, &uuid, Outcome::Wont, None, false).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_note_that_cannot_be_read_is_not_written_over() {
    let Some(dir) = scratch("unreadable") else {
        return;
    };
    let desk = full(&dir);
    let now = clock::now();
    let asked = agent::ask_new(
        &desk,
        NewTask {
            title: "Pick the store".into(),
            ..Default::default()
        },
        &pick("Redis", "Memcached"),
    )
    .unwrap();
    let path = act::note_path(desk.notes.as_ref().unwrap(), &asked.uuid);
    let old = b"# Pick the store\n\nTwo days of findings. \xff\n".to_vec();
    std::fs::write(&path, &old).unwrap();
    let u = &asked.uuid;
    let refused = "left as it is";
    says(
        agent::note(&desk, u, NoteEdit::Append("More."), now),
        refused,
    );
    says(agent::note(&desk, u, NoteEdit::Set("New."), now), refused);
    says(agent::rule(&desk, u, "Redis", now), refused);
    says(agent::ask_about(&desk, u, &pick("A", "B"), now), refused);
    assert_eq!(std::fs::read(&path).unwrap(), old);
    let c = card(&desk, u);
    assert!(c.decision && c.visits.is_empty(), "nothing half written");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn names_taskwarrior_would_work_out_are_stored_as_typed() {
    let Some(dir) = scratch("worked-out") else {
        return;
    };
    let desk = full(&dir);
    let plain = file(&desk, "Menu", &[]);
    act::start(&desk.cfg, &plain).unwrap();
    for name in [
        "end-card",
        "id-tool",
        "start-screen",
        "status-bar",
        "system.os",
    ] {
        let changes = [Change::Project(name.into()), Change::Ref(name.into())];
        act::modify(&desk.cfg, &plain, &changes).unwrap();
        let new = act::add(
            &desk.cfg,
            &NewTask {
                title: "\"New\"".into(),
                project: Some(name.into()),
                reference: Some(name.into()),
                ..Default::default()
            },
        )
        .unwrap();
        for (uuid, title) in [(&plain, "Menu"), (&new, "\"New\"")] {
            let c = card(&desk, uuid);
            assert_eq!(
                (c.title.as_str(), c.project.as_str(), c.reference.as_deref()),
                (title, name, Some(name))
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_question_asked_twice_is_overturned_where_the_option_is() {
    let Some(dir) = scratch("twice") else { return };
    let desk = full(&dir);
    let now = clock::now();
    let u = file(&desk, "Wire the store", &[]);
    let fork = |p: &str, o: &str| agent::heads_up(&desk, &u, "Which store", &pick(p, o), now);
    fork("Redis", "Memcached").unwrap();
    fork("Postgres (pick)", "SQLite :: in memory").unwrap();
    let o = agent::overturn(&desk, &u, "SQLite :: in memory", now).unwrap();
    assert_eq!(
        (o.was.as_str(), o.now.as_str()),
        ("Postgres", "SQLite :: in memory")
    );
    let waiting = card(&desk, &u).heads_ups;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].pick, "Redis");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Taskwarrior makes an empty list wherever it finds none, so a disk that is
/// not mounted used to read as "nothing waits on you".
#[test]
fn a_list_that_has_gone_is_not_an_empty_one() {
    let Some(dir) = scratch("gone") else { return };
    let desk = full(&dir);
    let card = file(&desk, "Pick the database", &["me", "decision"]);
    let data = dir.join("data");
    assert_eq!(waybill_core::load::data_dir(&desk.cfg), Some(data.clone()));
    std::fs::rename(&data, dir.join("elsewhere")).unwrap();
    let snap = desk.snapshot_light(clock::now());
    says(snap.map(|s| s.cards.len()), "no task list");
    // Nor does what is still said about its card from an open screen.
    let visit = Action::Visit(card.clone(), "tried it".into());
    says(say::perform(&desk, visit, clock::now()), "no task list");
    let note = Action::SaveNote {
        uuid: card,
        text: "# Pick the database".into(),
        base: String::new(),
    };
    says(say::perform(&desk, note, clock::now()), "no task list");
    let now = clock::now();
    let board = waybill_core::load::snapshot(&desk.cfg, desk.notes.as_deref(), now, desk.zone);
    assert!(board.error.is_some());
    // Where it was is still known, so it can be watched for.
    assert_eq!(waybill_core::load::data_dir(&desk.cfg), Some(data.clone()));
    // The settings are there all the same: the first task may have a marker.
    waybill_core::act::drop_fields_ready(&desk.cfg).unwrap();
    assert!(!data.exists(), "looking made one");
    std::fs::rename(dir.join("elsewhere"), &data).unwrap();
    assert_eq!(desk.snapshot_light(now).unwrap().cards.len(), 1);

    // Moved for good, once the taskrc says where: a screen that runs for
    // days follows it, or its notes go to the old folder.
    let mut at = waybill_core::load::Folders::find(&desk.cfg);
    assert_eq!(at.data.as_ref(), Some(&data));
    assert!(!at.follow(&desk.cfg));
    let new = dir.join("elsewhere");
    let rc = std::fs::read_to_string(dir.join("taskrc")).unwrap();
    let named = |d: &Path| format!("data.location={}", d.display());
    std::fs::write(dir.join("taskrc"), rc.replace(&named(&data), &named(&new))).unwrap();
    assert!(at.follow(&desk.cfg));
    assert_eq!(at.data.as_ref(), Some(&new));

    // Named by a file the taskrc includes.
    let rest = rc.replace(&named(&data), "include where");
    std::fs::write(dir.join("where"), named(&data)).unwrap();
    std::fs::write(dir.join("taskrc"), rest).unwrap();
    assert!(at.follow(&desk.cfg));
    std::fs::write(dir.join("where"), named(&new)).unwrap();
    assert!(at.follow(&desk.cfg));
    assert_eq!(at.data.as_ref(), Some(&new));

    // Another folder under the name it had: a link pointed elsewhere, or a
    // disk mounted there.
    std::fs::create_dir(&new).unwrap();
    assert!(at.follow(&desk.cfg));
    std::fs::rename(&new, dir.join("aside")).unwrap();
    std::fs::create_dir(&new).unwrap();
    assert!(at.follow(&desk.cfg));
    assert!(!at.follow(&desk.cfg));
    let _ = std::fs::remove_dir_all(&dir);
}
