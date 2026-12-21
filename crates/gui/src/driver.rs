//! Joins the app to the window: backend events arrive in batches on the UI thread, what the
//! user does reaches the app, the app's commands go to the backends, and the window is brought
//! up to date after each. Timers (the reader's deadlines, folded toasts, the notice fade, the
//! clock) are one `slint::Timer` re-armed to the app's next deadline, plus a one-second tick and
//! a two-second look at whether the Windows session is still there.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::time::Duration;

use chatcli_core::log;
use chatcli_core::model::{now_ms, CommandTx, Event, EventRx, Network, Status};
use chatcli_core::runtime::UiCtx;
use chatcli_core::settings::{
    ChatPattern, GuiDensity, GuiSettings, GuiTheme, MessageLayout, NetworkColumn,
};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{
    ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel,
};
use tokio::time::{timeout_at, Instant};

use crate::app::{
    CardItem, Decode, DecodeJob, GuiApp, InspectJob, KeyLine, MsgAction, OpenJob, Out, PickerTab,
};
use crate::audio::input::{self, Mic, Tone};
use crate::audio::output::{Device, Factory, Null};
use crate::audio::record::{self, Recorder};
use crate::audio::Player;
use crate::away;
use crate::bind::{self, PrefItem};
use crate::clip::{self, Clipboard};
use crate::clock::Fmt;
use crate::colours::{self, Rgb};
use crate::dialog;
use crate::find;
use crate::motion;
use crate::pics::{self, Picture};
use crate::prefs::{self, Page};
use crate::qr;
use crate::relay::{self, Line};
use crate::room;
use crate::ui::{
    AboutLine, Attachment, ChatRow, EmojiRow, FindRow, Look as UiLook, MainWindow, MemberRow,
    MenuRow, MsgRow, NetTab, PanelDocRow, PanelLinkRow, PanelMediaRow, PopupRow, PrefRow,
    RelayLine, StickerRow, SwitchRow, Theme,
};
use crate::view::{
    self, BodyCache, ChatItem, DocItem, EmojiItem, FindItem, Kind, LinkItem, Look, MediaLine,
    MemberItem, MsgItem, PopupLine, StickerCell, SwitchItem, TabView,
};
use crate::winstate::{self, Change, Drag};

/// Most events handed to the window in one go, and how long the pump waits for more.
const BATCH_MAX: usize = 256;
const BATCH_WINDOW: Duration = Duration::from_millis(16);

/// How often the window asks the audio player where it is while something plays.
const AUDIO_POLL: Duration = Duration::from_millis(250);

/// The sound device for a real run. The demo and every test play through the null output: no
/// device is opened and nothing makes a sound.
fn audio_factory(demo: bool) -> Factory {
    if std::env::var_os("CHATCLI_GUI_SHOT").is_some() {
        // A screenshot never moves a note on.
        Null::frozen_factory()
    } else if demo || cfg!(test) {
        Null::factory()
    } else {
        Device::factory()
    }
}

/// How often the window asks the recorder how long the note is while one is made.
const RECORD_POLL: Duration = Duration::from_millis(250);

/// The microphone for a real run. The demo, the screenshots and every test record from a
/// generated tone: the real microphone is never opened by anything but a real run.
fn input_factory(demo: bool) -> input::Factory {
    if std::env::var_os("CHATCLI_GUI_SHOT").is_some() || demo || cfg!(test) {
        Tone::factory()
    } else {
        Mic::factory()
    }
}

/// How often a focused window asks whether the Windows session is still there.
const AWAY_POLL: Duration = Duration::from_secs(2);

/// The next group of backend events: the first one that arrives, then any that follow within
/// `window`, up to `max`. None once the channel is closed and drained.
pub async fn next_batch(events: &mut EventRx, max: usize, window: Duration) -> Option<Vec<Event>> {
    let mut batch = vec![events.recv().await?];
    let until = Instant::now() + window;
    while batch.len() < max {
        match timeout_at(until, events.recv()).await {
            Ok(Some(ev)) => batch.push(ev),
            _ => break,
        }
    }
    Some(batch)
}

thread_local! {
    /// The shell the pump delivers to: the UI thread's own.
    static SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}

/// Reads `events` on the runtime and hands each batch to the UI thread.
fn spawn_pump(mut events: EventRx) {
    tokio::spawn(async move {
        while let Some(batch) = next_batch(&mut events, BATCH_MAX, BATCH_WINDOW).await {
            let delivered = slint::invoke_from_event_loop(move || {
                SHELL.with(|s| {
                    if let Some(shell) = s.borrow().clone() {
                        shell.handle_batch(batch);
                    }
                });
            });
            if delivered.is_err() {
                break;
            }
        }
    });
}

/// What decides whether the message rows must be built again: another chat, a change to its
/// messages or to how they read, a different layout, or the day turning (Today, Yesterday).
#[derive(Debug, Clone, PartialEq)]
struct MsgSig {
    chat: Option<(Network, String)>,
    rev: u64,
    fmt: Fmt,
    day: Option<chrono::NaiveDate>,
}

/// What the models show now, as plain rows, so the next refresh changes only what differs.
fn colour(c: Rgb) -> slint::Color {
    slint::Color::from_rgb_u8(c.0, c.1, c.2)
}

fn ui_look(l: &colours::Look) -> UiLook {
    UiLook {
        set: l.set,
        fill: colour(l.fill),
        text: colour(l.text),
        dim: colour(l.dim),
        faint: colour(l.faint),
        link: colour(l.link),
        mark: colour(l.mark),
        hover: colour(l.hover),
        selected: colour(l.selected),
        edge: colour(l.edge),
        line: colour(l.line),
    }
}

/// The pattern's tile as an image, empty for the plain pattern.
fn tile_image(pattern: ChatPattern, ink: Option<colours::Ink>) -> Image {
    let Some((w, h, px)) = ink.and_then(|i| colours::tile(pattern, i)) else {
        return Image::default();
    };
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    buf.make_mut_bytes().copy_from_slice(&px);
    Image::from_rgba8(buf)
}

/// Gives `Theme` the colours of the settings in both modes (Theme picks by its own `dark`), and
/// returns the line for the sample: the lowest text ratio.
pub fn apply_colours(theme: &Theme, g: &GuiSettings) -> String {
    let c = colours::derive(g)
        .or_else(|| colours::derive(&GuiSettings::default()))
        .expect("the default colours read");
    let (l, d) = (&c.light, &c.dark);
    theme.set_accent_light(colour(l.accent.accent));
    theme.set_accent_dark(colour(d.accent.accent));
    theme.set_accent_solid_light(colour(l.accent.solid));
    theme.set_accent_solid_dark(colour(d.accent.solid));
    theme.set_accent_soft_light(
        colour(l.accent.accent).with_alpha(f32::from(l.accent.soft_alpha) / 255.0),
    );
    theme.set_accent_soft_dark(
        colour(d.accent.accent).with_alpha(f32::from(d.accent.soft_alpha) / 255.0),
    );
    theme.set_link_light(colour(l.accent.link));
    theme.set_link_dark(colour(d.accent.link));
    theme.set_focus_light(colour(l.accent.focus));
    theme.set_focus_dark(colour(d.accent.focus));
    theme.set_mark_light(colour(l.accent.mark));
    theme.set_mark_dark(colour(d.accent.mark));
    theme.set_own_light(ui_look(&l.own));
    theme.set_own_dark(ui_look(&d.own));
    theme.set_other_light(ui_look(&l.other));
    theme.set_other_dark(ui_look(&d.other));
    theme.set_back_light(ui_look(&l.back));
    theme.set_back_dark(ui_look(&d.back));
    theme.set_own_explicit(!g.bubble_own.is_empty());
    theme.set_pattern_light(tile_image(g.chat_pattern, l.pattern));
    theme.set_pattern_dark(tile_image(g.chat_pattern, d.pattern));
    colours::ratio_note(&c)
}

#[derive(Default)]
struct Shown {
    tabs: Vec<TabView>,
    chats: Vec<ChatItem>,
    messages: Vec<MsgItem>,
    /// What the message rows were built from.
    msg_sig: Option<MsgSig>,
    /// The chat the messages belong to: another chat is a new list, shown from its bottom.
    messages_of: Option<(Network, String)>,
    /// The oldest message held for that chat: a different one means older messages were added
    /// above, and the view must move with them.
    oldest: Option<String>,
    switch: Vec<SwitchItem>,
    picker_recent: Vec<EmojiItem>,
    picker_rest: Vec<EmojiItem>,
    picker_stickers: Vec<StickerCell>,
    menu: Vec<(&'static str, &'static str)>,
    popup: Vec<PopupLine>,
    members: Vec<MemberItem>,
    media_rows: Vec<MediaLine>,
    doc_rows: Vec<DocItem>,
    link_rows: Vec<LinkItem>,
    find: Vec<FindItem>,
    prefs: Vec<PrefItem>,
    relay_lines: Vec<Line>,
    about: Vec<(&'static str, String)>,
    key_lines: Vec<KeyLine>,
    draft_epoch: u64,
    cursor_epoch: u64,
    pin_epoch: u64,
    focus_epoch: u64,
    /// The theme, radius, motion and bubble layout last given to the window, so the window's own
    /// copy (a screenshot's) is not overwritten on every refresh.
    look: Option<(GuiTheme, u8, bool, bool, u16)>,
    /// The colour settings last turned into the window's colours.
    colours: Option<(String, String, String, String, ChatPattern)>,
    /// The network column and chat list width last given to the window, likewise.
    columns: Option<(bool, u16)>,
    /// Compact rows and the top bar, last given to the window.
    arrangement: Option<(bool, bool)>,
    panel_width: Option<u16>,
    qr_code: String,
    qr: Image,
    cards: Vec<CardItem>,
}

pub struct Shell {
    me: Weak<Shell>,
    window: slint::Weak<MainWindow>,
    app: RefCell<GuiApp>,
    commands: HashMap<Network, CommandTx>,
    tabs: Rc<VecModel<NetTab>>,
    chats: Rc<VecModel<ChatRow>>,
    messages: Rc<VecModel<MsgRow>>,
    switch: Rc<VecModel<SwitchRow>>,
    picker_recent: Rc<VecModel<EmojiRow>>,
    picker_rest: Rc<VecModel<EmojiRow>>,
    picker_stickers: Rc<VecModel<StickerRow>>,
    menu: Rc<VecModel<MenuRow>>,
    popup: Rc<VecModel<PopupRow>>,
    members: Rc<VecModel<MemberRow>>,
    media_rows: Rc<VecModel<PanelMediaRow>>,
    doc_rows: Rc<VecModel<PanelDocRow>>,
    link_rows: Rc<VecModel<PanelLinkRow>>,
    find: Rc<VecModel<FindRow>>,
    prefs: Rc<VecModel<PrefRow>>,
    relay_lines: Rc<VecModel<RelayLine>>,
    about: Rc<VecModel<AboutLine>>,
    key_lines: Rc<VecModel<crate::ui::KeyLine>>,
    attachments: Rc<VecModel<Attachment>>,
    shown: RefCell<Shown>,
    cache: RefCell<BodyCache>,
    /// The audio thread, started with the first play.
    player: RefCell<Option<Player>>,
    /// Asks the audio thread where it is while something plays or waits.
    audio_timer: Timer,
    /// The recording thread, started with the first note, and the timer that asks it.
    recorder: RefCell<Option<Recorder>>,
    record_timer: Timer,
    /// Window changes that could not be applied at once (the app was busy).
    pending: RefCell<Vec<Change>>,
    /// Drag and drop events that could not be applied at once.
    drags: RefCell<Vec<Drag>>,
    /// Where copied text goes. The system's, opened on first use and kept open.
    clipboard: RefCell<Box<dyn Clipboard>>,
    /// The worker that reads and scales pictures, started on first use.
    decoder: RefCell<Option<mpsc::Sender<DecodeJob>>>,
    /// The worker that looks at chosen files, started on first use. One, so the cards keep the
    /// order the files were chosen in.
    inspector: RefCell<Option<mpsc::Sender<InspectJob>>>,
    /// The file dialog is open: another + or Ctrl+O waits for it.
    picking: Cell<bool>,
    /// "Restart now" was pressed: the window closes and `run` says so.
    restart: Cell<bool>,
    away_seen: Cell<bool>,
    /// The system's animation switch as last read: at start and whenever the window gains focus
    /// (nothing tells a window when it changes).
    system_motion: Cell<Option<bool>>,
    deadline: Timer,
    tick: Timer,
    away_timer: Timer,
}

impl Shell {
    pub fn new(
        window: &MainWindow,
        mut app: GuiApp,
        commands: HashMap<Network, CommandTx>,
    ) -> Rc<Shell> {
        // Searches read the store on a worker thread, so typing never waits on the disk.
        app.use_find_worker();
        let shell = Rc::new_cyclic(|me| Shell {
            me: me.clone(),
            window: window.as_weak(),
            app: RefCell::new(app),
            commands,
            tabs: Rc::new(VecModel::default()),
            chats: Rc::new(VecModel::default()),
            messages: Rc::new(VecModel::default()),
            switch: Rc::new(VecModel::default()),
            picker_recent: Rc::new(VecModel::default()),
            picker_rest: Rc::new(VecModel::default()),
            picker_stickers: Rc::new(VecModel::default()),
            menu: Rc::new(VecModel::default()),
            popup: Rc::new(VecModel::default()),
            members: Rc::new(VecModel::default()),
            media_rows: Rc::new(VecModel::default()),
            doc_rows: Rc::new(VecModel::default()),
            link_rows: Rc::new(VecModel::default()),
            find: Rc::new(VecModel::default()),
            prefs: Rc::new(VecModel::default()),
            relay_lines: Rc::new(VecModel::default()),
            about: Rc::new(VecModel::default()),
            key_lines: Rc::new(VecModel::default()),
            attachments: Rc::new(VecModel::default()),
            shown: RefCell::new(Shown::default()),
            cache: RefCell::new(BodyCache::default()),
            player: RefCell::new(None),
            audio_timer: Timer::default(),
            recorder: RefCell::new(None),
            record_timer: Timer::default(),
            pending: RefCell::new(Vec::new()),
            drags: RefCell::new(Vec::new()),
            clipboard: RefCell::new(Box::new(clip::System::default())),
            decoder: RefCell::new(None),
            inspector: RefCell::new(None),
            picking: Cell::new(false),
            restart: Cell::new(false),
            away_seen: Cell::new(false),
            system_motion: Cell::new(motion::system_animations()),
            deadline: Timer::default(),
            tick: Timer::default(),
            away_timer: Timer::default(),
        });
        window.set_nets(ModelRc::from(shell.tabs.clone()));
        window.set_chats(ModelRc::from(shell.chats.clone()));
        window.set_messages(ModelRc::from(shell.messages.clone()));
        window.set_switch_rows(ModelRc::from(shell.switch.clone()));
        window.set_picker_recent(ModelRc::from(shell.picker_recent.clone()));
        window.set_picker_rest(ModelRc::from(shell.picker_rest.clone()));
        window.set_picker_stickers(ModelRc::from(shell.picker_stickers.clone()));
        window.set_menu_rows(ModelRc::from(shell.menu.clone()));
        window.set_popup_rows(ModelRc::from(shell.popup.clone()));
        window.set_members(ModelRc::from(shell.members.clone()));
        window.set_media_rows(ModelRc::from(shell.media_rows.clone()));
        window.set_doc_rows(ModelRc::from(shell.doc_rows.clone()));
        window.set_link_rows(ModelRc::from(shell.link_rows.clone()));
        window.set_find_rows(ModelRc::from(shell.find.clone()));
        window.set_pref_rows(ModelRc::from(shell.prefs.clone()));
        window.set_relay_lines(ModelRc::from(shell.relay_lines.clone()));
        window.set_about(ModelRc::from(shell.about.clone()));
        window.set_key_lines(ModelRc::from(shell.key_lines.clone()));
        window.set_attachments(ModelRc::from(shell.attachments.clone()));
        shell
    }

    /// Wires the window's callbacks and the window events, starts the timers and the pump, and
    /// shows the first state.
    pub fn start(self: &Rc<Shell>, window: &MainWindow, events: EventRx) {
        SHELL.with(|s| *s.borrow_mut() = Some(self.clone()));
        self.wire(window);
        let weak = self.me.clone();
        self.tick
            .start(TimerMode::Repeated, Duration::from_secs(1), move || {
                if let Some(s) = weak.upgrade() {
                    s.on_tick();
                }
            });
        let weak = self.me.clone();
        self.away_timer
            .start(TimerMode::Repeated, AWAY_POLL, move || {
                if let Some(s) = weak.upgrade() {
                    s.poll_away();
                }
            });
        spawn_pump(events);
        self.refresh();
        self.arm();
    }

    pub fn app(&self) -> std::cell::Ref<'_, GuiApp> {
        self.app.borrow()
    }

    // ---- entry points ----

    /// Runs `f` on the app, then sends its commands, shows any toasts and brings the window up
    /// to date.
    pub fn act(&self, f: impl FnOnce(&mut GuiApp) -> Out) {
        self.run(f);
    }

    fn run(&self, f: impl FnOnce(&mut GuiApp) -> Out) {
        let (out, job) = {
            // The app is only ever borrowed inside this method and `refresh`, neither of which
            // calls back into the window's callbacks: a failed borrow is a bug, and a dropped
            // action is better than a crash with no window to say so.
            let Ok(mut app) = self.app.try_borrow_mut() else {
                log::error("gui", "an action arrived while the app was busy: dropped");
                return;
            };
            app.tick(now_ms());
            let mut out = f(&mut app);
            // Pictures that load by themselves, and photos for the people on screen.
            out.extend(app.media_followups());
            // "Stopped recording" for a note that a tab or settings change cancelled.
            out.extend(app.take_rec_out());
            app.show_toasts();
            (out, app.take_find())
        };
        if let Some(job) = job {
            spawn_find(job);
        }
        let restart = self
            .app
            .try_borrow_mut()
            .is_ok_and(|mut app| app.take_restart());
        if restart {
            self.restart.set(true);
            let _ = slint::quit_event_loop();
        }
        self.send(out);
        self.drain_queues();
        self.refresh();
        self.arm();
    }

    /// Does what the app queued and cannot do itself: reads pictures and looks at chosen files
    /// on workers, hands files to their app on one, copies text, deletes clipboard pictures that
    /// are no longer needed. The answers go back to the app.
    fn drain_queues(&self) {
        let (decodes, inspects, opens, copy, trash, demo, paste_root, audio, dirs) = {
            let Ok(mut app) = self.app.try_borrow_mut() else {
                return;
            };
            (
                app.take_decodes(),
                app.take_inspects(),
                app.take_open_files(),
                app.take_copy(),
                app.take_trash(),
                app.is_demo(),
                app.paste_root(),
                app.take_audio(),
                app.take_open_dirs(),
            )
        };
        let imports = match self.app.try_borrow_mut() {
            Ok(mut app) => app.take_sticker_imports(),
            Err(_) => Vec::new(),
        };
        if !imports.is_empty() {
            spawn_sticker_imports(imports);
        }
        // The sticker folder opens in the file manager (the demo says it would).
        if !dirs.is_empty() {
            spawn_open_dirs(dirs, demo);
        }
        if !audio.is_empty() {
            let mut slot = self.player.borrow_mut();
            let player = slot.get_or_insert_with(|| Player::spawn(audio_factory(demo)));
            for cmd in audio {
                player.send(cmd);
            }
            drop(slot);
            self.watch_audio();
        }
        self.drain_record();
        let (relay_copy, relay_check) = match self.app.try_borrow_mut() {
            Ok(mut app) => (app.take_relay_copy(), app.take_relay_check()),
            Err(_) => (None, None),
        };
        if let Some(ops) = relay_check {
            // The checks ask the network: not on this thread.
            relay::run_check(ops, |checks| {
                let _ = slint::invoke_from_event_loop(move || {
                    SHELL.with(|s| {
                        if let Some(shell) = s.borrow().clone() {
                            shell.run(|app| {
                                app.relay_checked(checks);
                                Vec::new()
                            });
                        }
                    });
                });
            });
        }
        // The text of a setup step or a secret goes to the clipboard here and is dropped at the
        // end of this block: the app keeps it no longer than it takes to get here.
        if let Some((key, text)) = relay_copy {
            let result = self.clipboard.borrow_mut().set_text(&text);
            if let Ok(mut app) = self.app.try_borrow_mut() {
                app.relay_copy_done(key, result);
            }
        }
        if decodes.is_empty()
            && inspects.is_empty()
            && opens.is_empty()
            && copy.is_none()
            && trash.is_empty()
        {
            return;
        }
        let lost: Vec<DecodeJob> = decodes
            .into_iter()
            .filter_map(|job| self.decoder().send(job).err().map(|e| e.0))
            .collect();
        let unchecked: Vec<InspectJob> = inspects
            .into_iter()
            .filter_map(|job| self.inspector().send(job).err().map(|e| e.0))
            .collect();
        // The system's open can wait on a slow drive or a program that starts: not on this thread.
        if !opens.is_empty() {
            spawn_opens(opens, demo);
        }
        let copied = copy.map(|(n, text)| (n, self.clipboard.borrow_mut().set_text(&text)));
        if !trash.is_empty() {
            if let Ok(dir) = paste_dir(paste_root) {
                for p in &trash {
                    if !clip::remove_pasted(p, &dir) {
                        log::error("gui", "a pasted picture was not deleted");
                    }
                }
            }
        }
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return;
        };
        for job in lost {
            deliver_decoded(
                &mut app,
                job,
                Err("PREVIEW FAILED - the picture worker stopped".to_string()),
            );
        }
        for job in unchecked {
            let n = job.network;
            app.push_notice(n, "CANNOT CHECK FILES - the file worker stopped", true);
        }
        if let Some((n, result)) = copied {
            app.copy_done(n, result);
        }
    }

    /// Hands the recorder what the app queued. A note is made in the folder the clipboard
    /// pictures use, so the same cleanup removes it after the send.
    fn drain_record(&self) {
        let (cmds, demo, root) = {
            let Ok(mut app) = self.app.try_borrow_mut() else {
                return;
            };
            (app.take_record(), app.is_demo(), app.paste_root())
        };
        if cmds.is_empty() {
            return;
        }
        let mut slot = self.recorder.borrow_mut();
        let recorder = slot.get_or_insert_with(|| Recorder::spawn(input_factory(demo)));
        let mut failed = None;
        for cmd in cmds {
            match cmd {
                record::Cmd::Start { serial, path } => match paste_dir(root.clone()) {
                    Ok(dir) => recorder.send(record::Cmd::Start {
                        serial,
                        path: dir.join(path),
                    }),
                    Err(_) => failed = Some(serial),
                },
                other => recorder.send(other),
            }
        }
        drop(slot);
        if let Some(serial) = failed {
            let why = record::Snapshot {
                serial,
                state: record::State::Failed(record::Fail::Write),
                ms: 0,
            };
            // The chat was told "recording" with the start: it hears that the note stopped.
            let out = match self.app.try_borrow_mut() {
                Ok(mut app) => app.record_snapshot(&why),
                Err(_) => Vec::new(),
            };
            self.send(out);
        }
        self.watch_record();
    }

    /// While a note is made or finished the recorder is asked a few times a second; the timer
    /// stops itself when nothing is.
    fn watch_record(&self) {
        if self.record_timer.running() {
            return;
        }
        let weak = self.me.clone();
        self.record_timer
            .start(TimerMode::Repeated, RECORD_POLL, move || {
                if let Some(s) = weak.upgrade() {
                    s.poll_record();
                }
            });
    }

    fn poll_record(&self) {
        let snap = self.recorder.borrow().as_ref().map(Recorder::snapshot);
        if let Some(snap) = snap {
            self.run(|app| app.record_snapshot(&snap));
        }
        let idle = self.app.try_borrow().is_ok_and(|a| !a.record_waiting());
        if idle {
            self.record_timer.stop();
        }
    }

    /// While something plays or waits, the player is asked where it is a few times a second; the
    /// timer stops itself when nothing does.
    fn watch_audio(&self) {
        if self.audio_timer.running() {
            return;
        }
        let weak = self.me.clone();
        self.audio_timer
            .start(TimerMode::Repeated, AUDIO_POLL, move || {
                if let Some(s) = weak.upgrade() {
                    s.poll_audio();
                }
            });
    }

    fn poll_audio(&self) {
        // A snapshot from before the thread took the last order would undo what the window
        // already shows (a pause pressed a moment ago): wait for the next one.
        let snap = self.player.borrow().as_ref().and_then(Player::current);
        if let Some(snap) = snap {
            self.run(|app| app.audio_snapshot(&snap));
        }
        let idle = self.app.try_borrow().is_ok_and(|a| !a.audio_waiting());
        if idle {
            self.audio_timer.stop();
        }
    }

    /// The channel to the worker that looks at chosen files, which starts with the first one.
    fn inspector(&self) -> mpsc::Sender<InspectJob> {
        self.inspector
            .borrow_mut()
            .get_or_insert_with(|| {
                let (tx, rx) = mpsc::channel::<InspectJob>();
                std::thread::spawn(move || inspect_loop(rx));
                tx
            })
            .clone()
    }

    /// The channel to the worker that reads pictures, which starts with the first picture.
    fn decoder(&self) -> mpsc::Sender<DecodeJob> {
        self.decoder
            .borrow_mut()
            .get_or_insert_with(|| {
                let (tx, rx) = mpsc::channel::<DecodeJob>();
                std::thread::spawn(move || decode_loop(rx));
                tx
            })
            .clone()
    }

    /// The search worker answered: the app takes it, and sends the next text waiting.
    fn found(&self, id: u64, seq: u64, result: Result<find::Found, String>) {
        self.run(|app| {
            app.find_done(id, seq, result);
            Vec::new()
        });
    }

    /// The gap row of the conversation came into view: the next page of the gap is read. Not
    /// inside the row's own creation, which happens while the window is being drawn.
    fn load_gap(&self) {
        let weak = self.me.clone();
        Timer::single_shot(Duration::ZERO, move || {
            let Some(shell) = weak.upgrade() else { return };
            shell.run(|app| {
                let n = app.active();
                app.fill_gap(n);
                Vec::new()
            });
        });
    }

    /// A picture was read (or could not be): the app takes it.
    fn decoded(&self, job: DecodeJob, result: Result<Picture, String>) {
        self.run(|app| {
            deliver_decoded(app, job, result);
            Vec::new()
        });
    }

    /// Ctrl+V: a copied picture is taken off the clipboard here, then a worker saves it and the
    /// app hears where. Text on the clipboard is left to the message box, which pastes it itself
    /// once this returns. The clipboard is read on this thread only: see `clip::copied_picture`.
    fn paste_picture(&self) {
        let (n, chat) = {
            let app = self.app.borrow();
            let n = app.active();
            (n, app.ns(n).open.clone())
        };
        let Some(chat) = chat else {
            return;
        };
        // ponytail: a big picture is decoded on the window's thread (one short stall per paste);
        // a clipboard thread of its own that the box's paste also used would remove it.
        let picture = clip::copied_picture(&mut **self.clipboard.borrow_mut());
        let picture = match picture {
            Ok(Some(picture)) => picture,
            Ok(None) => return,
            Err(e) => {
                self.run(|app| {
                    app.clipboard_done(n, &chat, Err(e));
                    Vec::new()
                });
                return;
            }
        };
        let root = self.app.borrow().paste_root();
        std::thread::spawn(move || {
            let result = paste_dir(root)
                .and_then(|dir| clip::save_picture(picture, &dir, now_ms()))
                .map(Some);
            let _ = slint::invoke_from_event_loop(move || {
                SHELL.with(|s| {
                    if let Some(shell) = s.borrow().clone() {
                        shell.run(|app| {
                            app.clipboard_done(n, &chat, result);
                            Vec::new()
                        });
                    }
                });
            });
        });
    }

    /// The + button and Ctrl+O: the system's file dialog, opened from the event loop and not
    /// from inside the click, since it waits for the user.
    fn pick_files(&self) {
        // No file dialog here: the one-line path box opens instead.
        if !dialog::available() {
            if let Some(win) = self.window.upgrade() {
                win.set_path_open(true);
            }
            return;
        }
        // A second press before the timer ran, or while the dialog is open, would queue another.
        if self.picking.replace(true) {
            return;
        }
        let weak = self.me.clone();
        Timer::single_shot(Duration::ZERO, move || {
            let Some(shell) = weak.upgrade() else { return };
            let Some(win) = shell.window.upgrade() else {
                shell.picking.set(false);
                return;
            };
            let paths = dialog::pick_files(&win);
            shell.picking.set(false);
            if !paths.is_empty() {
                shell.run(|app| {
                    app.attach_paths(paths);
                    Vec::new()
                });
            }
        });
    }

    /// The picker's Add button: the system's file dialog, then each file copied into the sticker
    /// folder. Without a file dialog the folder is opened to copy into by hand.
    fn add_stickers(&self) {
        if !dialog::available() {
            self.run(|app| {
                app.stickers_open_folder();
                Vec::new()
            });
            return;
        }
        if self.picking.replace(true) {
            return;
        }
        let weak = self.me.clone();
        Timer::single_shot(Duration::ZERO, move || {
            let Some(shell) = weak.upgrade() else { return };
            let Some(win) = shell.window.upgrade() else {
                shell.picking.set(false);
                return;
            };
            let paths = dialog::pick_files(&win);
            shell.picking.set(false);
            if !paths.is_empty() {
                shell.run(|app| {
                    app.stickers_add(paths);
                    Vec::new()
                });
            }
        });
    }

    /// A file is dragged over the window, leaves it, or is dropped on it. Handled as a focus
    /// change is: the app learns it at once, inside the event, and the window is brought up to
    /// date on the next turn of the loop. A file arrives as its own event each.
    pub fn dragged(&self, drag: Drag) {
        match self.app.try_borrow_mut() {
            Ok(mut app) => apply_drag(&mut app, drag),
            Err(_) => self.drags.borrow_mut().push(drag),
        }
        let weak = self.me.clone();
        Timer::single_shot(Duration::ZERO, move || {
            let Some(shell) = weak.upgrade() else { return };
            let pending: Vec<Drag> = shell.drags.take();
            shell.run(|app| {
                for d in pending {
                    apply_drag(app, d);
                }
                Vec::new()
            });
        });
    }

    /// Swaps the clipboard the window copies to (a test's fake).
    #[cfg(test)]
    pub fn set_clipboard(&self, clipboard: Box<dyn Clipboard>) {
        *self.clipboard.borrow_mut() = clipboard;
    }

    fn send(&self, out: Out) {
        for (n, cmd) in out {
            let sent = self
                .commands
                .get(&n)
                .is_some_and(|tx| tx.send(cmd.clone()).is_ok());
            if !sent {
                if let Ok(mut app) = self.app.try_borrow_mut() {
                    app.command_undelivered(n, &cmd);
                }
            }
        }
    }

    pub fn handle_batch(&self, batch: Vec<Event>) {
        self.run(|app| {
            batch
                .into_iter()
                .flat_map(|ev| app.handle_event(ev))
                .collect()
        });
    }

    fn on_tick(&self) {
        let changed = self
            .app
            .try_borrow_mut()
            .is_ok_and(|mut app| app.tick(now_ms()));
        if changed {
            self.run(|_| Vec::new());
        }
    }

    fn on_deadline(&self) {
        self.run(|app| app.fire_timers());
    }

    /// Asks whether the Windows session is locked or disconnected (a lock sends the window no
    /// focus change) and tells the app when the answer changed. Only while the window has
    /// focus: with no focus nothing is read anyway.
    fn poll_away(&self) {
        let focused = self.app.try_borrow().is_ok_and(|a| a.focused());
        if !focused && !self.away_seen.get() {
            return;
        }
        let now = away::is_away();
        if now != self.away_seen.get() {
            self.away_seen.set(now);
            self.run(|app| {
                app.set_away(now);
                Vec::new()
            });
        }
    }

    /// A focus or size event of the window. The app learns it at once, inside the event, so
    /// nothing queued behind it can read with the old answer; the window is brought up to date
    /// on the next turn of the loop, not inside winit's event callback.
    fn window_changed(&self, change: Change) {
        let applied = self
            .app
            .try_borrow_mut()
            .map(|mut app| apply_change(&mut app, change))
            .is_ok();
        if !applied {
            self.pending.borrow_mut().push(change);
        }
        let weak = self.me.clone();
        Timer::single_shot(Duration::ZERO, move || {
            let Some(shell) = weak.upgrade() else { return };
            let pending: Vec<Change> = shell.pending.take();
            shell.run(|app| {
                for c in pending {
                    apply_change(app, c);
                }
                Vec::new()
            });
            if change == Change::Focus(true) {
                shell.poll_away();
                shell.system_motion.set(motion::system_animations());
            }
        });
    }

    #[cfg(test)]
    pub fn set_focus(&self, focused: bool) {
        self.run(|app| {
            app.set_focus(focused);
            Vec::new()
        });
    }

    pub fn pick_net(&self, key: &str) {
        if let Some(n) = Network::from_key(key) {
            self.run(|app| {
                app.set_active(n);
                Vec::new()
            });
        }
    }

    pub fn pick_chat(&self, id: &str) {
        self.run(|app| {
            let n = app.active();
            app.open_chat(n, id)
        });
    }

    pub fn sign_in(&self, n: Network) {
        self.run(|app| app.login(n));
    }

    fn wire(self: &Rc<Shell>, window: &MainWindow) {
        macro_rules! on {
            ($setter:ident, |$s:ident $(, $arg:ident)*| $body:expr) => {{
                let weak = self.me.clone();
                window.$setter(move |$($arg),*| {
                    if let Some($s) = weak.upgrade() {
                        $body
                    }
                });
            }};
        }
        // A callback that acts on the app for the active network and sends what comes back.
        macro_rules! act {
            ($setter:ident, |$app:ident, $n:ident $(, $arg:ident)*| $body:expr) => {
                on!($setter, |s $(, $arg)*| s.run(|$app| {
                    let $n = $app.active();
                    $body
                }))
            };
        }
        on!(on_net_picked, |s, key| s.pick_net(&key));
        on!(on_chat_picked, |s, id| s.pick_chat(&id));
        act!(on_send, |app, n, text| app.send(n, &text));
        act!(on_draft_edited, |app, n, text| app.draft_edited(n, &text));
        act!(on_older, |app, n| app.older(n));
        on!(on_sign_in, |s| {
            let n = s.app().active();
            s.sign_in(n);
        });
        on!(on_link, |s, url| s.run(|app| {
            app.ask_link(&url);
            Vec::new()
        }));

        act!(on_message_action, |app, n, id, word| {
            match MsgAction::from_word(&word) {
                Some(a) => app.message_action(n, &id, a),
                None => Vec::new(),
            }
        });
        act!(on_message_react, |app, n, id, emoji| app
            .react(n, &id, &emoji));
        act!(on_jump_to, |app, n, id| {
            app.jump_to_held(n, &id);
            Vec::new()
        });
        act!(on_file_clicked, |app, n, id, i| app.file_clicked(
            n,
            &id,
            usize::try_from(i).unwrap_or(usize::MAX)
        ));
        act!(on_audio_act, |app, n, id, i, what, value| app.audio_act(
            n,
            &id,
            usize::try_from(i).unwrap_or(usize::MAX),
            &what,
            value
        ));
        act!(on_record_start, |app, n| app.record_start(n));
        on!(on_record_send, |s| s.run(|app| app.record_send()));
        on!(on_record_cancel, |s| s.run(|app| app.record_cancel()));
        on!(on_now_toggle, |s| s.run(|app| app.audio_bar_toggle()));
        on!(on_now_stop, |s| s.run(|app| {
            app.audio_stop();
            Vec::new()
        }));
        on!(on_now_show, |s| s.run(|app| app.audio_show()));
        act!(on_file_browser, |app, n, id, i| {
            app.file_browser(n, &id, usize::try_from(i).unwrap_or(usize::MAX));
            Vec::new()
        });
        act!(on_message_menu_requested, |app, n, id, x, y| {
            app.message_menu_open(n, &id, x, y);
            Vec::new()
        });
        on!(on_attach_pick, |s| s.pick_files());
        on!(on_attach_path, |s, text| s.run(|app| {
            app.attach_typed_path(&text);
            Vec::new()
        }));
        on!(on_attach_remove, |s, i| s.run(|app| {
            app.remove_card(usize::try_from(i).unwrap_or(usize::MAX));
            Vec::new()
        }));
        on!(on_paste_requested, |s| s.paste_picture());
        {
            let weak = self.me.clone();
            window.on_mention_backspace(move || {
                let Some(s) = weak.upgrade() else {
                    return false;
                };
                let took = Cell::new(false);
                s.run(|app| {
                    took.set(app.mention_backspace());
                    Vec::new()
                });
                took.get()
            });
        }
        act!(on_select_up, |app, n| {
            app.select_newest(n);
            Vec::new()
        });
        {
            // A key where the keymap is read. Taken (true) only when the app did something; a
            // key it leaves (every letter typed in the message box) costs no refresh.
            let weak = self.me.clone();
            window.on_key(move |ctx, text, ctrl, alt, shift| {
                let Some(s) = weak.upgrade() else {
                    return false;
                };
                let (Some(ctx), Some(chord)) = (
                    crate::app::context(&ctx),
                    crate::app::chord(&text, ctrl, alt, shift),
                ) else {
                    return false;
                };
                // The clock first: a chat shown by a key times its read from now.
                let Ok(out) = s.app.try_borrow_mut().map(|mut app| {
                    app.tick(now_ms());
                    app.key(ctx, chord)
                }) else {
                    log::error("gui", "a key arrived while the app was busy: dropped");
                    return false;
                };
                let Some(out) = out else {
                    return false;
                };
                s.run(|_| out);
                true
            });
        }
        {
            // A key no pane took: the zoom keys work in every pane, the settings and sign-in too.
            let weak = self.me.clone();
            window.on_window_key(move |text, ctrl, alt, shift| {
                let Some(s) = weak.upgrade() else {
                    return false;
                };
                let Some(chord) = crate::app::chord(&text, ctrl, alt, shift) else {
                    return false;
                };
                let Ok(out) = s.app.try_borrow_mut().map(|mut app| app.window_key(chord)) else {
                    return false;
                };
                let Some(out) = out else {
                    return false;
                };
                s.run(|_| out);
                true
            });
        }
        on!(on_keys_left, |s| s.run(|app| {
            app.keys_left();
            Vec::new()
        }));
        act!(on_cancel_target, |app, n| {
            app.cancel_target(n);
            Vec::new()
        });
        on!(on_gap, |s| s.load_gap());
        act!(on_draft_cursor_moved, |app, n, at| app
            .draft_cursor(n, usize::try_from(at).unwrap_or(0)));
        act!(on_panel_toggle, |app, n| app.panel_toggle(n));
        act!(on_panel_tab_picked, |app, n, key| app
            .panel_tab_picked(n, &key));
        on!(on_panel_more, |s, key| s.run(|app| {
            app.panel_more(&key);
            Vec::new()
        }));
        act!(on_panel_pick, |app, n, tab, i| app.panel_pick(
            n,
            &tab,
            usize::try_from(i).unwrap_or(usize::MAX)
        ));
        act!(on_panel_show, |app, n, tab, i| {
            app.panel_show(n, &tab, usize::try_from(i).unwrap_or(usize::MAX));
            Vec::new()
        });
        on!(on_panel_resized, |s, px| s.run(|app| {
            app.set_side_panel_width(px.round().clamp(0.0, 1000.0) as u16);
            Vec::new()
        }));
        act!(on_emoji_compose, |app, n| {
            app.compose_emoji(n);
            Vec::new()
        });
        on!(on_popup_move, |s, d| s.run(|app| {
            app.popup_step(d as isize);
            Vec::new()
        }));
        on!(on_popup_accept, |s| s.run(|app| app.popup_accept()));
        on!(on_popup_pick, |s, i| s.run(|app| {
            app.popup_pick(usize::try_from(i).unwrap_or(usize::MAX))
        }));
        on!(on_popup_close, |s| s.run(|app| {
            app.popup_close();
            Vec::new()
        }));

        on!(on_find_opened, |s| s.run(|app| {
            app.find_open();
            Vec::new()
        }));
        on!(on_find_query, |s, t| s.run(|app| {
            app.find_query(&t);
            Vec::new()
        }));
        on!(on_find_move, |s, d| s.run(|app| {
            app.find_step(d as isize);
            Vec::new()
        }));
        on!(on_find_scope, |s, c| s.run(|app| {
            app.find_scope(c);
            Vec::new()
        }));
        on!(on_find_accept, |s| s.run(|app| app.find_accept()));
        on!(on_find_pick, |s, i| s.run(|app| {
            app.find_pick(usize::try_from(i).unwrap_or(usize::MAX))
        }));
        on!(on_find_close, |s| s.run(|app| {
            app.find_close();
            Vec::new()
        }));

        on!(on_settings_toggle, |s| s.run(|app| {
            let open = app.settings_open();
            app.set_settings_open(!open);
            Vec::new()
        }));
        on!(on_settings_page_picked, |s, title| s.run(|app| {
            if let Some(p) = Page::from_title(&title) {
                app.set_page(p);
            }
            Vec::new()
        }));
        on!(on_pref_changed, |s, id, v| s
            .run(|app| app.set_pref(&id, &v)));
        window.on_list_snap(|wanted| f32::from(prefs::chat_list_width_for(wanted)));
        on!(on_list_resized, |s, px| s.run(|app| {
            app.set_chat_list_width(px.round().clamp(0.0, 1000.0) as u16)
        }));
        on!(on_teams_edited, |s, i, t| s.run(|app| {
            app.teams_edited(usize::try_from(i).unwrap_or(usize::MAX), &t);
            Vec::new()
        }));
        on!(on_teams_save, |s| s.run(|app| app.teams_save()));
        on!(on_relay_copy, |s, key| s.run(|app| {
            app.relay_copy(&key);
            Vec::new()
        }));
        on!(on_relay_make, |s| s.run(|app| {
            app.relay_make();
            Vec::new()
        }));
        on!(on_relay_rotate, |s| s.run(|app| {
            app.relay_rotate_ask();
            Vec::new()
        }));
        on!(on_relay_check, |s| s.run(|app| {
            app.relay_check();
            Vec::new()
        }));
        on!(on_relay_restart, |s| s.run(|app| {
            app.relay_restart();
            Vec::new()
        }));
        on!(on_relay_done, |s| s.run(|app| {
            app.relay_done();
            Vec::new()
        }));

        on!(on_switcher_toggle, |s| s.run(|app| {
            if app.switcher_open() {
                app.switcher_close();
            } else {
                app.switcher_show();
            }
            Vec::new()
        }));
        on!(on_switcher_query, |s, t| s.run(|app| {
            app.switcher_query(&t);
            Vec::new()
        }));
        on!(on_switcher_move, |s, d| s.run(|app| {
            app.switcher_step(d as isize);
            Vec::new()
        }));
        on!(on_switcher_accept, |s| s.run(|app| app.switcher_accept()));
        on!(on_switcher_pick, |s, i| s.run(|app| {
            app.switcher_pick(usize::try_from(i).unwrap_or(usize::MAX))
        }));
        on!(on_switcher_close, |s| s.run(|app| {
            app.switcher_close();
            Vec::new()
        }));

        on!(on_picker_query, |s, t| s.run(|app| {
            app.picker_query(&t);
            Vec::new()
        }));
        on!(on_picker_step, |s, dx, dy| s.run(|app| {
            app.picker_step(dx as isize, dy as isize);
            Vec::new()
        }));
        on!(on_picker_accept, |s| s.run(|app| app.picker_accept()));
        on!(on_picker_pick, |s, i| s.run(|app| {
            app.picker_pick(usize::try_from(i).unwrap_or(usize::MAX))
        }));
        on!(on_picker_tab_set, |s, k| s.run(|app| {
            app.picker_set_tab(if k.as_str() == "stickers" {
                PickerTab::Stickers
            } else {
                PickerTab::Emoji
            });
            Vec::new()
        }));
        on!(on_picker_add, |s| s.add_stickers());
        on!(on_picker_folder, |s| s.run(|app| {
            app.stickers_open_folder();
            Vec::new()
        }));
        on!(on_picker_close, |s| s.run(|app| {
            app.picker_close();
            Vec::new()
        }));

        act!(on_menu_requested, |app, n, id, x, y| {
            app.menu_open(n, &id, x, y);
            Vec::new()
        });
        on!(on_filter_picked, |s, key| s.run(|app| {
            if let Some(f) = view::ListFilter::from_key(&key) {
                app.set_list_filter(f);
            }
            Vec::new()
        }));
        on!(on_section_toggled, |s, key| s.run(|app| {
            app.section_toggled(&key);
            Vec::new()
        }));
        on!(on_list_menu_requested, |s, x, y| s.run(|app| {
            if app.unread_chats() > 0 {
                app.list_menu_open(x, y);
            }
            Vec::new()
        }));
        on!(on_menu_picked, |s, word| s.run(|app| app.menu_pick(&word)));
        on!(on_menu_closed, |s| s.run(|app| {
            app.menu_close();
            Vec::new()
        }));

        on!(on_prompt_accepted, |s| s.run(|app| app.prompt_yes()));
        on!(on_prompt_rejected, |s| s.run(|app| app.prompt_no()));

        // Focus and minimising decide whether a chat counts as seen. Until winit says the
        // window has focus it has none, so a read is never sent on a guess.
        let weak = self.me.clone();
        window.window().on_winit_window_event(move |_, ev| {
            if let Some(shell) = weak.upgrade() {
                if let Some(change) = winstate::change_of(ev) {
                    shell.window_changed(change);
                }
                if let Some(drag) = winstate::drag_of(ev) {
                    shell.dragged(drag);
                }
            }
            EventResult::Propagate
        });
    }

    // ---- the window ----

    /// Sets the one timer to the earliest of the app's deadlines (or stops it).
    fn arm(&self) {
        let app = self.app.borrow();
        let next = [
            app.next_deadline(),
            app.notice_deadline(),
            app.relay_deadline(),
        ]
        .into_iter()
        .flatten()
        .min();
        match next {
            Some(at) => {
                let wait = u64::try_from((at - now_ms()).max(1)).unwrap_or(1);
                let weak = self.me.clone();
                self.deadline.start(
                    TimerMode::SingleShot,
                    Duration::from_millis(wait),
                    move || {
                        if let Some(s) = weak.upgrade() {
                            s.on_deadline();
                        }
                    },
                );
            }
            None => self.deadline.stop(),
        }
    }

    /// Gives the window the theme, corner radius, message layout and colours of the settings, and tells the app which
    /// colours are on now (the system's, when the setting follows it).
    fn sync_look(&self, win: &MainWindow) {
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return;
        };
        let motion = motion::enabled(app.settings().gui.motion, self.system_motion.get());
        let bubbles = app.settings().gui.message_layout == MessageLayout::Bubbles;
        let look = (
            app.gui_theme(),
            app.settings().gui.radius,
            motion,
            bubbles,
            app.settings().gui.zoom,
        );
        let mut shown = self.shown.borrow_mut();
        if shown.look != Some(look) {
            shown.look = Some(look);
            let theme = win.global::<Theme>();
            theme.set_mode(
                match look.0 {
                    GuiTheme::System => "system",
                    GuiTheme::Dark => "dark",
                    GuiTheme::Light => "light",
                }
                .into(),
            );
            theme.set_radius(f32::from(look.1));
            theme.set_motion_on(look.2);
            theme.set_bubbles(look.3);
            let zoom = f32::from(look.4) / 100.0;
            theme.set_zoom(zoom);
            // A screen that cannot be told: never ask for more than the 100% minimum.
            let (w, h) = room::screen_of(win.window()).map_or(room::MIN_SIZE, |screen| {
                room::limit(screen, win.window().scale_factor(), zoom)
            });
            win.set_room_width(w);
            win.set_room_height(h);
        }
        let g = &app.settings().gui;
        let key = (
            g.accent.clone(),
            g.bubble_own.clone(),
            g.bubble_other.clone(),
            g.chat_background.clone(),
            g.chat_pattern,
        );
        if shown.colours.as_ref() != Some(&key) {
            shown.colours = Some(key);
            win.set_colour_note(apply_colours(&win.global::<Theme>(), g).into());
        }
        let columns = (
            app.settings().gui.networks == NetworkColumn::Thin,
            app.settings().gui.chat_list_width,
        );
        if shown.columns != Some(columns) {
            shown.columns = Some(columns);
            win.set_rail_thin(columns.0);
            win.set_list_width(f32::from(columns.1));
        }
        let arrangement = (
            app.settings().gui.density == GuiDensity::Compact,
            app.settings().gui.top_bar,
        );
        if shown.arrangement != Some(arrangement) {
            shown.arrangement = Some(arrangement);
            win.global::<Theme>().set_compact(arrangement.0);
            win.set_top_bar(arrangement.1);
        }
        let panel_width = app.settings().gui.side_panel_width;
        if shown.panel_width != Some(panel_width) {
            shown.panel_width = Some(panel_width);
            win.set_panel_width(f32::from(panel_width));
        }
        app.set_dark(win.global::<Theme>().get_dark());
    }

    /// Brings every property and model of the window up to date with the app.
    pub fn refresh(&self) {
        let Some(win) = self.window.upgrade() else {
            return;
        };
        self.sync_look(&win);
        let app = self.app.borrow();
        let mut shown = self.shown.borrow_mut();
        let (clock, fmt) = (app.clock(), app.fmt());
        let active = app.active();
        let ns = app.ns(active);

        let tabs: Vec<TabView> = Network::ALL
            .iter()
            .map(|n| view::tab(&app.ns(*n).data, app.ns(*n).reconnecting()))
            .collect();
        let current = tabs.iter().find(|t| t.key == active.key()).cloned();
        let teams_tab = tabs.iter().find(|t| t.key == Network::Teams.key()).cloned();
        bind::sync(&self.tabs, &mut shown.tabs, tabs, bind::net_tab);
        if let Some(t) = current {
            win.set_net(bind::net_tab(&t));
        }
        win.set_active(active.key().into());
        win.set_screen(app.screen().into());
        win.set_banner(view::banner(&ns.data.status, ns.reconnecting()).into());
        let bar = app.audio_bar();
        win.set_now_on(bar.is_some());
        win.set_now_who(bar.as_ref().map_or("", |b| b.who.as_str()).into());
        win.set_now_clock(bar.as_ref().map_or("", |b| b.clock.as_str()).into());
        win.set_now_playing(bar.as_ref().is_some_and(|b| b.playing));
        let rec = app.recording_view();
        win.set_mic_offer(app.mic_offer(active));
        win.set_recording(rec.is_some());
        win.set_rec_clock(rec.as_ref().map_or("", |r| r.clock.as_str()).into());

        let media = &ns.media;
        bind::sync(
            &self.chats,
            &mut shown.chats,
            view::chat_items_in(
                &ns.data,
                &clock,
                fmt,
                app.show_hidden(),
                view::ListQuery {
                    filter: app.list_filter(),
                    open: ns.open.as_deref(),
                    sections: app.sections().as_ref(),
                },
                media,
            ),
            |c| bind::chat_row(c, media),
        );
        win.set_list_filter(app.list_filter().key().into());
        win.set_list_unread(i32::try_from(app.unread_chats()).unwrap_or(i32::MAX));
        win.set_list_empty(app.list_empty_text().into());
        let open = ns.open.clone().unwrap_or_default();
        win.set_current(open.as_str().into());
        let row = match app.list_cursor_key() {
            Some(key) => shown.chats.iter().position(|c| c.section_key == key),
            None => shown
                .chats
                .iter()
                .position(|c| c.section.is_empty() && c.id == open),
        };
        win.set_current_row(row.and_then(|r| i32::try_from(r).ok()).unwrap_or(-1));
        let title = ns
            .data
            .chats
            .iter()
            .find(|c| c.id == open)
            .map(|c| c.title.as_str());
        win.set_chat_title(title.unwrap_or_default().into());
        win.set_chat_subtitle(view::subtitle(&ns.data, &open).into());
        win.set_typing(view::typing_line(&ns.data, &open).into());

        // Another chat is another list: it is shown from its bottom, with nothing carried over.
        let key = ns.open.clone().map(|id| (active, id));
        let oldest = ns
            .open
            .as_ref()
            .and_then(|id| ns.data.messages.get(id))
            .and_then(|list| list.first())
            .map(|m| m.id.clone());
        if shown.messages_of != key {
            shown.messages_of = key.clone();
            shown.oldest = None;
            shown.messages.clear();
            shown.msg_sig = None;
            self.cache.borrow_mut().clear();
            self.messages.set_vec(Vec::new());
        } else if shown.oldest.is_some() && shown.oldest != oldest {
            win.set_anchoring(true);
        }
        shown.oldest = oldest;
        // The rows are built again only when this chat's messages (or how they read) changed:
        // a refresh also runs for every key press and every scroll step at the top.
        let sig = MsgSig {
            chat: key,
            rev: ns.msgs_rev,
            fmt,
            day: clock.day(clock.now_ms),
        };
        if shown.msg_sig.as_ref() != Some(&sig) {
            shown.msg_sig = Some(sig);
            let look = Look {
                clock: &clock,
                fmt,
                media,
                inline: app.settings().media.inline_images,
                max_bytes: app.settings().media.max_file_mb.saturating_mul(1024 * 1024),
            };
            let mut items = ns
                .open
                .as_deref()
                .map(|id| {
                    view::message_items(
                        &ns.data,
                        id,
                        ns.new_before(),
                        app.selected(active),
                        &mut self.cache.borrow_mut(),
                        &look,
                    )
                })
                .unwrap_or_default();
            if !items.is_empty() {
                items.push(MsgItem {
                    kind: Kind::Pad,
                    ..MsgItem::default()
                });
            }
            if let Some(id) = ns.fresh.as_deref() {
                for m in items
                    .iter_mut()
                    .filter(|m| m.kind == Kind::Msg && m.id == id)
                {
                    m.fresh = true;
                }
            }
            bind::sync(&self.messages, &mut shown.messages, items, |m| {
                bind::msg_row(m, media)
            });
        }
        bind::sync(
            &self.attachments,
            &mut shown.cards,
            app.cards_view(),
            bind::attachment,
        );
        win.set_chat_group(ns.open_is_group());
        win.set_dropping(app.dropping());
        win.set_drop_block(app.drop_text().into());
        // The selected message's row, so a jump can find it before it is drawn.
        let row = app.selected(active).and_then(|id| {
            shown
                .messages
                .iter()
                .position(|m| m.kind == Kind::Msg && m.id == id)
        });
        win.set_select_row(row.and_then(|r| i32::try_from(r).ok()).unwrap_or(-1));
        win.set_select_rows(i32::try_from(shown.messages.len()).unwrap_or(0));
        win.set_selected(app.selected(active).unwrap_or_default().into());
        win.set_select_dir(app.select_dir(active));
        win.set_jump_token(app.jump_token(active));
        let (kind, name) = app.target_bar(active);
        win.set_target(kind.into());
        win.set_target_name(name.as_str().into());

        if shown.draft_epoch != app.draft_epoch {
            shown.draft_epoch = app.draft_epoch;
            win.set_draft(ns.draft().into());
        }
        if shown.cursor_epoch != app.cursor_epoch {
            shown.cursor_epoch = app.cursor_epoch;
            win.set_draft_cursor(i32::try_from(app.box_cursor()).unwrap_or(0));
            win.set_cursor_token(win.get_cursor_token().wrapping_add(1));
        }
        if shown.pin_epoch != app.pin_epoch {
            shown.pin_epoch = app.pin_epoch;
            win.set_pin_token(win.get_pin_token().wrapping_add(1));
        }
        win.set_list_keys(app.list_keys());
        if shown.focus_epoch != app.focus_epoch {
            shown.focus_epoch = app.focus_epoch;
            win.set_focus_token(win.get_focus_token().wrapping_add(1));
        }

        let (mode, reason) = match &ns.data.status {
            Status::Qr { code } => {
                if shown.qr_code != *code {
                    shown.qr_code.clone_from(code);
                    shown.qr = qr::image(code);
                }
                win.set_qr(shown.qr.clone());
                ("qr", String::new())
            }
            Status::LoggingIn => ("waiting", String::new()),
            Status::NeedsLogin { reason } => ("signin", reason.clone().unwrap_or_default()),
            _ => ("signin", String::new()),
        };
        win.set_signin_mode(mode.into());
        win.set_signin_reason(reason.into());

        match app.notice() {
            Some(n) => {
                let text = if n.network == active {
                    n.text.clone()
                } else {
                    format!("{}: {}", n.network.label(), n.text)
                };
                win.set_notice(text.into());
                win.set_notice_error(n.is_error);
                win.set_notice_visible(true);
            }
            None => win.set_notice_visible(false),
        }

        // Settings.
        win.set_settings_open(app.settings_open());
        if app.settings_open() {
            win.set_settings_page(app.page().title().into());
            let rows: Vec<PrefItem> = app
                .page_rows()
                .into_iter()
                .map(|row| PrefItem {
                    error: app.pref_error(row.id).to_string(),
                    row,
                })
                .collect();
            bind::sync(&self.prefs, &mut shown.prefs, rows, bind::pref_row);
            win.set_teams(bind::teams_form(&app.teams_view()));
            let relay = app.relay_view();
            win.set_relay(bind::relay_info(&relay));
            bind::sync(
                &self.relay_lines,
                &mut shown.relay_lines,
                relay.lines,
                bind::relay_line,
            );
            if let Some(t) = &teams_tab {
                win.set_teams_status(view::account_word(t.status).into());
                win.set_teams_tone(t.tone.word().into());
            }
            let about = app.about_lines();
            if shown.about != about {
                self.about
                    .set_vec(about.iter().map(bind::about_line).collect::<Vec<_>>());
                shown.about = about;
            }
            bind::sync(
                &self.key_lines,
                &mut shown.key_lines,
                app.key_lines(),
                bind::key_line,
            );
        }

        // The switcher, the emoji picker, the chat menu and the question.
        win.set_switcher_open(app.switcher_open());
        if app.switcher_open() {
            bind::sync(&self.switch, &mut shown.switch, app.switcher_rows(), |r| {
                bind::switch_row(r, r.net.map(|n| &app.ns(n).media))
            });
        }
        match app.picker_view() {
            Some(p) => {
                bind::sync(
                    &self.picker_recent,
                    &mut shown.picker_recent,
                    p.recent,
                    bind::emoji_row,
                );
                bind::sync(
                    &self.picker_rest,
                    &mut shown.picker_rest,
                    p.rest,
                    bind::emoji_row,
                );
                bind::sync(
                    &self.picker_stickers,
                    &mut shown.picker_stickers,
                    p.stickers,
                    |c| bind::sticker_row(c, app.library()),
                );
                win.set_picker_heading(p.heading.into());
                win.set_picker_name(p.name.as_str().into());
                win.set_picker_tab(p.tab.into());
                win.set_picker_tabs(p.tabs);
                win.set_picker_hint(p.hint.into());
                win.set_picker_empty(p.empty.as_str().into());
                win.set_picker_open(true);
            }
            None => win.set_picker_open(false),
        }
        match app.popup_view() {
            Some(p) => {
                bind::sync(&self.popup, &mut shown.popup, p.rows, |l| {
                    bind::popup_row(l, app.library())
                });
                win.set_popup_title(p.title.into());
                win.set_popup_open(true);
            }
            None => win.set_popup_open(false),
        }
        match app.members_view(active) {
            Some(v) => bind::sync(&self.members, &mut shown.members, v.rows, |m| {
                bind::member_row(m, media)
            }),
            None => bind::sync(&self.members, &mut shown.members, Vec::new(), |m| {
                bind::member_row(m, media)
            }),
        }
        match app.panel_view(active) {
            Some(v) => {
                let chat = app.open_chat_id(active).unwrap_or_default();
                bind::sync(&self.media_rows, &mut shown.media_rows, v.media_rows, |l| {
                    bind::media_row(l, &chat, media)
                });
                bind::sync(
                    &self.doc_rows,
                    &mut shown.doc_rows,
                    v.doc_rows,
                    bind::doc_row,
                );
                bind::sync(
                    &self.link_rows,
                    &mut shown.link_rows,
                    v.link_rows,
                    bind::link_row,
                );
                win.set_panel_tab(v.tab.into());
                win.set_panel_state(v.state.into());
                win.set_panel_note(v.note.as_str().into());
                win.set_panel_summary(v.summary.as_str().into());
                win.set_panel_open(true);
            }
            None => win.set_panel_open(false),
        }
        match app.find_view() {
            Some(v) => {
                bind::sync(&self.find, &mut shown.find, v.rows, bind::find_row);
                win.set_find_state(v.state.into());
                win.set_find_note(v.note.as_str().into());
                win.set_find_chat_title(v.chat_title.as_str().into());
                win.set_find_in_chat(v.in_chat);
                win.set_find_placeholder(v.placeholder.as_str().into());
                win.set_find_open(true);
            }
            None => win.set_find_open(false),
        }
        match app.menu_view() {
            Some((x, y, rows)) => {
                bind::sync(&self.menu, &mut shown.menu, rows, bind::menu_row);
                win.set_menu_x(x);
                win.set_menu_y(y);
                win.set_menu_label(app.menu_label().into());
                win.set_menu_note(app.menu_note().into());
                win.set_menu_open(true);
            }
            None => win.set_menu_open(false),
        }
        match app.prompt_view() {
            Some(p) => {
                win.set_prompt_title(p.title.as_str().into());
                win.set_prompt_body(p.body.as_str().into());
                win.set_prompt_yes(p.yes.into());
                win.set_prompt_open(true);
            }
            None => win.set_prompt_open(false),
        }
    }
}

/// Runs one search query on a thread of its own and hands the answer to the window thread. A
/// bug in the search is an answer too, not silence.
fn spawn_find(job: find::Job) {
    std::thread::spawn(move || {
        let (id, seq) = (job.id, job.seq);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run()))
            .unwrap_or_else(|_| {
                log::error("gui", "the search worker panicked");
                Err("The search stopped: type again to retry.".to_string())
            });
        let _ = slint::invoke_from_event_loop(move || {
            SHELL.with(|s| {
                if let Some(shell) = s.borrow().clone() {
                    shell.found(id, seq, result);
                }
            });
        });
    });
}

/// Where a pasted picture is saved: the demo's own folder when it has one, else the data
/// folder's `tmp`.
fn paste_dir(root: Option<std::path::PathBuf>) -> Result<std::path::PathBuf, String> {
    match root {
        Some(dir) => {
            std::fs::create_dir_all(&dir)
                .map_err(|e| format!("cannot create temp folder {}: {e}", dir.display()))?;
            Ok(dir)
        }
        None => chatcli_core::media::temp_dir(),
    }
}

/// Hands files to their app one at a time on a thread of its own and tells the window how each
/// went. The demo has no real files: it only says so.
fn spawn_opens(jobs: Vec<OpenJob>, demo: bool) {
    std::thread::spawn(move || {
        for job in jobs {
            let result = if demo {
                Ok(())
            } else {
                let late_job = job.clone();
                chatcli_core::open::open_file(&job.path, move |notice| {
                    let _ = slint::invoke_from_event_loop(move || {
                        SHELL.with(|s| {
                            if let Some(shell) = s.borrow().clone() {
                                shell.run(|app| {
                                    app.open_failed_late(&late_job, &notice);
                                    Vec::new()
                                });
                            }
                        });
                    });
                })
            };
            let _ = slint::invoke_from_event_loop(move || {
                SHELL.with(|s| {
                    if let Some(shell) = s.borrow().clone() {
                        shell.run(|app| {
                            app.open_done(&job, result);
                            if demo {
                                app.push_notice(
                                    job.network,
                                    "Demo: a real run opens that file in its app.",
                                    false,
                                );
                            }
                            Vec::new()
                        });
                    }
                });
            });
        }
    });
}

/// Copies chosen pictures into the sticker folder on a thread of its own (the files can be on a
/// slow drive, and the folder is read again afterwards) and hands the result to the window thread.
fn spawn_sticker_imports(jobs: Vec<crate::app::ImportJob>) {
    std::thread::spawn(move || {
        for job in jobs {
            let got = std::panic::catch_unwind(|| crate::stickers::import(&job.dir, &job.paths))
                .unwrap_or_else(|_| {
                    log::error("gui", "the sticker import panicked");
                    crate::stickers::Imported {
                        added: Vec::new(),
                        refused: vec!["STICKER FAILED - the import stopped".to_string()],
                        scan: Err(String::new()),
                    }
                });
            let _ = slint::invoke_from_event_loop(move || {
                SHELL.with(|s| {
                    if let Some(shell) = s.borrow().clone() {
                        shell.run(|app| {
                            app.stickers_imported(&job, got);
                            Vec::new()
                        });
                    }
                });
            });
        }
    });
}

/// Opens folders in the system's file manager, off the window thread.
fn spawn_open_dirs(dirs: Vec<std::path::PathBuf>, demo: bool) {
    std::thread::spawn(move || {
        for dir in dirs {
            let result = if demo {
                Ok(())
            } else {
                chatcli_core::open::open_folder(&dir)
            };
            let _ = slint::invoke_from_event_loop(move || {
                SHELL.with(|s| {
                    if let Some(shell) = s.borrow().clone() {
                        shell.run(|app| {
                            let n = app.active();
                            match result {
                                Err(e) => app.push_notice(n, &e, true),
                                Ok(()) if demo => app.push_notice(
                                    n,
                                    "Demo: a real run opens the sticker folder here.",
                                    false,
                                ),
                                Ok(()) => {}
                            }
                            Vec::new()
                        });
                    }
                });
            });
        }
    });
}

/// Looks at the chosen files in the order they came and hands each batch of cards to the window
/// thread. A path on a drive that is not there can take as long as the network does to give up:
/// only this thread waits.
fn inspect_loop(jobs: mpsc::Receiver<InspectJob>) {
    for job in jobs {
        let cards = crate::attach::cards_for(&job.paths);
        let delivered = slint::invoke_from_event_loop(move || {
            SHELL.with(|s| {
                if let Some(shell) = s.borrow().clone() {
                    shell.run(|app| {
                        app.cards_ready(job, cards);
                        Vec::new()
                    });
                }
            });
        });
        if delivered.is_err() {
            break;
        }
    }
}

/// What a drag over the window does to the app.
fn apply_drag(app: &mut GuiApp, drag: Drag) {
    match drag {
        Drag::Over(path) => app.hover_file(path),
        Drag::Left => app.hover_end(),
        Drag::Dropped(path) => app.drop_file(path),
    }
}

/// A finished picture goes to what asked for it.
fn deliver_decoded(app: &mut GuiApp, job: DecodeJob, result: Result<Picture, String>) {
    match job.what {
        Decode::Thumb(key) => app.thumb_ready(job.network, key, result),
        Decode::Cell(key) => app.cell_ready(job.network, key, result),
        Decode::Photo(person) => app.photo_ready(job.network, person, result),
        Decode::Sticker(key) => app.sticker_thumb_ready(key, result),
    }
}

/// Reads pictures one at a time (a 25-megapixel one holds about 100 MB while it is decoded, so
/// two together would double that) and sends each result to the window thread. A decoder bug
/// on a hostile file is an answer, not silence.
fn decode_loop(jobs: mpsc::Receiver<DecodeJob>) {
    for job in jobs {
        let result = std::panic::catch_unwind(|| match &job.what {
            Decode::Thumb(_) => pics::decode(
                &job.path,
                job.max_bytes,
                pics::THUMB_MAX_W,
                pics::THUMB_MAX_H,
            ),
            Decode::Cell(_) => pics::decode(&job.path, job.max_bytes, pics::CELL_PX, pics::CELL_PX),
            Decode::Photo(_) => {
                pics::decode(&job.path, job.max_bytes, pics::AVATAR_PX, pics::AVATAR_PX)
            }
            Decode::Sticker(_) => pics::decode(
                &job.path,
                job.max_bytes,
                crate::stickers::THUMB_PX,
                crate::stickers::THUMB_PX,
            ),
        })
        .unwrap_or_else(|_| {
            log::error("gui", "the picture worker panicked on a file");
            Err("PREVIEW FAILED - the picture worker stopped".to_string())
        });
        let delivered = slint::invoke_from_event_loop(move || {
            SHELL.with(|s| {
                if let Some(shell) = s.borrow().clone() {
                    shell.decoded(job, result);
                }
            });
        });
        if delivered.is_err() {
            break;
        }
    }
}

/// What a window event does to the app's idea of focus and minimising.
fn apply_change(app: &mut GuiApp, change: Change) {
    match change {
        Change::Focus(f) => app.set_focus(f),
        Change::Minimised(m) => app.set_minimized(m),
    }
}

/// How the window ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The window was closed.
    Closed,
    /// "Restart now": stop everything and start the window again.
    Restart,
}

/// Builds the window on a session's parts and runs it until it closes.
pub fn run(
    ctx: UiCtx,
    events: EventRx,
    commands: HashMap<Network, CommandTx>,
) -> Result<Exit, String> {
    let window = MainWindow::new().map_err(|e| format!("cannot open the window: {e}"))?;
    let app = GuiApp::from_ctx(&ctx, now_ms());
    let shell = Shell::new(&window, app, commands);
    shell.start(&window, events);
    // The screenshot walk signs in to the demo's Teams and opens a demo chat: only ever there.
    if ctx.demo {
        if let Some(prefix) = std::env::var_os("CHATCLI_GUI_SHOT") {
            crate::shot::start(&window, &shell, prefix.into());
        }
    }
    #[cfg(windows)]
    crate::winicon::apply_soon(&window);
    window.run().map_err(|e| {
        let text = format!("the window stopped: {e}");
        log::error("gui", &text);
        text
    })?;
    Ok(if shell.restart.get() {
        Exit::Restart
    } else {
        Exit::Closed
    })
}
