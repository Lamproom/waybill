//! A task's long-form note, read just far enough to lay it out: headings,
//! paragraphs, bullets, checkboxes and code. Not a Markdown implementation.

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading(u8, String),
    Para(String),
    Bullet {
        depth: u8,
        /// `Some` for a `- [ ]` or `- [x]` item.
        check: Option<bool>,
        text: String,
    },
    Code(String),
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Span {
    pub text: String,
    pub code: bool,
    pub bold: bool,
}

fn bullet(line: &str) -> Option<(u8, Option<bool>, &str)> {
    let indent = line.len() - line.trim_start().len();
    let rest = line.trim_start();
    let body = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            (digits > 0)
                .then(|| rest[digits..].strip_prefix(". "))
                .flatten()
        })?;
    let (check, text) = if let Some(t) = body.strip_prefix("[ ] ") {
        (Some(false), t)
    } else if let Some(t) = body
        .strip_prefix("[x] ")
        .or_else(|| body.strip_prefix("[X] "))
    {
        (Some(true), t)
    } else {
        (None, body)
    };
    Some(((indent / 2).min(3) as u8, check, text))
}

/// Whether a line opens or closes a block of code. One whose backticks close
/// on the line itself ("```make``` fails") is text.
fn fence(line: &str) -> bool {
    line.trim_start()
        .strip_prefix("```")
        .is_some_and(|rest| !rest.trim_start_matches('`').contains('`'))
}

pub fn parse(md: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut code: Option<String> = None;
    for line in md.lines() {
        if fence(line) {
            match code.take() {
                Some(c) => out.push(Block::Code(c.trim_end().to_string())),
                None => code = Some(String::new()),
            }
            continue;
        }
        if let Some(c) = code.as_mut() {
            c.push_str(line);
            c.push('\n');
            continue;
        }
        let t = line.trim();
        if t.is_empty() {
            // A blank line ends a paragraph: mark it so the next line starts
            // a new one.
            if matches!(out.last(), Some(Block::Para(p)) if !p.is_empty()) {
                out.push(Block::Para(String::new()));
            }
            continue;
        }
        let hashes = t.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            drop_empty(&mut out);
            out.push(Block::Heading(hashes as u8, t[hashes..].trim().to_string()));
        } else if let Some((depth, check, text)) = bullet(line) {
            drop_empty(&mut out);
            out.push(Block::Bullet {
                depth,
                check,
                text: text.trim().to_string(),
            });
        } else {
            // A wrapped line continues the paragraph or bullet above it.
            match out.last_mut() {
                Some(Block::Para(p)) => {
                    if !p.is_empty() {
                        p.push(' ');
                    }
                    p.push_str(t);
                }
                Some(Block::Bullet { text, .. }) if line.starts_with(' ') => {
                    text.push(' ');
                    text.push_str(t);
                }
                _ => out.push(Block::Para(t.to_string())),
            }
        }
    }
    if let Some(c) = code {
        out.push(Block::Code(c.trim_end().to_string()));
    }
    drop_empty(&mut out);
    out
}

fn drop_empty(out: &mut Vec<Block>) {
    if matches!(out.last(), Some(Block::Para(p)) if p.is_empty()) {
        out.pop();
    }
}

/// The mark after the option the agent would take: `- Keep 4 s (pick)`.
pub const PICK_MARK: &str = "(pick)";

/// What a decision's note offers, from its `## Options` section: the
/// choices, the one the agent that asked would take and why, or why it
/// left the question to the user.
///
/// ```text
/// ## Options
///
/// - Keep 4 s (pick)
/// - Lower it to 2 s
///
/// Why: every class was balanced against 4 s.
/// ```
///
/// A question with no pick says so with `Open: <why>` in place of `Why:`.
/// Whatever is said under the options ends the list: bullets below it were
/// added later.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Choices {
    /// The options, without the pick's mark.
    pub options: Vec<String>,
    pub pick: Option<String>,
    pub why: Option<String>,
    /// Why the agent made no pick.
    pub open: Option<String>,
}

pub fn choices(md: &str) -> Choices {
    let mut out = Choices::default();
    let (mut inside, mut ended) = (false, false);
    for block in parse(md) {
        ended |= !matches!(block, Block::Bullet { .. }) && !out.options.is_empty();
        match block {
            Block::Heading(_, t) => {
                inside = t.trim().eq_ignore_ascii_case("options");
                // A later ask is a new question: the earlier one's options
                // and pick are history.
                if inside {
                    (out, ended) = (Choices::default(), false);
                }
            }
            Block::Bullet { text, depth: 0, .. } if inside && !ended => {
                let text = text.trim();
                match text.strip_suffix(PICK_MARK) {
                    Some(o) if out.pick.is_none() => {
                        out.pick = Some(o.trim().to_string());
                        out.options.push(o.trim().to_string());
                    }
                    Some(o) => out.options.push(o.trim().to_string()),
                    None => out.options.push(text.to_string()),
                }
            }
            Block::Para(p) if inside && out.why.is_none() && out.open.is_none() => {
                let p = p.trim();
                let after = |word: &str| {
                    p.get(..word.len())
                        .filter(|w| w.eq_ignore_ascii_case(word))
                        .map(|_| p[word.len()..].trim().to_string())
                        .filter(|s| !s.is_empty())
                };
                if let Some(w) = after("why:") {
                    out.why = Some(w);
                } else if let Some(w) = after("open:") {
                    out.open = Some(w);
                }
            }
            _ => {}
        }
    }
    out
}

/// What opens a heads-up's section: `## Went ahead 2026-11-29: <question>`.
pub const WENT_AHEAD: &str = "## Went ahead ";

/// A fork an agent settled itself with its own pick and kept working: the
/// user looks it over later and keeps the pick or overturns it.
///
/// ```text
/// ## Went ahead 2026-11-29: Pick the rounding rule
///
/// - Round half to even (pick)
/// - Give the odd cent to the largest line
///
/// Why: the ledger already rounds that way.
/// ```
///
/// A line that says `Kept`, `Overturned` or `Settled` and a date closes it.
/// Its options are the first run of bullets: whatever else the section holds
/// was added later, and is not part of it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HeadsUp {
    pub question: String,
    /// The day it was filed: 2026-11-29.
    pub date: String,
    pub pick: String,
    /// Every option, the pick first.
    pub options: Vec<String>,
    pub why: Option<String>,
    /// The line that closed it, once one has.
    pub closed: Option<String>,
}

impl HeadsUp {
    /// What an overturn says to pick `option` on this fork, and no other.
    pub fn overturn_with(&self, option: &str) -> String {
        format!("{option}{}{}", crate::agent::ANSWERS, self.question)
    }

    /// The day it was filed, as days since 1970, when the date reads.
    pub fn day(&self) -> Option<i64> {
        let mut parts = self.date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
        let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
        Some(crate::clock::days_from_civil(y, m, d))
    }
}

/// The words a closing line starts with, before its date.
const CLOSERS: [&str; 3] = ["Kept ", "Overturned ", "Settled "];

/// `Kept 2026-11-30.` closes a heads-up; "Kept the old endpoint" is prose.
fn closing(line: &str) -> bool {
    let dated = |rest: &str| {
        rest.len() >= 10
            && rest.bytes().take(10).enumerate().all(|(i, b)| match i {
                4 | 7 => b == b'-',
                _ => b.is_ascii_digit(),
            })
    };
    CLOSERS
        .iter()
        .any(|c| line.strip_prefix(c).is_some_and(dated))
}

/// Whether a line opens a section of its own.
fn heading(line: &str) -> bool {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    (1..=6).contains(&hashes) && line[hashes..].starts_with(' ')
}

/// Every heads-up in a note, in order, each with the number of the line
/// after its own last one (its options and `Why:`), where a closing line
/// goes.
fn forks(lines: &[&str]) -> Vec<(HeadsUp, usize)> {
    /// Where in a section a line is.
    #[derive(PartialEq)]
    enum At {
        Outside,
        Before,
        Options,
        After,
    }
    let mut out: Vec<(HeadsUp, usize)> = Vec::new();
    let (mut at, mut code) = (At::Outside, false);
    for (i, line) in lines.iter().enumerate() {
        if fence(line) {
            code = !code;
            if at == At::Options {
                at = At::After;
            }
            continue;
        }
        if code {
            continue;
        }
        if let Some(rest) = line.strip_prefix(WENT_AHEAD) {
            let (date, question) = rest.split_once(':').unwrap_or(("", rest));
            let h = HeadsUp {
                question: question.trim().to_string(),
                date: date.trim().to_string(),
                pick: String::new(),
                options: Vec::new(),
                why: None,
                closed: None,
            };
            out.push((h, i + 1));
            at = At::Before;
            continue;
        }
        if heading(line) {
            at = At::Outside;
        }
        let Some((h, end)) = out.last_mut().filter(|_| at != At::Outside) else {
            continue;
        };
        let t = line.trim();
        if let Some(o) = line.strip_prefix("- ").filter(|_| at != At::After) {
            at = At::Options;
            *end = i + 1;
            match o.trim().strip_suffix(PICK_MARK).map(str::trim) {
                // The first one marked is the agent's.
                Some(p) if h.pick.is_empty() => {
                    h.pick = p.to_string();
                    h.options.insert(0, p.to_string());
                }
                Some(p) => h.options.push(p.to_string()),
                None => h.options.push(o.trim().to_string()),
            }
            continue;
        }
        if at == At::Options {
            // An indented line belongs to the option above it.
            if !t.is_empty() && line.starts_with(' ') {
                *end = i + 1;
                continue;
            }
            at = At::After;
        }
        if let Some(w) = t.strip_prefix("Why:").filter(|_| h.why.is_none()) {
            h.why = Some(w.trim().to_string());
            *end = i + 1;
        } else if closing(t) && h.closed.is_none() {
            h.closed = Some(t.to_string());
        }
    }
    out.retain(|(h, _)| !h.pick.is_empty());
    out
}

/// Every heads-up in a note, in order.
pub fn heads_ups(md: &str) -> Vec<HeadsUp> {
    let lines: Vec<&str> = md.lines().collect();
    forks(&lines).into_iter().map(|(h, _)| h).collect()
}

/// A heads-up's section, ready to append to a note.
pub fn heads_up_section(
    date: &str,
    question: &str,
    pick: &str,
    others: &[String],
    why: Option<&str>,
) -> String {
    // One line each: a line that starts "Kept" would close the heads-up.
    let line = crate::act::one_line;
    let (question, pick) = (line(question), line(pick));
    let mut out = format!("{WENT_AHEAD}{date}: {question}\n\n- {pick} {PICK_MARK}\n");
    for o in others
        .iter()
        .map(|o| line(o))
        .filter(|o| *o != pick && !o.is_empty())
    {
        out.push_str(&format!("- {o}\n"));
    }
    if let Some(w) = why.map(line).filter(|w| !w.is_empty()) {
        out.push_str(&format!("\nWhy: {w}\n"));
    }
    out
}

/// Closes the first open heads-up that says what `h` does with `line`
/// ("Kept 2026-11-30."), written under its options and why. `None` when none
/// in the note is it.
pub fn close_heads_up(md: &str, h: &HeadsUp, line: &str) -> Option<String> {
    let lines: Vec<&str> = md.lines().collect();
    let (_, end) = forks(&lines)
        .into_iter()
        .find(|(x, _)| x.closed.is_none() && x == h)?;
    let mut body = lines[..end].to_vec();
    body.extend(["", line.trim()]);
    let rest = &lines[end..];
    if rest.first().is_some_and(|l| !l.trim().is_empty()) {
        body.push("");
    }
    body.extend(rest);
    Some(body.join("\n").trim_end().to_string() + "\n")
}

/// The choices a decision offers: the bullets under an "Options" heading.
pub fn options(md: &str) -> Vec<String> {
    choices(md).options
}

/// Splits a line at `code` and **bold** marks.
pub fn spans(text: &str) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let (mut code, mut bold) = (false, false);
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    let mut flush = |cur: &mut String, code: bool, bold: bool| {
        if !cur.is_empty() {
            out.push(Span {
                text: std::mem::take(cur),
                code,
                bold,
            });
        }
    };
    while let Some(c) = chars.next() {
        if c == '`' {
            flush(&mut cur, code, bold);
            code = !code;
        } else if c == '*' && !code && chars.peek() == Some(&'*') {
            chars.next();
            flush(&mut cur, code, bold);
            bold = !bold;
        } else {
            cur.push(c);
        }
    }
    flush(&mut cur, code, bold);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decision_names_its_pick_and_why() {
        let md = "# Settle the cooldown\n\n## Options\n\n- Keep 4 s (pick)\n- Lower it\n  to 2 s\n\n\
                  Why: every class was balanced\nagainst 4 s.\n\n## Decided\n\n- Keep 4 s\n";
        let c = choices(md);
        assert_eq!(c.options, ["Keep 4 s", "Lower it to 2 s"]);
        assert_eq!(c.pick.as_deref(), Some("Keep 4 s"));
        assert_eq!(
            c.why.as_deref(),
            Some("every class was balanced against 4 s.")
        );
        assert_eq!(c.open, None);
        let open =
            choices("## Options\n\n- Mapbox\n- Self-host\n\nOpen: cost against offline use\n");
        assert_eq!(
            (open.pick, open.open.as_deref()),
            (None, Some("cost against offline use"))
        );
        assert_eq!(options(md), ["Keep 4 s", "Lower it to 2 s"]);
    }

    #[test]
    fn a_second_ask_starts_over() {
        let md = "## Options\n\n- Keep 4 s (pick)\n- Lower it\n\nWhy: balance.\n\n\
                  ## Decided\n\n- Keep 4 s\n\n## Options\n\n- Use Postgres (pick)\n- Use SQLite\n";
        let c = choices(md);
        assert_eq!(c.options, ["Use Postgres", "Use SQLite"]);
        assert_eq!(c.pick.as_deref(), Some("Use Postgres"));
        assert_eq!(c.why, None);
    }

    #[test]
    fn a_why_cannot_close_its_own_heads_up() {
        let md = heads_up_section(
            "2026-11-29",
            "Pick\nthe rule",
            "Even\nKept",
            &["Odd".into()],
            Some("the ledger does\nKept as it was"),
        );
        let h = heads_ups(&md);
        assert_eq!(h[0].closed, None);
        assert_eq!(h[0].question, "Pick the rule");
        assert_eq!(h[0].why.as_deref(), Some("the ledger does Kept as it was"));
    }

    #[test]
    fn a_heads_up_opens_and_closes() {
        let md = format!(
            "# Wire the cart\n\nNotes.\n\n{}\n## Later\n\nmore\n",
            heads_up_section(
                "2026-11-29",
                "Pick the rounding rule",
                "Round half to even",
                &["Odd cent to the largest line".into()],
                Some("the ledger rounds that way"),
            )
        );
        let h = heads_ups(&md);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].question, "Pick the rounding rule");
        assert_eq!(h[0].pick, "Round half to even");
        assert_eq!(
            h[0].options,
            ["Round half to even", "Odd cent to the largest line"]
        );
        assert_eq!(h[0].why.as_deref(), Some("the ledger rounds that way"));
        assert_eq!(
            h[0].day(),
            Some(crate::clock::days_from_civil(2026, 11, 29))
        );
        assert_eq!(h[0].closed, None);
        assert!(
            choices(&md).pick.is_none(),
            "a heads-up is not a decision's options"
        );

        let kept = close_heads_up(&md, &h[0], "Kept 2026-11-30.").unwrap();
        assert_eq!(
            heads_ups(&kept)[0].closed.as_deref(),
            Some("Kept 2026-11-30.")
        );
        assert!(kept.contains("## Later\n\nmore"), "{kept}");
        assert!(
            close_heads_up(&kept, &h[0], "Kept 2026-12-01.").is_none(),
            "a closed heads-up stays closed"
        );
    }

    #[test]
    fn what_is_added_under_a_heads_up_is_not_part_of_it() {
        let fork = heads_up_section(
            "2026-11-29",
            "Pick the rounding rule",
            "Half to even",
            &["Odd cent".into()],
            None,
        );
        for added in [
            "Progress:\n- Ported the tables\n",
            "- Ported the tables\n",
            "Kept the old endpoint for now.\n",
            "```sh\n# first the deps\nmake deps\n```\n",
            "```cargo test``` fails on CI.\n",
            "```\nKept 2026-11-30.\nnever closed",
        ] {
            let md = format!("{fork}\n{added}\n## Later\n\n- not one\n");
            let h = heads_ups(&md);
            assert_eq!(h.len(), 1, "{added}");
            assert_eq!(h[0].options, ["Half to even", "Odd cent"], "{added}");
            assert_eq!(h[0].closed, None, "{added}");
            let above = format!("{added}\n{fork}");
            let hidden = added.contains("never closed");
            assert_eq!(heads_ups(&above).is_empty(), hidden, "{added}");
            let kept = close_heads_up(&md, &h[0], "Kept 2026-11-30.").unwrap();
            assert!(kept.contains(added.trim_end()), "{kept}");
            assert!(heads_ups(&kept)[0].closed.is_some(), "{kept}");
        }
        // Two marked: the agent's pick is the one written first.
        let twice = "## Went ahead 2026-11-29: Q\n\n- A (pick)\n- A, but longer (pick)\n- B\n";
        let h = &heads_ups(twice)[0];
        assert_eq!(h.pick, "A");
        assert_eq!(h.options, ["A", "A, but longer", "B"]);
        // A decision's list ends at its why, the same way.
        let c = choices("## Options\n\n- A (pick)\n- B\n\nWhy: x.\n\nProgress:\n- C\n\nWhy: y.\n");
        assert_eq!(c.options, ["A", "B"]);
        assert_eq!(c.why.as_deref(), Some("x."));
    }

    #[test]
    fn lays_out_a_note() {
        let blocks = parse(
            "# Playtest the slice\n\nBuilt 2026-11-09.\nWhen a run runs dry, the card opens.\n\n\
             Things to judge:\n- Does it feel earned?\n  The capacitor costs 6.\n- [x] Is it readable?\n  - [ ] nested\n\n\
             ## Keys\n```\nW ends the run\n```\n1. first\n",
        );
        assert_eq!(blocks[0], Block::Heading(1, "Playtest the slice".into()));
        assert_eq!(
            blocks[1],
            Block::Para("Built 2026-11-09. When a run runs dry, the card opens.".into())
        );
        assert_eq!(blocks[2], Block::Para("Things to judge:".into()));
        assert_eq!(
            blocks[3],
            Block::Bullet {
                depth: 0,
                check: None,
                text: "Does it feel earned? The capacitor costs 6.".into()
            }
        );
        assert!(matches!(
            &blocks[4],
            Block::Bullet {
                check: Some(true),
                ..
            }
        ));
        assert!(matches!(
            &blocks[5],
            Block::Bullet {
                depth: 1,
                check: Some(false),
                ..
            }
        ));
        assert_eq!(blocks[6], Block::Heading(2, "Keys".into()));
        assert_eq!(blocks[7], Block::Code("W ends the run".into()));
        assert!(matches!(&blocks[8], Block::Bullet { text, .. } if text == "first"));
        assert_eq!(blocks.len(), 9);
    }

    #[test]
    fn a_decision_lists_its_options() {
        let md = "# Pick the rule\n\nContext.\n\n## Options\n\n- Keep 4 s\n- Lower it\n  to 2 s\n\n## Decided\n\n- Keep 4 s\n";
        assert_eq!(options(md), ["Keep 4 s", "Lower it to 2 s"]);
        assert!(options("# No choices here\n- a bullet\n").is_empty());
        // A reason above the list does not end it; whatever comes after does.
        let c = choices(
            "## Options\n\nWhy: it is cheap.\n\n- A (pick)\n- B\n\nProgress:\n\n- ported the tables\n",
        );
        assert_eq!(c.options, ["A", "B"]);
        assert_eq!(
            (c.pick.as_deref(), c.why.as_deref()),
            (Some("A"), Some("it is cheap."))
        );
    }

    #[test]
    fn marks() {
        let s = spans("lower `run.start_charge` in **data**");
        assert_eq!(s.len(), 4);
        assert!(s[1].code && s[1].text == "run.start_charge");
        assert!(s[3].bold && s[3].text == "data");
    }
}
