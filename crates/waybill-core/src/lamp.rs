//! The one lamp. It is red while an alarm is open (something broke and
//! should be looked at first), amber only when the user is what the work
//! waits on, and the window's header and the bar module both show this same
//! answer.

use crate::config::BarCfg;
use crate::model::Snapshot;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Calm,
    NeedsYou,
    /// An open task carries the alarm tag.
    Alarm,
    Error,
}

impl State {
    /// The name the bar module and the phone use: `calm`, `needs-you`,
    /// `alarm` or `error`.
    pub fn class(self) -> &'static str {
        match self {
            State::Calm => "calm",
            State::NeedsYou => "needs-you",
            State::Alarm => "alarm",
            State::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lamp {
    pub state: State,
    pub why: String,
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Open tasks with the alarm tag, most urgent first. One parked until a date
/// is quiet until then, like any other.
pub fn alarms(s: &Snapshot) -> Vec<&crate::model::Card> {
    let mut a: Vec<_> = s.cards.iter().filter(|c| c.alarm && c.asks()).collect();
    a.sort_by(|x, y| y.urgency.total_cmp(&x.urgency));
    a
}

pub fn lamp(s: &Snapshot) -> Lamp {
    let p = &s.pulse;
    let alarms = alarms(s);
    let (state, why) = if s.error.is_some() {
        (State::Error, "The task list could not be read".to_string())
    } else if !alarms.is_empty() {
        let why = match alarms.as_slice() {
            [one] => format!("Alarm: {}", one.title),
            many => format!(
                "{} alarms: {}",
                many.len(),
                many.iter()
                    .map(|c| c.title.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        };
        (State::Alarm, why)
    } else if p.holding > 0 {
        (
            State::NeedsYou,
            format!(
                "{} of yours {} up {}",
                plural(p.holding, "task", "tasks"),
                if p.holding == 1 { "holds" } else { "hold" },
                plural(p.held_up, "other", "others")
            ),
        )
    } else if p.decisions_open > 0 {
        (
            State::NeedsYou,
            format!(
                "{} {} open",
                plural(p.decisions_open, "decision", "decisions"),
                if p.decisions_open == 1 { "is" } else { "are" }
            ),
        )
    } else {
        (
            State::Calm,
            "Nothing of yours holds anything up".to_string(),
        )
    };
    Lamp { state, why }
}

/// One line for waybar's `return-type: json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BarLine {
    pub text: String,
    pub tooltip: String,
    pub class: &'static str,
}

/// "Send an agent: atlas, android and 3 more", in the roster's order.
pub fn send_line_from(r: &crate::plan::Roster) -> Option<String> {
    let names: Vec<&str> = r
        .rows
        .iter()
        .filter(|g| g.verdict == crate::model::Verdict::Send)
        .map(|g| crate::plan::project_name(&g.project))
        .collect();
    match names.len() {
        0 => None,
        n if n <= 4 => Some(format!("Send an agent: {}", names.join(", "))),
        n => Some(format!(
            "Send an agent: {} and {} more",
            names[..3].join(", "),
            n - 3
        )),
    }
}

/// "Send an agent: atlas, android and 3 more", in the roster's order.
pub fn send_line(s: &Snapshot) -> Option<String> {
    send_line_from(&crate::plan::roster(s))
}

pub fn bar_line(s: &Snapshot, cfg: &BarCfg) -> BarLine {
    let p = &s.pulse;
    let alarms = alarms(s);
    let (state, why) = if s.error.is_some() {
        (State::Error, "The task list could not be read".to_string())
    } else if !alarms.is_empty() {
        let why = match alarms.as_slice() {
            [one] => format!("Alarm: {}", one.title),
            many => format!(
                "{} alarms: {}",
                many.len(),
                many.iter()
                    .map(|c| c.title.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        };
        (State::Alarm, why)
    } else if p.holding > 0 {
        (
            State::NeedsYou,
            format!(
                "{} of yours {} up {}",
                plural(p.holding, "task", "tasks"),
                if p.holding == 1 { "holds" } else { "hold" },
                plural(p.held_up, "other", "others")
            ),
        )
    } else if p.decisions_open > 0 {
        (
            State::NeedsYou,
            format!(
                "{} {} open",
                plural(p.decisions_open, "decision", "decisions"),
                if p.decisions_open == 1 { "is" } else { "are" }
            ),
        )
    } else {
        (
            State::Calm,
            "Nothing of yours holds anything up".to_string(),
        )
    };
    let lamp = Lamp { state, why };
    let format = match lamp.state {
        State::Alarm => &cfg.format_alarm,
        State::NeedsYou => &cfg.format,
        _ => &cfg.format_calm,
    };
    let roster = crate::plan::roster(s);
    let send_count = roster
        .rows
        .iter()
        .filter(|g| g.verdict == crate::model::Verdict::Send)
        .count();
    // A decision counts as something that holds work up.
    let holding = p.holding.max(p.decisions_open);
    let text = format
        .replace("{lamp}", "●")
        .replace("{holding}", &holding.to_string())
        .replace("{you}", &s.on_you().to_string())
        .replace("{ready}", &p.lanes.ready.to_string())
        .replace("{doing}", &p.lanes.doing.to_string())
        .replace("{done}", &p.lanes.done.to_string())
        .replace("{dropped}", &p.lanes.dropped.to_string())
        .replace("{alarms}", &alarms.len().to_string())
        .replace("{send}", &send_count.to_string());
    let mut tooltip = vec![lamp.why.clone()];
    if let Some(e) = &s.error {
        tooltip.push(e.clone());
    } else {
        tooltip.push(format!(
            "{} on you",
            plural(s.on_you() as u32, "task waits", "tasks wait")
        ));
        let mut today = format!(
            "{} ready · {} doing · {} finished today",
            p.lanes.ready, p.lanes.doing, p.lanes.done
        );
        if p.lanes.dropped > 0 {
            today.push_str(&format!(" · {} dropped", p.lanes.dropped));
        }
        tooltip.push(today);
        if let Some(line) = send_line_from(&roster) {
            tooltip.push(line);
        }
        if !s.queue.is_empty() {
            tooltip.push(format!(
                "External queue: {} waiting",
                plural(s.queue.len() as u32, "item", "items")
            ));
        }
    }
    BarLine {
        text,
        tooltip: tooltip.join("\n"),
        class: lamp.state.class(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Zone;
    use crate::model::tests::NOW;

    #[test]
    fn amber_only_when_the_user_holds_work_up() {
        let mut s = crate::demo::snapshot(NOW, Zone::Fixed(0));
        let l = lamp(&s);
        assert_eq!(l.state, State::NeedsYou);
        assert!(l.why.contains("of yours hold up"), "{}", l.why);
        let line = bar_line(&s, &BarCfg::default());
        assert_eq!(line.class, "needs-you");
        assert_eq!(line.text, format!("● {}", s.pulse.holding));
        assert!(line.tooltip.contains("finished today"));
        assert!(
            line.tooltip
                .contains("Send an agent: atlas, android, homelab"),
            "{}",
            line.tooltip
        );

        s.pulse.holding = 0;
        s.pulse.decisions_open = 1;
        assert_eq!(lamp(&s).why, "1 decision is open");
        s.pulse.decisions_open = 0;
        assert_eq!(bar_line(&s, &BarCfg::default()).text, "●");
        assert_eq!(lamp(&s).state, State::Calm);
        s.error = Some("no task binary".into());
        assert_eq!(bar_line(&s, &BarCfg::default()).class, "error");
    }

    #[test]
    fn red_while_an_alarm_is_open() {
        let mut s = crate::demo::snapshot(NOW, Zone::Fixed(0));
        assert!(alarms(&s).is_empty());
        let i = s.cards.iter().position(|c| c.asks()).unwrap();
        s.cards[i].alarm = true;
        s.cards[i].title = "Fix nightly backup".into();
        // An alarm outranks work the user holds up.
        let l = lamp(&s);
        assert_eq!(l.state, State::Alarm);
        assert_eq!(l.why, "Alarm: Fix nightly backup");
        let line = bar_line(&s, &BarCfg::default());
        assert_eq!(line.class, "alarm");
        assert_eq!(line.text, "● 1");
        assert!(line.tooltip.starts_with("Alarm: Fix nightly backup"));

        let j = s.cards.iter().rposition(|c| c.asks() && !c.alarm).unwrap();
        s.cards[j].alarm = true;
        s.cards[j].title = "Fix notes sync".into();
        assert!(lamp(&s).why.starts_with("2 alarms: "), "{}", lamp(&s).why);
        // One put off until a date is quiet until then.
        let lane = std::mem::replace(&mut s.cards[i].lane, crate::model::Lane::Parked);
        assert_eq!(lamp(&s).why, "Alarm: Fix notes sync");
        s.cards[i].lane = lane;
        // A finished alarm no longer counts.
        s.cards[i].ended = Some(NOW);
        assert_eq!(lamp(&s).why, "Alarm: Fix notes sync");
        // The list failing to load still wins.
        s.error = Some("no task binary".into());
        assert_eq!(lamp(&s).state, State::Error);
    }
}
