//! Startup: the look, the thread that reads the task list, the sockets a
//! second launch and `waybill toggle` reach the running copy by, and the
//! file watches that reread the list when the database changes and restyle
//! when Waybill's config does.

use crate::shell::{Msg, Shell, World};
use crate::theme::Palette;
use crate::views::Tab;
use bar_anchor::boot;
use bar_anchor::control::{self, Claim, Server};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use waybill_core::clock::{self, Zone};
use waybill_core::config::Config;
use waybill_core::model::Snapshot;

/// Waybill's own rules, over the drawers' shared look.
const STYLE: &str = include_str!("style.css");

const HELP: &str = "\
waybill-board: the Waybill window

Usage:
  waybill-board                 Open the board on your task list, or bring
                                the one already open forward
  waybill-board --demo          Open it on a made-up studio's list
  waybill-board --card <uuid>   Open it with one card showing
  waybill-board --fullscreen    Open it fullscreen (--windowed overrides the config)
  waybill-board --drawer        Run the Desk drawer (`waybill toggle` starts it)

For screenshots and checking a layout without a desktop:
  --snapshot <file.json>        Draw a snapshot saved by `waybill snapshot`
  --shot <out.png>              Draw one frame into a PNG and exit
  --tab <now|board|desk|lines|log|pulse>
  --open <text>                 Open the first card whose title has <text>
  --do <words>                  Type <words> on the / line and press Enter
  --press <keys>                Press the open card's keys, one by one
  --size <width>x<height>";

thread_local! {
    /// Held for the life of the process.
    static WATCHES: RefCell<Vec<gio::FileMonitor>> = const { RefCell::new(Vec::new()) };
    /// Live `@wb_*` CSS provider reloaded when `theme.json` or config changes.
    static PALETTE_CSS: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
}

/// Gives `window` the drawers' shared look (bar-anchor's palette and base
/// stylesheet, then Waybill's rules, then the user's style.css files) and
/// the font `theme.font` names. Once per process.
pub fn install_look(window: &impl IsA<gtk::Window>) {
    let (cfg, _) = Config::load();
    let palette = Palette::from_config(&cfg);
    bar_anchor::look::install(
        window,
        "waybill",
        STYLE,
        Some(waybill_core::paths::style_file()),
    );
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&palette.css());
    gtk::style_context_add_provider_for_display(
        &gtk::prelude::WidgetExt::display(window.as_ref()),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
    );
    PALETTE_CSS.with(|slot| *slot.borrow_mut() = Some(provider));
    bar_anchor::look::set_font(cfg.theme.font.as_deref());
    crate::theme::set_current(palette);
    crate::theme::set_scale(bar_anchor::config::Config::load().scale.factor());
}

/// The config or active Lamproom theme changed: CSS tokens, font, and charts.
pub fn restyle() {
    let (cfg, _) = Config::load();
    let palette = Palette::from_config(&cfg);
    PALETTE_CSS.with(|slot| {
        if let Some(provider) = slot.borrow().as_ref() {
            provider.load_from_string(&palette.css());
        }
    });
    bar_anchor::look::set_font(cfg.theme.font.as_deref());
    crate::theme::set_current(palette);
    crate::theme::set_scale(bar_anchor::config::Config::load().scale.factor());
}

/// Watches a folder of the database, the notes or the claims. Their files
/// have no names to watch for (`boot::watch_files` takes names), and another
/// reader's files are not a change to the list.
fn watch_folder(path: PathBuf, on_change: Rc<dyn Fn()>) {
    let monitor = gio::File::for_path(&path)
        .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE);
    if let Ok(m) = monitor {
        m.connect_changed(move |_, file, _, ev| {
            if file
                .path()
                .is_some_and(|p| waybill_core::load::reader_file(&p))
            {
                return;
            }
            if matches!(
                ev,
                gio::FileMonitorEvent::ChangesDoneHint
                    | gio::FileMonitorEvent::Created
                    | gio::FileMonitorEvent::Deleted
            ) {
                on_change();
            }
        });
        WATCHES.with(|w| w.borrow_mut().push(m));
    }
}

/// Watches `claim::dir()`, or its parent until the claims folder is created.
fn watch_claims(path: PathBuf, on_change: Rc<dyn Fn()>) {
    if path.is_dir() {
        watch_folder(path, on_change);
        return;
    }
    let (Some(parent), Some(child)) = (path.parent(), path.file_name().map(|n| n.to_owned()))
    else {
        return;
    };
    if !parent.is_dir() {
        return;
    }
    if let Ok(m) = gio::File::for_path(parent)
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
    {
        let attached = Rc::new(Cell::new(false));
        m.connect_changed(move |_, file, other, ev| {
            let hit = [Some(file), other]
                .into_iter()
                .flatten()
                .filter_map(|f| f.basename())
                .any(|b| b == child);
            if hit
                && matches!(
                    ev,
                    gio::FileMonitorEvent::Created
                        | gio::FileMonitorEvent::MovedIn
                        | gio::FileMonitorEvent::ChangesDoneHint
                )
            {
                if !attached.get() && path.is_dir() {
                    attached.set(true);
                    watch_folder(path.clone(), on_change.clone());
                }
                on_change();
            }
        });
        WATCHES.with(|w| w.borrow_mut().push(m));
    }
}

/// What this process shows: the window, or the drawer.
enum Face {
    Board(Rc<Shell>),
    Drawer(Rc<crate::drawer::Drawer>),
}

/// Where the board's tasks come from.
enum Source {
    Live(Box<Config>),
    Demo,
    File(PathBuf),
}

fn millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Reads the task list, sends it, then waits for a change, or for `every`
/// to pass so "held 12 min" keeps counting. The drawer passes no `every`:
/// it asks for a reading itself while it is open. Reading the database can
/// touch its files, so changes seen until `quiet` are our own and are
/// ignored.
fn loader(
    source: Source,
    notes: Option<PathBuf>,
    tx: async_channel::Sender<Msg>,
    wake: mpsc::Receiver<()>,
    quiet: Arc<AtomicI64>,
    every: Option<Duration>,
) {
    loop {
        quiet.store(millis() + 10_000, Ordering::Relaxed);
        let now = clock::now();
        let snap = match &source {
            Source::Live(cfg) => {
                waybill_core::load::snapshot(cfg, notes.as_deref(), now, Zone::Local)
            }
            Source::Demo => waybill_core::demo::snapshot(now, Zone::Local),
            Source::File(path) => std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<Snapshot>(&t).map_err(|e| e.to_string()))
                .map(|mut snap| {
                    if let Some(dir) = notes.as_deref() {
                        waybill_core::model::read_choices(&mut snap, |c| {
                            waybill_core::act::read_note(dir, &c.uuid)
                        });
                    }
                    snap
                })
                .unwrap_or_else(|e| {
                    Snapshot::failed(now, Zone::Local, format!("{}: {e}", path.display()))
                }),
        };
        quiet.store(millis() + 1_500, Ordering::Relaxed);
        if std::env::var_os("WAYBILL_TRACE").is_some() {
            eprintln!(
                "waybill-board: read {} cards, {} log lines at {}",
                snap.cards.len(),
                snap.log.len(),
                clock::hm(now + snap.offset)
            );
        }
        if tx.send_blocking(Msg::Snapshot(Box::new(snap))).is_err() {
            return;
        }
        if matches!(source, Source::File(_)) {
            return;
        }
        let woken = match every {
            Some(period) => match wake.recv_timeout(period) {
                Ok(()) => true,
                Err(mpsc::RecvTimeoutError::Timeout) => false,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
            None => match wake.recv() {
                Ok(()) => true,
                Err(_) => return,
            },
        };
        if woken {
            // Let a burst of writes finish, then read once.
            std::thread::sleep(Duration::from_millis(350));
            while wake.try_recv().is_ok() {}
        }
    }
}

/// The application id, which compositors see as the window's class.
pub const APP_ID: &str = "io.github.nathanielinman.Waybill";

fn board_socket() -> PathBuf {
    waybill_core::paths::runtime_dir().join("board.sock")
}

fn drawer_socket() -> PathBuf {
    waybill_core::paths::runtime_dir().join("drawer.sock")
}

/// What reaches the running board or drawer on its socket: one JSON object
/// per connection, `{"present": {"card": ...}}` for the board and
/// `{"toggle": <anchor>}` (from `waybill toggle`) for the drawer.
fn heard(value: serde_json::Value) -> Option<Msg> {
    if let Some(present) = value.get("present") {
        let card = present
            .get("card")
            .and_then(|c| c.as_str())
            .map(String::from);
        return Some(Msg::Present(card));
    }
    let anchor = value.get("toggle")?;
    Some(Msg::Toggle(
        serde_json::from_value::<bar_anchor::Anchor>(anchor.clone()).ok(),
    ))
}

/// Hands what arrives on `server` to the main loop.
fn serve(server: Server, tx: async_channel::Sender<Msg>) {
    server.serve(move |value: serde_json::Value| match heard(value) {
        Some(msg) => tx.send_blocking(msg).is_ok(),
        None => true,
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LuaFocus {
    Focused,
    NotFound,
    Unsupported,
}

fn parse_hypr_lua_focus(reply: &str) -> LuaFocus {
    if reply.trim() == "ok" {
        LuaFocus::Focused
    } else if reply.contains("window not found") {
        LuaFocus::NotFound
    } else {
        LuaFocus::Unsupported
    }
}

fn hypr_focus_with<F>(target: &str, mut query: F) -> bool
where
    F: FnMut(&str) -> anyhow::Result<String>,
{
    // Hyprland with a Lua config takes a dispatcher expression;
    // older ones take the dispatcher's name. Leading `/` marks
    // empty IPC flags, matching what `hyprctl dispatch` sends.
    let cmd = format!("/dispatch hl.dsp.focus({{ window = \"{target}\" }})");
    let Ok(reply) = query(&cmd) else {
        return false;
    };
    match parse_hypr_lua_focus(&reply) {
        LuaFocus::Focused => true,
        LuaFocus::NotFound => false,
        LuaFocus::Unsupported => {
            query(&format!("/dispatch focuswindow {target}")).is_ok_and(|out| out.trim() == "ok")
        }
    }
}

/// Asks the compositor to bring the board forward, wherever it is. A
/// window cannot do this for itself on Wayland; without a compositor we
/// know how to ask, it stays where it is and shows as wanting attention.
pub fn raise() {
    match bar_anchor::compositor() {
        Some("Hyprland") => {
            hypr_focus_with(&format!("class:{APP_ID}"), bar_anchor::hypr::query);
        }
        Some("sway") => {
            let _ = std::process::Command::new("swaymsg")
                .args([&format!("[app_id=\"{APP_ID}\"]"), "focus"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        _ => {}
    }
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

/// Takes the socket at `sock` for this copy. `None` when another copy holds
/// it, or when it cannot be had (reported, and this copy goes on without).
fn claim(sock: PathBuf, lock: &str) -> Result<Option<Server>, ()> {
    match control::claim(&sock, &sock.with_file_name(lock)) {
        Ok(Claim::Ours(server)) => Ok(Some(server)),
        Ok(Claim::Taken) => Err(()),
        Err(e) => {
            eprintln!("waybill-board: {}: {e}", sock.display());
            Ok(None)
        }
    }
}

pub fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if boot::version_flag("waybill-board", env!("CARGO_PKG_VERSION")) {
        return glib::ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return glib::ExitCode::SUCCESS;
    }
    let drawer = args.iter().any(|a| a == "--drawer");
    let shot = arg(&args, "--shot");
    // The board on the real list is one window. A second launch hands
    // itself to the first, which is how the drawer and the bar reach a
    // board that lives on its own workspace. The demo, a saved snapshot, a
    // screenshot and the drawer are their own processes; there is one
    // drawer, and a screenshot of it is its own.
    let resident = !["--demo", "--snapshot", "--shot", "--drawer"]
        .iter()
        .any(|flag| args.iter().any(|a| a == flag));
    let server = if drawer && shot.is_none() {
        match claim(drawer_socket(), "drawer.lock") {
            Ok(s) => s,
            Err(()) => {
                eprintln!("waybill-board: a drawer is already running");
                return glib::ExitCode::SUCCESS;
            }
        }
    } else if resident {
        match claim(board_socket(), "board.lock") {
            Ok(s) => s,
            Err(()) => {
                let card = arg(&args, "--card");
                let present = serde_json::json!({ "present": { "card": card } });
                return glib::ExitCode::from(control::hand_over(&board_socket(), &present) as u8);
            }
        }
    } else {
        None
    };
    let app = boot::application(APP_ID);
    let server = Cell::new(server);
    let begin = move |app: &gtk::Application| start(app, &args, server.take());
    if drawer {
        // A closed drawer has no window, and must not end the process.
        boot::on_activate_once(&app, begin);
    } else {
        // The board ends when its window closes, so it is not held open.
        let built = Cell::new(false);
        app.connect_activate(move |app| {
            if !built.replace(true) {
                begin(app);
            }
        });
    }
    app.run_with_args::<&str>(&[])
}

fn start(app: &gtk::Application, args: &[String], server: Option<Server>) {
    let shot = arg(args, "--shot");
    if shot.is_some() {
        crate::charts::STILL.store(true, Ordering::Relaxed);
    }
    let (cfg, problem) = Config::load();
    if let Some(p) = problem {
        eprintln!("waybill-board: config ignored: {p}");
    }
    let (source, notes, data) = if args.iter().any(|a| a == "--demo") {
        (Source::Demo, None, None)
    } else if let Some(file) = arg(args, "--snapshot") {
        (
            Source::File(PathBuf::from(file)),
            waybill_core::load::notes_dir(&cfg),
            None,
        )
    } else {
        let data = waybill_core::load::data_dir(&cfg);
        let notes = waybill_core::load::notes_dir_from(&cfg, data.as_deref());
        (Source::Live(Box::new(cfg.clone())), notes, data)
    };
    let size = arg(args, "--size")
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((1560, 960));

    let (tx, rx) = async_channel::unbounded::<Msg>();
    let (wake, woken) = mpsc::channel::<()>();
    let world = World {
        desk: matches!(source, Source::Live(_)).then(|| {
            Arc::new(waybill_core::agent::Desk {
                cfg: cfg.clone(),
                notes: notes.clone(),
                zone: Zone::Local,
            })
        }),
        demo: matches!(source, Source::Demo),
    };
    let drawer = args.iter().any(|a| a == "--drawer");
    let dirty = Arc::new(AtomicBool::new(false));
    // Prime the active bar-anchor scale before widgets compute initial sizes.
    crate::theme::set_scale(bar_anchor::config::Config::load().scale.factor());
    // One drawer open at a time across the apps: another app's drawer
    // opening closes this one. Not for a screenshot.
    let (face, drawers, open_flag) = if drawer {
        let d = crate::drawer::Drawer::new(
            app,
            tx.clone(),
            world,
            wake.clone(),
            dirty.clone(),
            shot.is_some(),
        );
        install_look(d.window());
        let open_flag = d.open_flag();
        let drawers = (shot.is_none())
            .then(|| {
                boot::join_drawers_when("waybill", open_flag.clone(), &tx, || {
                    Msg::OtherDrawerOpened
                })
            })
            .flatten();
        if shot.is_none() {
            d.enable_idle_exit(app, Duration::from_secs(600), || true);
        }
        // A logout or an upgrade gives the mouse binds back first.
        let (dd, a) = (d.clone(), app.clone());
        boot::on_terminate(move || dd.quit(&a));
        (Face::Drawer(d), drawers, Some(open_flag))
    } else {
        let shell = Shell::new(app, tx.clone(), world, wake.clone(), size);
        shell.window.add_css_class("board-window");
        install_look(&shell.window);
        let fullscreen = !args.iter().any(|a| a == "--windowed")
            && (cfg.board.fullscreen || args.iter().any(|a| a == "--fullscreen"));
        if fullscreen && shot.is_none() {
            shell.window.fullscreen();
        }
        match arg(args, "--tab").as_deref() {
            // The Board's lanes, for a screenshot of them.
            Some("lanes") => {
                shell.set_tab(Tab::Board);
                shell.show_lanes();
            }
            Some(t) => {
                if let Some(tab) = Tab::parse(t) {
                    shell.set_tab(tab);
                }
            }
            None => {}
        }
        (Face::Board(shell), None, None)
    };
    if let Some(server) = server {
        serve(server, tx.clone());
    }

    let quiet = Arc::new(AtomicI64::new(0));
    let mut config_watch = vec![];
    if shot.is_none() {
        let on_change: Rc<dyn Fn()> = {
            let (wake, quiet, dirty, open_flag) =
                (wake.clone(), quiet.clone(), dirty.clone(), open_flag);
            Rc::new(move || {
                if millis() <= quiet.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(open) = &open_flag
                    && !open.load(Ordering::Acquire)
                {
                    dirty.store(true, Ordering::Release);
                    return;
                }
                let _ = wake.send(());
            })
        };
        // The database, the notes beside it, and the active claims folder.
        for dir in data.into_iter().chain(notes.clone()) {
            watch_folder(dir, on_change.clone());
        }
        if matches!(source, Source::Live(_)) {
            watch_claims(waybill_core::claim::dir(), on_change);
        }
        let tx = tx.clone();
        let watched = [waybill_core::paths::config_file()]
            .into_iter()
            .chain(bar_anchor::palette::theme_json_path())
            .chain(bar_anchor::config::config_path());
        config_watch = boot::watch_files(watched, move || {
            let _ = tx.send_blocking(Msg::Restyle);
        });
    }
    let loader_tx = tx.clone();
    // Both board and drawer reload only when watched files change, a claim
    // flips state, an action completes, or the drawer opens fresh.
    std::thread::spawn(move || {
        // Held so the channel stays open for as long as the loader runs.
        let _wake = wake;
        loader(source, notes, loader_tx, woken, quiet, None)
    });

    let open = arg(args, "--open");
    let card = arg(args, "--card");
    let typed = arg(args, "--do");
    let pressed = arg(args, "--press");
    let app = app.clone();
    if let Face::Board(shell) = &face {
        shell.window.present();
    }
    let first = Cell::new(true);
    boot::run_loop(rx, (drawers, config_watch), move |msg| {
        let is_snapshot = matches!(msg, Msg::Snapshot(_));
        match &face {
            Face::Board(shell) => shell.handle(msg),
            Face::Drawer(d) => d.handle(msg),
        }
        if !(first.get() && is_snapshot) {
            return;
        }
        first.set(false);
        match &face {
            Face::Board(shell) => {
                if let Some(text) = &open {
                    shell.open_titled(text);
                }
                if let Some(id) = &card {
                    shell.open_card(id);
                }
                if let Some(text) = &typed {
                    shell.type_line(text);
                }
                if let Some(keys) = &pressed {
                    for ch in keys.chars() {
                        shell.press(ch);
                    }
                }
                if let Some(out) = shot.clone() {
                    shell.shoot(out, size, app.clone());
                }
            }
            Face::Drawer(d) => {
                if let Some(out) = shot.clone() {
                    d.shoot(out, app.clone());
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_sockets_hear() {
        let heard = |s: &str| heard(serde_json::from_str(s).unwrap());
        assert!(matches!(
            heard(r#"{"present":{"card":"1dea"}}"#),
            Some(Msg::Present(Some(c))) if c == "1dea"
        ));
        assert!(matches!(
            heard(r#"{"present":{"card":null}}"#),
            Some(Msg::Present(None))
        ));
        assert!(matches!(
            heard(r#"{"toggle":null}"#),
            Some(Msg::Toggle(None))
        ));
        // An anchor it cannot read still toggles, at no anchor.
        assert!(matches!(heard(r#"{"toggle":7}"#), Some(Msg::Toggle(None))));
        assert!(heard(r#"{"hide":true}"#).is_none());
    }

    #[test]
    fn parse_hypr_lua_focus_classifies_replies() {
        assert_eq!(parse_hypr_lua_focus("ok"), LuaFocus::Focused);
        assert_eq!(parse_hypr_lua_focus("ok\n"), LuaFocus::Focused);
        assert_eq!(
            parse_hypr_lua_focus("warning: =[C]:-1: hl.focus: window not found"),
            LuaFocus::NotFound
        );
        assert_eq!(
            parse_hypr_lua_focus("warning: =[C]:-1: hl.focus: window not found\n"),
            LuaFocus::NotFound
        );
        assert_eq!(
            parse_hypr_lua_focus("Invalid dispatcher"),
            LuaFocus::Unsupported
        );
        assert_eq!(
            parse_hypr_lua_focus("error: bad syntax"),
            LuaFocus::Unsupported
        );
        assert_eq!(parse_hypr_lua_focus(""), LuaFocus::Unsupported);
    }

    #[test]
    fn hypr_focus_with_uses_ipc_and_falls_back_cleanly() {
        let target = format!("class:{APP_ID}");

        let mut calls = vec![];
        assert!(hypr_focus_with(&target, |cmd| {
            calls.push(cmd.to_string());
            Ok("ok".into())
        }));
        assert_eq!(
            calls,
            [format!(
                "/dispatch hl.dsp.focus({{ window = \"class:{APP_ID}\" }})"
            )]
        );

        // Lua not-found does not fall back to focuswindow.
        let mut calls = vec![];
        assert!(!hypr_focus_with(&target, |cmd| {
            calls.push(cmd.to_string());
            Ok("warning: =[C]:-1: hl.focus: window not found".into())
        }));
        assert_eq!(calls.len(), 1);

        // Non-Lua Hyprland falls back to focuswindow.
        let mut calls = vec![];
        assert!(hypr_focus_with(&target, |cmd| {
            calls.push(cmd.to_string());
            if calls.len() == 1 {
                Ok("Invalid dispatcher".into())
            } else {
                Ok("ok".into())
            }
        }));
        assert_eq!(
            calls,
            [
                format!("/dispatch hl.dsp.focus({{ window = \"class:{APP_ID}\" }})"),
                format!("/dispatch focuswindow class:{APP_ID}"),
            ]
        );

        let mut calls = vec![];
        assert!(!hypr_focus_with(&target, |cmd| {
            calls.push(cmd.to_string());
            if calls.len() == 1 {
                Ok("Invalid dispatcher".into())
            } else {
                Ok("Window not found".into())
            }
        }));
        assert_eq!(calls.len(), 2);

        // Error reply also falls back to focuswindow.
        let mut calls = vec![];
        assert!(hypr_focus_with(&target, |cmd| {
            calls.push(cmd.to_string());
            if calls.len() == 1 {
                Ok("error: unexpected".into())
            } else {
                Ok("ok".into())
            }
        }));
        assert_eq!(
            calls,
            [
                format!("/dispatch hl.dsp.focus({{ window = \"class:{APP_ID}\" }})"),
                format!("/dispatch focuswindow class:{APP_ID}"),
            ]
        );

        // IPC error returns false without fallback.
        let mut calls = vec![];
        assert!(!hypr_focus_with(&target, |cmd| {
            calls.push(cmd.to_string());
            Err(anyhow::anyhow!("socket closed"))
        }));
        assert_eq!(calls.len(), 1);
    }
}
