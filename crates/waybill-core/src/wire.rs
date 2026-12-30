//! What `waybill serve` hands a phone. A screen is the snapshot plus every
//! choice the board makes when it draws (the lanes in order, the Desk's
//! sections, what fits in the drawer, the headline), the lamp, the palette,
//! each project's color and every open decision's options. The phone draws
//! it and decides nothing, so a rule changed in the core reaches it with no
//! work on the phone.

use crate::lamp;
use crate::model::{Card, Lane, Outcome, ProjectGlance, Snapshot, Verdict};
use crate::note::{self, Block, Span};
use crate::plan::{self, Column, Headline};
use crate::pulse::LaneCounts;
use crate::say::{self, Offer, View};
use crate::theme::{Palette, Rgba};
use serde::Serialize;
use std::collections::BTreeMap;

/// The wire format's version. A change that would break an older phone
/// raises it.
pub const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LampLine {
    /// `calm`, `needs-you`, `alarm` or `error`.
    pub state: &'static str,
    pub why: String,
}

fn lamp_line(s: &Snapshot) -> LampLine {
    let l = lamp::lamp(s);
    LampLine {
        state: l.state.class(),
        why: l.why,
    }
}

/// How the screens draw one outcome: its name, its mark and its color.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OutcomeLine {
    pub id: &'static str,
    pub name: &'static str,
    pub glyph: &'static str,
    pub color: Rgba,
    /// Closed without being done.
    pub dropped: bool,
}

pub fn outcomes(palette: &Palette) -> Vec<OutcomeLine> {
    Outcome::ALL
        .iter()
        .map(|&o| OutcomeLine {
            id: o.id(),
            name: o.name(),
            glyph: o.glyph(),
            color: palette.outcome(o),
            dropped: o.dropped(),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ViewLine {
    pub id: &'static str,
    pub name: &'static str,
    pub question: &'static str,
}

/// Everything the phone's five views draw.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Screen<'a> {
    pub wire: u32,
    /// Goes up each time the list changes; the phone asks for anything
    /// newer than the one it has.
    pub version: u64,
    /// The demo list, which cannot be changed.
    pub read_only: bool,
    pub snapshot: &'a Snapshot,
    pub lamp: LampLine,
    pub headline: Headline,
    pub columns: Vec<Column<'a>>,
    pub desk: plan::Desk<'a>,
    pub drawer: plan::Drawer<'a>,
    pub views: Vec<ViewLine>,
    /// Each open decision's options, by uuid.
    pub options: BTreeMap<String, Vec<String>>,
    pub palette: &'a Palette,
    /// Each project's color, by name.
    pub projects: BTreeMap<String, Rgba>,
    /// How each way a card can close is drawn, in legend order.
    pub outcomes: Vec<OutcomeLine>,
    /// Every project by what it needs.
    pub roster: RosterLine,
    /// Tab 0's zero-thought next-move plan.
    pub now: plan::NowPlan,
}

/// One project on the roster, with the words the phone shows for it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RosterRow {
    #[serde(flatten)]
    pub glance: ProjectGlance,
    /// The verdict's chip: "Send an agent".
    pub name: &'static str,
    /// The line under its bar.
    pub counts: String,
    /// What Send copies, when an agent can be sent.
    pub go: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RosterLine {
    /// "3 to send · 4 running".
    pub tally: String,
    pub rows: Vec<RosterRow>,
    /// The projects waiting on a date or other work, by name.
    pub waiting: Vec<String>,
    /// The bars' shared scale.
    pub most: usize,
}

fn roster_from(r: plan::Roster) -> RosterLine {
    RosterLine {
        tally: r.tally(),
        waiting: r
            .waiting
            .iter()
            .map(|g| plan::project_name(&g.project).to_string())
            .collect(),
        most: r.most,
        rows: r
            .rows
            .into_iter()
            .map(|g| RosterRow {
                name: g.verdict.name(),
                counts: plan::counts(&g),
                go: (g.verdict == Verdict::Send)
                    .then(|| crate::agent::go_line(&g.project, g.trusted)),
                glance: g,
            })
            .collect(),
    }
}

pub fn roster(s: &Snapshot) -> RosterLine {
    roster_from(plan::roster(s))
}

/// The choices of every open decision, read from their notes by `note_of`,
/// the asking agent's pick first.
pub fn options(
    s: &Snapshot,
    note_of: impl Fn(&Card) -> Option<String>,
) -> BTreeMap<String, Vec<String>> {
    s.cards
        .iter()
        .filter(|c| c.decision && c.ended.is_none())
        .map(|c| {
            let mut options = note_of(c).as_deref().map(note::options).unwrap_or_default();
            if let Some(i) = options.iter().position(|o| Some(o) == c.pick.as_ref()) {
                let pick = options.remove(i);
                options.insert(0, pick);
            }
            (c.uuid.clone(), options)
        })
        .collect()
}

pub fn screen<'a>(
    s: &'a Snapshot,
    palette: &'a Palette,
    options: BTreeMap<String, Vec<String>>,
    read_only: bool,
) -> Screen<'a> {
    let projects = s
        .cards
        .iter()
        .map(|c| c.project.as_str())
        .chain(s.lines.iter().map(|l| l.project.as_str()))
        .chain(s.pulse.projects.iter().map(|p| p.name.as_str()))
        .map(|p| (p.to_string(), palette.project(p)))
        .collect();
    let r = plan::roster(s);
    let now = plan::now_with_roster(s, &r);
    Screen {
        wire: VERSION,
        version: 0,
        read_only,
        snapshot: s,
        lamp: lamp_line(s),
        headline: plan::headline(s),
        columns: plan::columns(s),
        desk: plan::desk(s),
        drawer: plan::drawer(s),
        views: View::ALL
            .iter()
            .map(|v| ViewLine {
                id: v.id(),
                name: v.name(),
                question: v.question(),
            })
            .collect(),
        options,
        palette,
        projects,
        outcomes: outcomes(palette),
        roster: roster_from(r),
        now,
    }
}

/// The suite's colors for what the phone draws outside its app: the widget
/// and the notifications.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tint {
    /// The lamp's, for its state.
    pub lamp: Rgba,
    pub warn: Rgba,
    pub bad: Rgba,
    pub ok: Rgba,
    pub fg: Rgba,
    pub bright: Rgba,
    pub dim: Rgba,
    pub panel: Rgba,
    pub tile: Rgba,
}

/// The short version for the phone's widget, its tile and its
/// notifications: every alarm and open decision, the drawer's other cards,
/// and the week in numbers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Glance<'a> {
    pub wire: u32,
    pub version: u64,
    pub lamp: LampLine,
    pub headline: Headline,
    pub counts: LaneCounts,
    pub done_week: u32,
    /// Dropped in the last seven days.
    pub dropped_week: u32,
    pub added_week: u32,
    /// Finished per day over the last two weeks, oldest first.
    pub spark: Vec<u32>,
    pub alarms: Vec<&'a Card>,
    pub decisions: Vec<&'a Card>,
    pub rest: Vec<&'a Card>,
    pub more: usize,
    pub options: BTreeMap<String, Vec<String>>,
    pub tint: Tint,
}

pub fn glance<'a>(
    s: &'a Snapshot,
    options: &BTreeMap<String, Vec<String>>,
    palette: &Palette,
) -> Glance<'a> {
    let d = plan::drawer(s);
    let p = &s.pulse;
    let n = p.days.len();
    // The drawer has room for three of each. A notification needs none, and
    // the phone takes one that is missing here for settled.
    let decisions: Vec<&Card> = s
        .lane(Lane::Yours)
        .into_iter()
        .filter(|c| c.decision && !c.alarm)
        .collect();
    Glance {
        wire: VERSION,
        version: 0,
        lamp: lamp_line(s),
        headline: plan::headline(s),
        counts: p.lanes,
        done_week: p.done_week,
        dropped_week: p.dropped_week.total(),
        added_week: p.added_week,
        spark: p
            .days
            .iter()
            .skip(n.saturating_sub(14))
            .map(|d| d.done)
            .collect(),
        options: decisions
            .iter()
            .filter_map(|c| Some((c.uuid.clone(), options.get(&c.uuid)?.clone())))
            .collect(),
        alarms: lamp::alarms(s),
        decisions,
        rest: d.rest,
        more: d.more,
        tint: Tint {
            lamp: match lamp::lamp(s).state {
                lamp::State::Calm => palette.dim,
                lamp::State::NeedsYou => palette.warn,
                lamp::State::Alarm | lamp::State::Error => palette.bad,
            },
            warn: palette.warn,
            bad: palette.bad,
            ok: palette.ok,
            fg: palette.fg,
            bright: palette.bright,
            dim: palette.dim,
            panel: palette.panel,
            tile: palette.tile,
        },
    }
}

/// One block of a note, laid out by `note.rs` and split into spans.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NoteBlock {
    /// `heading`, `para`, `bullet` or `code`.
    pub kind: &'static str,
    /// A heading's level, a bullet's depth.
    pub level: u8,
    /// `Some` for a checkbox.
    pub check: Option<bool>,
    pub spans: Vec<Span>,
}

pub fn note_blocks(md: &str) -> Vec<NoteBlock> {
    note::parse(md)
        .into_iter()
        .map(|b| match b {
            Block::Heading(level, text) => NoteBlock {
                kind: "heading",
                level,
                check: None,
                spans: note::spans(&text),
            },
            Block::Para(text) => NoteBlock {
                kind: "para",
                level: 0,
                check: None,
                spans: note::spans(&text),
            },
            Block::Bullet { depth, check, text } => NoteBlock {
                kind: "bullet",
                level: depth,
                check,
                spans: note::spans(&text),
            },
            Block::Code(text) => NoteBlock {
                kind: "code",
                level: 0,
                check: None,
                spans: vec![Span {
                    text,
                    code: true,
                    bold: false,
                }],
            },
        })
        .collect()
}

/// One card opened: its note and the buttons it offers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Page {
    pub uuid: String,
    pub note: Vec<NoteBlock>,
    pub offers: Vec<Offer>,
}

pub fn page(c: &Card, note_text: Option<&str>) -> Page {
    let options = if c.decision {
        note_text.map(note::options).unwrap_or_default()
    } else {
        Vec::new()
    };
    Page {
        uuid: c.uuid.clone(),
        note: note_text.map(note_blocks).unwrap_or_default(),
        offers: say::offers(c, &options),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Zone;
    use crate::model::tests::NOW;

    #[test]
    fn a_screen_names_what_the_board_would_draw() {
        let s = crate::demo::snapshot(NOW, Zone::Fixed(-6 * 3600));
        let pal = Palette::default();
        let opts = options(&s, |c| Some(crate::demo::note(&c.title)));
        assert!(
            opts.values()
                .any(|o| o.contains(&"No offer at launch".to_string())),
            "the launch discount's options come from its note"
        );
        let json = serde_json::to_value(screen(&s, &pal, opts.clone(), true)).unwrap();
        assert_eq!(json["lamp"]["state"], "needs-you");
        assert_eq!(json["columns"][0]["lane"], "ready");
        assert_eq!(json["palette"]["warn"], "#ebcb8bff");
        assert_eq!(json["views"][0]["id"], "now");
        assert_eq!(json["views"][1]["id"], "board");
        assert_eq!(json["views"][2]["id"], "desk");
        assert_eq!(json["now"]["hero"][0]["kind"], "pick");
        assert_eq!(json["roster"]["rows"][0]["verdict"], "send");
        assert_eq!(json["roster"]["rows"][0]["name"], "Send an agent");
        assert!(json["roster"]["rows"][0]["go"].is_string());
        assert!(
            json["roster"]["rows"][0]["ready"].is_number(),
            "the glance is flattened"
        );
        let discount = s
            .cards
            .iter()
            .find(|c| c.title == "Pick the launch discount")
            .unwrap();
        assert_eq!(
            opts[&discount.uuid][0], "10% for the first week",
            "the pick leads"
        );
        let picks = json["roster"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["verdict"] == "picks")
            .unwrap();
        assert_eq!(picks["picks"][0]["option"], "10% for the first week");
        let g = serde_json::to_value(glance(&s, &opts, &Palette::default())).unwrap();
        assert_eq!(g["spark"].as_array().unwrap().len(), 14);
        assert!(g["decisions"][0]["title"].is_string());
    }

    #[test]
    fn a_page_carries_the_note_and_the_buttons() {
        let s = crate::demo::snapshot(NOW, Zone::Fixed(-6 * 3600));
        let c = s
            .cards
            .iter()
            .find(|c| c.title == "Playtest the lantern level")
            .unwrap();
        let p = page(c, Some(&crate::demo::note(&c.title)));
        assert!(p.note.iter().any(|b| b.check == Some(false)));
        assert_eq!(p.offers[0].label, "Start");
    }

    /// The phone's screenshot tests draw the demo list from these files, so
    /// they are written from the same made-up moment the tests here use.
    /// `WAYBILL_BLESS=1 cargo test -p waybill-core fixtures` rewrites them.
    #[test]
    fn the_phone_fixtures_are_current() {
        let s = crate::demo::snapshot(NOW, Zone::Fixed(-6 * 3600));
        let pal = Palette::default();
        let note = |c: &Card| Some(crate::demo::note(&c.title));
        let opts = options(&s, note);
        let mut screen = screen(&s, &pal, opts.clone(), true);
        screen.version = 1;
        let mut glance = glance(&s, &opts, &pal);
        glance.version = 1;
        let pages: BTreeMap<&str, Page> = s
            .cards
            .iter()
            .map(|c| (c.uuid.as_str(), page(c, note(c).as_deref())))
            .collect();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../android/app/src/test/resources/demo");
        let pretty = |v: &dyn erased::Json| v.json() + "\n";
        let files = [
            ("screen.json", pretty(&screen)),
            ("glance.json", pretty(&glance)),
            ("pages.json", pretty(&pages)),
        ];
        let bless = std::env::var_os("WAYBILL_BLESS").is_some();
        for (name, text) in files {
            let path = dir.join(name);
            if bless {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&path, &text).unwrap();
            } else {
                let old = std::fs::read_to_string(&path).unwrap_or_default();
                assert!(
                    old == text,
                    "{} is stale: the wire changed. Run WAYBILL_BLESS=1 cargo test -p \
                     waybill-core fixtures, then the phone's tests.",
                    path.display()
                );
            }
        }
    }

    mod erased {
        pub trait Json {
            fn json(&self) -> String;
        }
        impl<T: serde::Serialize> Json for T {
            fn json(&self) -> String {
                serde_json::to_string_pretty(self).unwrap()
            }
        }
    }
}
