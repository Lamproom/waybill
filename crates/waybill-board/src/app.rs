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
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use waybill_core::agent::Desk;
use waybill_core::clock::{self, Zone};
use waybill_core::config::Config;
use waybill_core::load::Folders;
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
    /// The database's folder and the notes, and the files that say where
    /// they are. Each set is replaced when the list may be somewhere else:
    /// under the same name there can be another folder by then.
    static FOLDERS: RefCell<Vec<gio::FileMonitor>> = const { RefCell::new(Vec::new()) };
    static SETTINGS: RefCell<Vec<gio::FileMonitor>> = const { RefCell::new(Vec::new()) };
    static FEEDS: RefCell<Vec<gio::FileMonitor>> = const { RefCell::new(Vec::new()) };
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
fn watch_folder(path: &Path, on_change: Rc<dyn Fn()>) -> Option<gio::FileMonitor> {
    let m = gio::File::for_path(path)
        .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        .ok()?;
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
    Some(m)
}

/// Lets go of a set of watches. Before the new ones are made, not after:
/// GLib keeps one watch for each path, so a new monitor of a path that is
/// still watched would go on watching the folder that was there before.
fn let_go(set: &'static std::thread::LocalKey<RefCell<Vec<gio::FileMonitor>>>) {
    for m in set.take() {
        m.cancel();
    }
}

/// Watches exactly these folders for changes to the list. The settings are
/// let go too, since the taskrc can be in one of them: watch them after.
fn watch_list(folders: &[PathBuf], on_change: &Rc<dyn Fn()>) {
    let_go(&SETTINGS);
    let_go(&FOLDERS);
    FOLDERS.set(
        folders
            .iter()
            .filter_map(|path| watch_folder(path, on_change.clone()))
            .collect(),
    );
}

/// Watches the config, the taskrc and the suite's theme.
fn watch_settings(taskrc: Option<PathBuf>, on_change: &Rc<dyn Fn()>) {
    let files = [waybill_core::paths::config_file()]
        .into_iter()
        .chain(taskrc)
        .chain(bar_anchor::palette::theme_json_path())
        .chain(bar_anchor::config::config_path());
    let_go(&SETTINGS);
    let on_change = on_change.clone();
    SETTINGS.set(boot::watch_files(files, move || on_change()));
}

/// Watches external feed paths (broker asks directory, Switchyard probes.json, custom files).
fn watch_feeds(targets: &[PathBuf], on_change: &Rc<dyn Fn()>) {
    let_go(&FEEDS);
    let mut mons = Vec::new();
    for path in targets {
        if path.is_dir() {
            if let Some(m) = watch_folder(path, on_change.clone()) {
                mons.push(m);
            }
        } else if let Some(parent) = path.parent().filter(|p| p.is_dir()) {
            let file_name = path.file_name().map(|n| n.to_owned());
            if let Ok(m) = gio::File::for_path(parent)
                .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            {
                let cb = on_change.clone();
                m.connect_changed(move |_, file, other, ev| {
                    let hit = match &file_name {
                        Some(name) => [Some(file), other]
                            .into_iter()
                            .flatten()
                            .filter_map(|f| f.basename())
                            .any(|b| b == *name),
                        None => true,
                    };
                    if hit
                        && matches!(
                            ev,
                            gio::FileMonitorEvent::Created
                                | gio::FileMonitorEvent::Deleted
                                | gio::FileMonitorEvent::MovedIn
                                | gio::FileMonitorEvent::ChangesDoneHint
                        )
                    {
                        cb();
                    }
                });
                mons.push(m);
            }
        }
    }
    FEEDS.set(mons);
}

/// Watches `claim::dir()`, or its parent until the claims folder is created.
fn watch_claims(path: PathBuf, on_change: Rc<dyn Fn()>) {
    let keep = |m: Option<gio::FileMonitor>| WATCHES.with(|w| w.borrow_mut().extend(m));
    if path.is_dir() {
        keep(watch_folder(&path, on_change));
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
                    let m = watch_folder(&path, on_change.clone());
                    WATCHES.with(|w| w.borrow_mut().extend(m));
                }
                on_change();
            }
        });
        keep(Some(m));
    }
}

/// What this process shows: the window, or the drawer.
enum Face {
    Board(Rc<Shell>),
    Drawer(Rc<crate::drawer::Drawer>),
}

/// Where the board's tasks come from.
enum Source {
    Live,
    Demo { with_queue: bool },
    File(PathBuf),
}

/// Where the live list is right now.
#[derive(PartialEq)]
struct Place {
    cfg: Config,
    at: Folders,
}

impl Place {
    /// What `last` found is kept while the config is the same and the list
    /// has not moved.
    fn find(last: Option<&Place>) -> Place {
        let (cfg, _) = Config::load();
        let at = match last.filter(|l| l.cfg == cfg) {
            Some(l) => {
                let mut at = l.at.clone();
                at.follow(&cfg);
                at
            }
            None => Folders::find(&cfg),
        };
        Place { cfg, at }
    }

    /// Where actions are written. A config that will not load names no list
    /// to write to: the defaults it falls back to may be another one.
    fn desk(&self) -> Option<Arc<Desk>> {
        self.cfg.broken.is_none().then(|| {
            Arc::new(Desk {
                cfg: self.cfg.clone(),
                notes: self.at.notes.clone(),
                zone: Zone::Local,
            })
        })
    }

    fn folders(&self) -> Vec<PathBuf> {
        self.at.data.iter().chain(&self.at.notes).cloned().collect()
    }
}

/// How often the loader looks whether the list is where it was. Nothing says
/// that a link was pointed elsewhere, that a disk was mounted over the
/// folder, or that Taskwarrior can say again where the list is.
const SETTLE: Duration = Duration::from_secs(60);

/// Reads the task list, sends it, then waits to be woken: by a change to a
/// watched file, an action, or a timer of the window's. A read's own touches
/// on the database never wake it (`load::reader_file`).
fn loader(
    source: Source,
    notes: Option<PathBuf>,
    tx: async_channel::Sender<Msg>,
    wake: mpsc::Receiver<()>,
) {
    let mut place: Option<Place> = None;
    loop {
        let now = clock::now();
        let snap = match &source {
            Source::Live => {
                let found = Place::find(place.as_ref());
                if place.as_ref() != Some(&found) {
                    // The folders are watched before the list is read, so a
                    // write between the two is heard.
                    let (done, watching) = mpsc::channel();
                    let taskrc = waybill_core::load::taskrc(&found.cfg);
                    let moved = Msg::Place(found.desk(), found.folders(), taskrc, done);
                    if tx.send_blocking(moved).is_err() {
                        return;
                    }
                    let _ = watching.recv_timeout(Duration::from_secs(5));
                }
                let snap = waybill_core::load::snapshot(
                    &found.cfg,
                    found.at.notes.as_deref(),
                    now,
                    Zone::Local,
                );
                place = Some(found);
                snap
            }
            Source::Demo { with_queue } => {
                let mut snap = waybill_core::demo::snapshot(now, Zone::Local);
                if *with_queue {
                    snap.queue = waybill_core::feeds::demo_items(now);
                }
                snap
            }
            Source::File(path) => saved(path, notes.as_deref(), now),
        };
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
        loop {
            match wake.recv_timeout(SETTLE) {
                Ok(()) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if place.as_ref().is_some_and(|p| Place::find(Some(p)) != *p) {
                        break;
                    }
                }
            }
        }
        // Let a burst of writes finish, then read once.
        std::thread::sleep(Duration::from_millis(350));
        while wake.try_recv().is_ok() {}
    }
}

/// A snapshot from `waybill snapshot`, with the choices its notes offer.
fn saved(path: &Path, notes: Option<&Path>, now: i64) -> Snapshot {
    std::fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str::<Snapshot>(&t).map_err(|e| e.to_string()))
        .map(|mut snap| {
            if let Some(dir) = notes {
                waybill_core::model::read_choices(&mut snap, |c| {
                    waybill_core::act::read_note(dir, &c.uuid)
                });
            }
            snap
        })
        .unwrap_or_else(|e| Snapshot::failed(now, Zone::Local, format!("{}: {e}", path.display())))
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
/// `{"toggle": <anchor>}`, `{"show": <anchor>}` or `{"hide": true}` (from the
/// `waybill` commands of those names) for the drawer.
fn heard(value: serde_json::Value) -> Option<Msg> {
    if let Some(present) = value.get("present") {
        let card = present
            .get("card")
            .and_then(|c| c.as_str())
            .map(String::from);
        return Some(Msg::Present(card));
    }
    if value.get("hide").is_some() {
        return Some(Msg::Close);
    }
    let at = |a: &serde_json::Value| serde_json::from_value::<bar_anchor::Anchor>(a.clone()).ok();
    if let Some(anchor) = value.get("show") {
        return Some(Msg::Show(at(anchor)));
    }
    Some(Msg::Toggle(at(value.get("toggle")?)))
}

/// Hands what arrives on `server` to the main loop.
fn serve(server: Server, tx: async_channel::Sender<Msg>) {
    server.serve(move |value: serde_json::Value| match heard(value) {
        Some(msg) => tx.send_blocking(msg).is_ok(),
        None => true,
    });
}

/// Asks the compositor to bring the board forward, wherever it is. A
/// window cannot do this for itself on Wayland; without a compositor we
/// know how to ask, it stays where it is and shows as wanting attention.
pub fn raise() {
    let _ = bar_anchor::focus(&bar_anchor::WindowTarget::AppId(APP_ID.into()));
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
    let (source, notes) = if args.iter().any(|a| a == "--demo") {
        (
            Source::Demo {
                with_queue: args.iter().any(|a| a == "--demo-queue"),
            },
            None,
        )
    } else if let Some(file) = arg(args, "--snapshot") {
        (
            Source::File(PathBuf::from(file)),
            waybill_core::load::notes_dir(&cfg),
        )
    } else {
        (Source::Live, None)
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
        live: matches!(source, Source::Live),
        // The loader finds it and says so (`Msg::Place`) before it reads.
        desk: RefCell::new(None),
        demo: matches!(source, Source::Demo { .. }),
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

    let on_change: Rc<dyn Fn()> = {
        let (wake, dirty) = (wake.clone(), dirty.clone());
        Rc::new(move || {
            if let Some(open) = &open_flag
                && !open.load(Ordering::Acquire)
            {
                dirty.store(true, Ordering::Release);
                return;
            }
            let _ = wake.send(());
        })
    };
    let restyle: Rc<dyn Fn()> = {
        let (tx, on_change) = (tx.clone(), on_change.clone());
        Rc::new(move || {
            let _ = tx.send_blocking(Msg::Restyle);
            // It may name another list, or load again after a typo.
            on_change();
        })
    };
    let watching = shot.is_none();
    if watching {
        if matches!(source, Source::Live) {
            for dir in waybill_core::claim::dirs() {
                watch_claims(dir, on_change.clone());
            }
        }
        watch_settings(None, &restyle);
    }
    let loader_tx = tx.clone();
    std::thread::spawn(move || {
        // Held so the channel stays open for as long as the loader runs.
        let _wake = wake;
        loader(source, notes, loader_tx, woken)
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
    boot::run_loop(rx, drawers, move |msg| {
        let msg = match msg {
            Msg::Place(desk, folders, taskrc, done) => {
                if watching {
                    watch_list(&folders, &on_change);
                    watch_settings(Some(taskrc), &restyle);
                    let cfg = Config::load().0;
                    let targets = waybill_core::feeds::watch_targets(&cfg);
                    watch_feeds(&targets, &on_change);
                }
                match &face {
                    Face::Board(shell) => shell.set_desk(desk),
                    Face::Drawer(d) => d.set_desk(desk),
                }
                let _ = done.send(());
                return;
            }
            msg => msg,
        };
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
        assert!(matches!(heard(r#"{"show":null}"#), Some(Msg::Show(None))));
        assert!(matches!(heard(r#"{"hide":true}"#), Some(Msg::Close)));
        assert!(heard(r#"{"dance":true}"#).is_none());
    }
}
