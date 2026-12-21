//! The window client's state: what each network holds, which chat is open, what the window is
//! doing (focused, minimised, showing settings) and the rules that follow from it. Plain data
//! and plain methods, no window: the shell feeds it events and clicks and sends what it returns
//! to the backends.
//!
//! WhatsApp turns a read into a read receipt the sender sees, so every read goes through
//! `Reader` with `visible` true only while the chat can really be seen: the window has focus
//! and is not minimised, the chat's network is the active tab, and the conversation (not the
//! sign-in panel or settings) is on screen.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use chatcli_core::config::{Config, TeamsField};

use chatcli_client::history::{clean_message, upsert_message};
use chatcli_client::keymap::{Context, KeyChord, Keymap};
use chatcli_client::notify::{self, Admit, Arrived, Fold, Verdict};
use chatcli_client::reader::Reader;
use chatcli_client::state::{NetData, MEMBERS_MAX};
use chatcli_client::text::{clean_line, clean_msg};
use chatcli_client::{chats, typing};
use chatcli_core::model::{
    ChatKind, ChatMessage, Command, Event, MessageState, Network, PersonRef, Status,
};
use chatcli_core::runtime::{Notifier, StartupNotice, Toast, UiCtx};
use chatcli_core::settings::Settings;
use chatcli_core::store::Store;
use chatcli_core::{limits, log};

use crate::attach::Card;
use crate::clock::{Clock, Fmt};
use crate::compose;
use crate::emoji;
use crate::find::Find;
use crate::pics::NetMedia;
use crate::prefs::{Id, Page};
use crate::view;

mod audio;
#[cfg(test)]
mod audio_tests;
mod chatlist;
mod finder;
mod keys;
mod media;
mod message;
mod panel;
mod popups;
mod record;
#[cfg(test)]
mod record_tests;
mod relay;
mod settings;
mod stickers;

pub use keys::{chord, context, KeyLine};
pub use media::{CardItem, Decode, DecodeJob, InspectJob, OpenJob};
pub use message::MsgAction;
pub use relay::RelayView;
pub use settings::{Files, TeamsView};
pub use stickers::{ImportJob, PickerTab};

use chatlist::{ChatMenu, SwitcherState};
use message::{Picker, Target};
use panel::Panel;
use settings::TeamsForm;

/// What the app asks the backends to do, in order.
pub type Out = Vec<(Network, Command)>;

/// A notice stays on screen this long.
const NOTICE_TTL_MS: i64 = 6_000;

/// Store `meta` key: the network of the tab used last, so the next start opens on it.
const LAST_TAB: &str = "gui.last_tab";

fn idx(n: Network) -> usize {
    match n {
        Network::Teams => 0,
        Network::WhatsApp => 1,
    }
}

fn too_long(n: Network) -> String {
    match n {
        Network::Teams => format!(
            "MESSAGE TOO LONG for Teams (limit {} KB): shorten it or send it in parts.",
            limits::TEAMS_TEXT_MAX_BYTES / 1024
        ),
        Network::WhatsApp => format!(
            "MESSAGE TOO LONG for WhatsApp (limit {} characters): shorten it or send it in parts.",
            limits::WHATSAPP_TEXT_MAX_CHARS
        ),
    }
}

/// Where the NEW line of the open chat goes. The unread count is read when the chat is opened,
/// because reading it zeroes the count; the message is picked once the history is held. Teams
/// answers an open twice (the stored copy, then the network's), so the line is picked again on
/// the second batch, from the longer history.
struct NewLine {
    unread: u32,
    before: Option<String>,
    batches: u8,
}

/// History batches that place the NEW line: the stored copy and the network's answer.
const NEW_LINE_BATCHES: u8 = 2;

/// A question the window is asking, over everything else, until Enter or Esc.
#[derive(Debug, Clone, PartialEq)]
enum Prompt {
    /// Delete your own message for everyone.
    Delete {
        network: Network,
        chat_id: String,
        message_id: String,
    },
    /// Open a link in the browser.
    OpenLink {
        url: String,
    },
    SignOut(Network),
    /// Mark every unread chat of the network read.
    MarkAllRead(Network),
    /// Files about to go out that need a word first: an executable, or Teams files that
    /// are uploaded to your OneDrive.
    SendFiles {
        network: Network,
        chat_id: String,
        /// The first file the question is about.
        first: String,
        count: usize,
        executables: usize,
        onedrive: bool,
        /// What was in the box when Enter was pressed: the first file's caption.
        caption: String,
    },
    /// Teams setup values that replace an ID: saving signs Teams out.
    TeamsSetup {
        changes: Vec<(TeamsField, Option<String>)>,
    },
    /// Make new relay secrets: live Teams stops until the Worker has them.
    RelayRotate,
}

pub struct NetState {
    pub data: NetData,
    pub reader: Reader,
    pub open: Option<String>,
    drafts: HashMap<String, String>,
    new_line: Option<NewLine>,
    /// Was online once since the last sign-in: connecting again then reads as a drop.
    was_online: bool,
    /// When "composing" last went out, per chat.
    typed_at: HashMap<String, i64>,
    /// Chats where "composing" went out and "paused" has not followed yet.
    composing: HashSet<String>,
    /// The message the keyboard is on in the open chat.
    sel_msg: Option<String>,
    /// How the selection last moved: -1 up, 1 down, 2 to the newest, 0 not at all.
    sel_dir: i32,
    /// Counts the clicks on a quote: a second click on the same quote changes no selection,
    /// so the window is told to go to it again by this.
    jumps: i32,
    /// A reply or an edit waiting in a chat's message box.
    targets: HashMap<String, Target>,
    /// Files chosen for a chat's next message.
    cards: HashMap<String, Vec<Card>>,
    /// People chosen from the `@` list into a chat's message box; the ones whose `@name` still
    /// stands in the text go out with the send.
    mentions: HashMap<String, Vec<PersonRef>>,
    /// Why a chat's members could not be read (shown in the members panel).
    members_error: HashMap<String, String>,
    /// People's About lines by person id, read once per group per run.
    about: HashMap<String, String>,
    /// Downloads, pictures and profile photos.
    pub media: NetMedia,
    /// Moves when something the message rows show changes (a message, the selection, what the
    /// network can do, the layout settings): the window rebuilds the rows only then.
    pub msgs_rev: u64,
    /// The message that arrived live or that you just sent, which fades in. A history load or
    /// another chat clears it: only one new row ever animates, never a page of them.
    pub fresh: Option<String>,
}

impl NetState {
    fn new(network: Network, now_ms: i64) -> NetState {
        NetState {
            data: NetData::new(network, now_ms),
            reader: Reader::default(),
            open: None,
            drafts: HashMap::new(),
            new_line: None,
            was_online: false,
            typed_at: HashMap::new(),
            composing: HashSet::new(),
            sel_msg: None,
            sel_dir: 0,
            jumps: 0,
            targets: HashMap::new(),
            cards: HashMap::new(),
            mentions: HashMap::new(),
            members_error: HashMap::new(),
            about: HashMap::new(),
            media: NetMedia::default(),
            msgs_rev: 0,
            fresh: None,
        }
    }

    pub fn reconnecting(&self) -> bool {
        self.was_online && matches!(self.data.status, Status::Starting | Status::Connecting)
    }

    pub fn draft(&self) -> &str {
        self.open
            .as_ref()
            .and_then(|id| self.drafts.get(id))
            .map_or("", String::as_str)
    }

    /// The id the NEW line goes before, once known.
    pub fn new_before(&self) -> Option<&str> {
        self.new_line.as_ref().and_then(|n| n.before.as_deref())
    }

    pub fn open_is_group(&self) -> bool {
        let open = self.open.as_deref();
        self.data
            .chats
            .iter()
            .any(|c| Some(c.id.as_str()) == open && c.kind == ChatKind::Group)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub network: Network,
    pub text: String,
    pub is_error: bool,
    at_ms: i64,
}

pub struct GuiApp {
    nets: [NetState; 2],
    active: Network,
    focused: bool,
    minimized: bool,
    settings_open: bool,
    /// The session is locked or disconnected: nobody is looking, whatever the focus says.
    away: bool,
    now_ms: i64,
    started_ms: i64,
    settings: Arc<Settings>,
    store: Option<Store>,
    notifier: Arc<dyn Notifier>,
    toasts: Vec<Toast>,
    /// A desktop notification failed once: it is logged that once and not again.
    toast_failed: bool,
    folds: HashMap<(Network, String), Fold>,
    notice: Option<Notice>,
    next_client: u64,
    prompt: Option<Prompt>,
    picker: Option<Picker>,
    /// The `@name` or `:shortcode` list above the message box, and whether Esc closed it (it
    /// stays closed until the text is edited again).
    popup: Option<compose::Popup>,
    popup_closed: bool,
    /// Where the cursor is in the open chat's message box, in bytes.
    box_cursor: usize,
    /// The side panel: the tab shown (kept while chats change, for the session), what its lists
    /// hold, and the groups whose people's About lines were asked for.
    side_tab: panel::Tab,
    panel: Panel,
    about_asked: HashSet<(Network, String)>,
    /// The media cache, to find out which pictures are in it without asking a backend.
    media_cache: Option<chatcli_core::media::MediaCache>,
    /// Ctrl+F: the open search panel, the number of panels opened, whether a query is running,
    /// and the store connection the worker reads with.
    find: Option<Find>,
    find_boxes: u64,
    find_running: bool,
    find_worker: bool,
    /// The scope the search panel opens in while a chat is open: kept for the session.
    find_in_chat: bool,
    find_reader: Option<chatcli_core::store::Store>,
    /// Emoji used lately, newest first (the store keeps them for both front ends).
    recents: Vec<String>,
    /// The sticker library, and folders the driver is to open in the file manager.
    library: crate::stickers::Library,
    open_dirs: Vec<PathBuf>,
    sticker_imports: Vec<stickers::ImportJob>,
    menu: Option<ChatMenu>,
    switcher: Option<SwitcherState>,
    /// The terminal app's keys with the user's `[keys]` over them: one keymap for both apps.
    keys: Keymap,
    /// The first key of a two-key sequence, held in the context it was typed in until the next.
    held: Option<(Context, KeyChord)>,
    /// The keyboard is on the chat list (moving through it previews chats) rather than on the
    /// conversation.
    list_keys: bool,
    /// Chats opened lately, newest first, for the switcher.
    recent_chats: Vec<(Network, String)>,
    show_hidden: bool,
    /// The chip chosen under "Find a chat": kept for the session, not written to the settings.
    list_filter: view::ListFilter,
    /// The section heading the list's keys are on, if any (Enter folds or opens it).
    list_cursor: Option<view::Section>,
    /// The chat on screen and its section when it was shown (see `Sections::stay`).
    section_stay: Option<(Network, String, view::Section)>,
    /// The colours are dark now (the setting, or the system's when the setting follows it).
    dark: bool,
    page: Page,
    pref_errors: HashMap<Id, String>,
    files: Files,
    /// config.json as read; None when it could not be read (never written over).
    config: Option<Config>,
    teams_form: TeamsForm,
    /// The Live updates part of the Teams page.
    relay: relay::RelayState,
    demo: bool,
    /// The media cache folder: a path an event gives that is not inside it is refused.
    media_root: Option<PathBuf>,
    /// Files being dragged over the window.
    hovered: Vec<PathBuf>,
    /// Pictures to decode, files to open, text to copy and clipboard pictures to delete: queued
    /// for the driver, which does them and answers.
    decodes: Vec<DecodeJob>,
    open_files: Vec<OpenJob>,
    /// Opens whose first result has not arrived; true when a late launcher failure came first.
    opens: HashMap<u64, bool>,
    next_open: u64,
    /// Chosen files to look at on a worker: the disk can be a network drive that is not there.
    inspects: Vec<media::InspectJob>,
    copy: Option<(Network, String)>,
    trash: Vec<PathBuf>,
    /// Client id of a send -> the clipboard picture it carries, deleted when the send is over.
    temp_for: HashMap<String, PathBuf>,
    media_sig: Option<media::MediaSig>,
    /// Orders for the audio player thread, and the number of plays so far (each play carries its
    /// own, so a late answer about an earlier one is told apart).
    audio_cmds: Vec<crate::audio::Cmd>,
    audio_serial: u64,
    /// The voice note being recorded, the orders for the recorder thread, the number of notes
    /// so far (each carries its own, as a play does), and chat-state commands that a call
    /// which returns nothing had to leave for the driver.
    rec: Option<record::Rec>,
    rec_cmds: Vec<crate::audio::record::Cmd>,
    rec_serial: u64,
    rec_out: Out,
    /// Bumped when the message box should take the keyboard focus back.
    pub focus_epoch: u64,
    /// Bumped when the message box must take its text from the app (a chat was opened, a
    /// message was sent) and when the conversation must scroll to the newest message.
    pub draft_epoch: u64,
    /// Bumped when the message box must put its cursor where the app says (`draft_cursor`).
    pub cursor_epoch: u64,
    pub pin_epoch: u64,
}

impl GuiApp {
    pub fn new(
        settings: Arc<Settings>,
        store: Option<Store>,
        notifier: Arc<dyn Notifier>,
        now_ms: i64,
    ) -> GuiApp {
        let active = store
            .as_ref()
            .and_then(|s| s.meta(LAST_TAB).ok().flatten())
            .and_then(|k| Network::from_key(&k))
            .unwrap_or(Network::Teams);
        let keys = Keymap::build(&settings.keys).0;
        GuiApp {
            nets: Network::ALL.map(|n| NetState::new(n, now_ms)),
            active,
            focused: false,
            minimized: false,
            settings_open: false,
            away: false,
            now_ms,
            started_ms: now_ms,
            settings,
            store,
            notifier,
            toasts: Vec::new(),
            toast_failed: false,
            folds: HashMap::new(),
            notice: None,
            next_client: 0,
            prompt: None,
            picker: None,
            popup: None,
            popup_closed: false,
            box_cursor: 0,
            side_tab: panel::Tab::default(),
            panel: Panel::default(),
            about_asked: HashSet::new(),
            media_cache: None,
            find: None,
            find_boxes: 0,
            find_running: false,
            find_worker: false,
            find_in_chat: true,
            find_reader: None,
            recents: Vec::new(),
            library: crate::stickers::Library::new(None),
            open_dirs: Vec::new(),
            sticker_imports: Vec::new(),
            menu: None,
            switcher: None,
            keys,
            held: None,
            // No chat is open at the start: the keys move through the list.
            list_keys: true,
            recent_chats: Vec::new(),
            show_hidden: false,
            list_filter: view::ListFilter::All,
            list_cursor: None,
            section_stay: None,
            dark: true,
            page: Page::Appearance,
            pref_errors: HashMap::new(),
            files: Files::default(),
            config: Some(Config::default()),
            teams_form: TeamsForm::default(),
            // The demo's relay holds nothing real: a real start swaps it (`with_relay`).
            relay: relay::RelayState::new(Arc::new(crate::relay::Demo::default())),
            demo: false,
            media_root: None,
            hovered: Vec::new(),
            decodes: Vec::new(),
            open_files: Vec::new(),
            opens: HashMap::new(),
            next_open: 0,
            inspects: Vec::new(),
            copy: None,
            trash: Vec::new(),
            temp_for: HashMap::new(),
            media_sig: None,
            audio_cmds: Vec::new(),
            audio_serial: 0,
            rec: None,
            rec_cmds: Vec::new(),
            rec_serial: 0,
            rec_out: Vec::new(),
            focus_epoch: 0,
            draft_epoch: 0,
            cursor_epoch: 0,
            pin_epoch: 0,
        }
    }

    /// An app on a session's parts, with the settings problems shown as notices.
    pub fn from_ctx(ctx: &UiCtx, now_ms: i64) -> GuiApp {
        let (config_path, config) = GuiApp::load_config(ctx.demo);
        let app = GuiApp::new(
            ctx.settings.clone(),
            Some(ctx.store.clone()),
            ctx.notifier.clone(),
            now_ms,
        )
        .with_files(
            Files {
                settings: ctx.settings_path.clone(),
                // Without a settings file nothing is saved, config.json included.
                config: config_path.filter(|_| ctx.settings_path.is_some()),
            },
            config,
        );
        let ops: Arc<dyn crate::relay::RelayOps> = if ctx.demo {
            Arc::new(crate::relay::Demo::default())
        } else {
            Arc::new(crate::relay::Live::new())
        };
        let mut app = app.with_relay(ops);
        app.library = crate::stickers::Library::new(
            ctx.settings
                .gui
                .sticker_folder(ctx.settings_path.as_deref()),
        );
        app.demo = ctx.demo;
        app.media_root = Some(ctx.media.root().to_path_buf());
        app.media_cache = Some(ctx.media.clone());
        app.recents = ctx
            .store
            .recent_emoji(emoji::RECENT_MAX as u32)
            .unwrap_or_else(|e| {
                log::error("gui", &format!("could not read recent emoji: {e}"));
                Vec::new()
            });
        for StartupNotice { text, is_error } in &ctx.startup_notices {
            app.push_notice(app.active, text, *is_error);
        }
        // Bindings the keymap refused, all in the log and one notice (a notice replaces the
        // one before it, so one per problem would show only the last).
        let refused = Keymap::build(&ctx.settings.keys).1;
        for p in &refused {
            log::error("gui", &p.text());
        }
        if let Some((text, is_error)) = keys::refused_notice(&refused) {
            app.push_notice(app.active, &text, is_error);
        }
        app
    }

    // ---- what is on screen ----

    pub fn ns(&self, n: Network) -> &NetState {
        &self.nets[idx(n)]
    }

    fn ns_mut(&mut self, n: Network) -> &mut NetState {
        &mut self.nets[idx(n)]
    }

    pub fn active(&self) -> Network {
        self.active
    }

    /// The cursor of the open chat's message box, in bytes, as the app last set or heard it.
    pub fn box_cursor(&self) -> usize {
        self.box_cursor
    }

    pub fn clock(&self) -> Clock {
        Clock {
            now_ms: self.now_ms,
            tz: None,
        }
    }

    pub fn fmt(&self) -> Fmt {
        Fmt::from_layout(&self.settings.layout)
    }

    /// True while network `n`'s conversation can really be seen. Reads count only then.
    pub fn visible(&self, n: Network) -> bool {
        self.focused
            && !self.minimized
            && !self.away
            && !self.settings_open
            && n == self.active
            && !self.ns(n).data.panel()
    }

    /// The pane that fills the right side: the conversation, the sign-in panel, or nothing yet.
    pub fn screen(&self) -> &'static str {
        let ns = self.ns(self.active);
        if ns.data.panel() {
            "signin"
        } else if ns.open.is_some() {
            "chat"
        } else {
            "empty"
        }
    }

    /// A previewed chat's read timer runs only while its pane is on screen: stopped when the
    /// window, the tab or the pane goes away (the chat stays unread), restarted from zero when it
    /// comes back.
    fn sync_read_timers(&mut self) {
        let now = self.now_ms;
        for n in Network::ALL {
            let visible = self.visible(n);
            let ns = self.ns_mut(n);
            ns.reader.sync(now, ns.open.as_deref(), visible);
        }
    }

    pub fn set_focus(&mut self, focused: bool) {
        self.focused = focused;
        self.sync_read_timers();
    }

    pub fn focused(&self) -> bool {
        self.focused
    }

    pub fn set_minimized(&mut self, minimized: bool) {
        self.minimized = minimized;
        self.sync_read_timers();
    }

    /// The Windows session was locked or disconnected, or came back.
    pub fn set_away(&mut self, away: bool) {
        self.away = away;
        self.sync_read_timers();
    }

    #[cfg(test)]
    pub fn is_away(&self) -> bool {
        self.away
    }

    pub fn set_settings_open(&mut self, open: bool) {
        if open && !self.settings_open {
            self.record_leave();
            // The Teams boxes start from what is stored, not from an earlier unsaved try.
            self.reset_teams_form();
            self.menu = None;
            self.picker = None;
            self.switcher = None;
            self.find = None;
            self.popup = None;
            // Something else (the terminal's relay setup) may have stored the secrets since.
            self.refresh_secrets();
        }
        if !open && self.settings_open {
            self.focus_epoch += 1;
        }
        self.settings_open = open;
        self.sync_read_timers();
    }

    /// The tab you chose: shown at once and remembered for the next start. The tab already
    /// shown only closes the settings: the open chat keeps where its reader scrolled to.
    pub fn set_active(&mut self, n: Network) {
        if n == self.active {
            if self.settings_open {
                self.set_settings_open(false);
            }
            return;
        }
        self.record_leave();
        self.active = n;
        self.settings_open = false;
        self.popup = None;
        // A tab with no chat open has nothing but its list for the keys.
        if self.ns(n).open.is_none() {
            self.set_list_keys(true);
        }
        self.draft_epoch += 1;
        self.pin_epoch += 1;
        self.sync_read_timers();
        if let Some(store) = &self.store {
            if let Err(e) = store.set_meta(LAST_TAB, Some(n.key())) {
                log::error("gui", &format!("last tab not saved: {e}"));
            }
        }
    }

    // ---- time ----

    /// Advances the clock. True when something shown depends on it and changed: a typing
    /// indicator ran out, the notice faded, or the minute turned (times in the list).
    pub fn tick(&mut self, now_ms: i64) -> bool {
        let prev_ms = self.now_ms;
        let minute = prev_ms.div_euclid(60_000);
        let before = self.notice().map(|n| n.at_ms);
        self.now_ms = now_ms;
        let mut changed = now_ms.div_euclid(60_000) != minute;
        changed |= self.relay.expire_copied(now_ms);
        for ns in &mut self.nets {
            changed |= ns.data.mute_ended(prev_ms, now_ms);
            ns.data.now_ms = now_ms;
            changed |= ns.data.prune_typing(now_ms);
        }
        // A panel list cut short reads on with each tick until it is full.
        changed || self.notice().map(|n| n.at_ms) != before || self.panel_reading()
    }

    /// Earliest clock time (ms) a settle, read or folded-toast timer is due, so the shell sleeps
    /// exactly that long and not at all while nothing is pending.
    pub fn next_deadline(&self) -> Option<i64> {
        self.nets
            .iter()
            .filter_map(|ns| ns.reader.next_deadline())
            .chain(
                self.folds
                    .values()
                    .filter(|f| f.pending > 0)
                    .map(|f| f.last_ms + notify::FOLD_MS),
            )
            .min()
    }

    /// Runs the timers that are due at the clock time set by `tick`.
    pub fn fire_timers(&mut self) -> Out {
        let now = self.now_ms;
        let mut due: Vec<(String, String)> = Vec::new();
        for f in self.folds.values_mut() {
            due.extend(notify::take_due(f, now));
        }
        self.folds
            .retain(|_, f| f.pending > 0 || now - f.last_ms < notify::FOLD_MS);
        for (title, body) in due {
            self.queue_toast(title, body);
        }
        let visible = Network::ALL.map(|n| self.visible(n));
        let mut out = Vec::new();
        for (ns, visible) in self.nets.iter_mut().zip(visible) {
            let fired = ns
                .reader
                .fire(now, ns.open.as_deref(), visible, &mut ns.data);
            out.extend(fired.commands.into_iter().map(|c| (ns.data.network, c)));
        }
        out
    }

    // ---- notices and toasts ----

    pub fn push_notice(&mut self, network: Network, text: &str, is_error: bool) {
        self.notice = Some(Notice {
            network,
            text: clean_line(text),
            is_error,
            at_ms: self.now_ms,
        });
    }

    /// The newest notice while it is fresh, unless the status already says the same thing (a
    /// start-up failure sends both, and showing both prints the sentence twice).
    pub fn notice(&self) -> Option<&Notice> {
        let n = self.notice.as_ref()?;
        if self.now_ms - n.at_ms >= NOTICE_TTL_MS {
            return None;
        }
        let said = match &self.ns(n.network).data.status {
            Status::Error { message } => Some(message),
            Status::NeedsLogin { reason } => reason.as_ref(),
            _ => None,
        };
        (said != Some(&n.text)).then_some(n)
    }

    /// When the notice goes (clock ms), for the shell's fade.
    pub fn notice_deadline(&self) -> Option<i64> {
        self.notice().map(|n| n.at_ms + NOTICE_TTL_MS)
    }

    /// Hands the queued toasts to the desktop notifier. A failure is logged once and never
    /// shown again in a loop.
    pub fn show_toasts(&mut self) {
        for toast in std::mem::take(&mut self.toasts) {
            if let Err(e) = self.notifier.notify(&toast) {
                if !self.toast_failed {
                    log::error("gui", &format!("desktop notification failed: {e}"));
                }
                self.toast_failed = true;
            }
        }
    }

    /// Toasts queued since the last `show_toasts`, for tests.
    #[cfg(test)]
    fn queued_toasts(&mut self) -> Vec<Toast> {
        std::mem::take(&mut self.toasts)
    }

    fn queue_toast(&mut self, title: String, body: String) {
        self.toasts.push(Toast {
            title,
            body,
            sound: self.settings.notifications.sound,
        });
    }

    /// A message that just arrived live (`Event::Message`, the only source of toasts).
    fn notify_arrival(&mut self, m: &ChatMessage) {
        let n = m.network;
        let now = self.now_ms;
        let chat = self.ns(n).data.chats.iter().find(|c| c.id == m.chat_id);
        let muted = chat.is_some_and(|c| chats::is_muted(c, now));
        let title = chat.map_or_else(|| "Chat".to_string(), |c| c.title.clone());
        let on_screen = self.ns(n).open.as_deref() == Some(m.chat_id.as_str()) && self.visible(n);
        let verdict = notify::decide(&Arrived {
            from_me: m.from_me,
            ts: m.ts,
            ui_start_ms: self.started_ms,
            enabled: self.settings.notifications.enabled,
            muted,
            focused: self.focused && !self.minimized && !self.away,
            chat_on_screen: on_screen,
        });
        if verdict != Verdict::Toast {
            return;
        }
        let key = (n, m.chat_id.clone());
        let mut slot = self.folds.remove(&key);
        let admitted = notify::admit(&mut slot, &title, now);
        self.folds.extend(slot.map(|f| (key, f)));
        if admitted == Admit::Now {
            let (title, body) = notify::toast_text(
                self.settings.notifications.preview,
                &title,
                &m.sender,
                &clean_msg(&m.text),
            );
            self.queue_toast(title, body);
        }
    }

    // ---- backend events ----

    pub fn handle_event(&mut self, ev: Event) -> Out {
        let mut out = Vec::new();
        // The side panel's lists come from the store: these events are the ones that change it.
        let stored = matches!(
            &ev,
            Event::Messages { .. }
                | Event::Message(_)
                | Event::MessageChanged(_)
                | Event::MessageConfirmed { .. }
                | Event::OlderMessages { .. }
        );
        // The network and chat whose message rows this event may change.
        let touched: Option<(Network, Option<String>)> = match &ev {
            Event::Messages {
                network, chat_id, ..
            }
            | Event::MessageFailed {
                network, chat_id, ..
            }
            | Event::OlderMessages {
                network, chat_id, ..
            }
            | Event::OlderFailed {
                network, chat_id, ..
            }
            | Event::Receipts {
                network, chat_id, ..
            }
            | Event::SendProgress {
                network, chat_id, ..
            }
            | Event::MediaReady {
                network, chat_id, ..
            }
            | Event::MediaFailed {
                network, chat_id, ..
            } => Some((*network, Some(chat_id.clone()))),
            Event::Message(m) | Event::MessageChanged(m) => {
                Some((m.network, Some(m.chat_id.clone())))
            }
            Event::MessageConfirmed { message, .. } => {
                Some((message.network, Some(message.chat_id.clone())))
            }
            Event::Capabilities { network, .. }
            | Event::Status(network, _)
            | Event::Members { network, .. }
            | Event::Avatar { network, .. } => Some((*network, None)),
            _ => None,
        };
        match ev {
            Event::Status(n, status) => {
                // The session ended: the next one may be another account, so About lines are
                // read again and none of this one's are shown.
                let ended = matches!(status, Status::NeedsLogin { .. } | Status::Error { .. });
                if ended {
                    self.about_asked.retain(|(net, _)| *net != n);
                    // Its chat is off the screen with the strip, and the note could not go out:
                    // the microphone is not left on.
                    self.record_network_gone(n);
                }
                let ns = self.ns_mut(n);
                if ended {
                    ns.about.clear();
                }
                match &status {
                    Status::Online { .. } => ns.was_online = true,
                    Status::NeedsLogin { .. } => ns.was_online = false,
                    _ => {}
                }
                if ns.data.apply_status(status) {
                    ns.reader.on_online();
                }
                self.sync_read_timers();
            }
            Event::Chats(n, chats) => {
                self.ns_mut(n).data.apply_chats(chats);
                self.read_open_chat(n, &mut out);
            }
            Event::ChatUpdated(chat) => {
                let n = chat.network;
                self.ns_mut(n).data.apply_chat_updated(chat);
                self.read_open_chat(n, &mut out);
            }
            Event::Messages {
                network,
                chat_id,
                messages,
            } => {
                let ns = self.ns_mut(network);
                ns.fresh = None;
                ns.data.apply_messages(&chat_id, messages);
                if ns.open.as_deref() == Some(chat_id.as_str()) {
                    settle_new_line(ns, &chat_id, true);
                }
            }
            Event::Message(mut m) => {
                clean_message(&mut m);
                let n = m.network;
                let chat_id = m.chat_id.clone();
                let from_me = m.from_me;
                self.notify_arrival(&m);
                if !from_me {
                    self.ns_mut(n).data.typing_stops(&chat_id, &m.sender);
                }
                let is_open = self.ns(n).open.as_ref() == Some(&chat_id);
                let visible = self.visible(n);
                let ns = &mut self.nets[idx(n)];
                ns.fresh = is_open.then(|| m.id.clone());
                ns.data.apply_message(m, self.store.as_ref());
                if is_open && !from_me {
                    if let Some(cmd) = ns.reader.read_arrival(&chat_id, visible, &mut ns.data) {
                        out.push((n, cmd));
                    }
                }
            }
            Event::MessageConfirmed { client_id, message } => {
                let n = message.network;
                self.release_send(&client_id);
                self.ns_mut(n).data.apply_confirmed(&client_id, message);
            }
            Event::MessageFailed {
                network,
                chat_id,
                client_id,
                error,
            } => {
                self.release_send(&client_id);
                self.ns_mut(network)
                    .data
                    .apply_failed(&chat_id, &client_id, &error);
            }
            Event::Notice {
                network,
                text,
                is_error,
            } => self.push_notice(network, &text, is_error),
            Event::MessageChanged(m) => {
                let ns = &mut self.nets[idx(m.network)];
                ns.data.apply_changed(m, self.store.as_ref());
            }
            Event::Capabilities { network, caps } => {
                self.ns_mut(network).data.apply_capabilities(caps);
            }
            Event::SendProgress {
                network,
                chat_id,
                client_id,
                done,
                total,
            } => self
                .ns_mut(network)
                .data
                .send_progress(&chat_id, client_id, done, total),
            Event::OlderMessages {
                network,
                chat_id,
                messages,
                at_start,
            } => {
                let ns = &mut self.nets[idx(network)];
                ns.fresh = None;
                ns.data
                    .apply_older(&chat_id, messages, at_start, self.store.as_ref());
            }
            Event::OlderFailed {
                network,
                chat_id,
                error,
            } => {
                self.ns_mut(network).data.apply_older_failed(chat_id);
                self.push_notice(network, &error, true);
            }
            Event::Typing {
                network,
                chat_id,
                sender,
                active,
            } => {
                let now = self.now_ms;
                self.ns_mut(network)
                    .data
                    .apply_typing(chat_id, &sender, active, now);
            }
            Event::Receipts {
                network,
                chat_id,
                read,
                delivered,
                since,
            } => self
                .ns_mut(network)
                .data
                .apply_receipts(chat_id, read, delivered, since),
            Event::Avatar {
                network,
                person_id,
                path,
            } => self.avatar_answer(network, person_id, path),
            Event::MediaReady {
                network,
                chat_id,
                message_id,
                index,
                path,
            } => self.media_ready(network, chat_id, message_id, index, path),
            Event::MediaFailed {
                network,
                chat_id,
                message_id,
                index,
                reason,
                fallback_url,
            } => self.media_failed(network, chat_id, message_id, index, reason, fallback_url),
            Event::Members {
                network,
                chat_id,
                members,
                error,
            } => out.extend(self.members_arrived(network, chat_id, members, error)),
            Event::About { network, people } => self.about_arrived(network, people),
        }
        if let Some((n, chat)) = touched {
            self.ns_mut(n).msgs_rev += 1;
            if stored {
                self.panel_stale();
            }
            let open = self.ns(n).open.clone();
            if let Some(id) = chat.or(open) {
                self.keep_selection(n, &id);
            }
        }
        out
    }

    /// The open chat's list entry changed: when it is on screen, anything unread in it is read.
    fn read_open_chat(&mut self, n: Network, out: &mut Out) {
        let visible = self.visible(n);
        let ns = self.ns_mut(n);
        if let Some(cmd) = ns
            .reader
            .read_open_chat(ns.open.as_deref(), visible, &mut ns.data)
        {
            out.push((n, cmd));
        }
    }

    // ---- what the user does ----

    /// A click on a chat: it opens in the pane, the backend is asked for it once, and it is
    /// read when the pane can be seen. The keyboard goes to the conversation.
    pub fn open_chat(&mut self, n: Network, id: &str) -> Out {
        self.set_list_keys(false);
        self.show_chat(n, id, true)
    }

    /// Puts a chat in the pane. `commit` false is a preview from the chat list's keys: the
    /// reader asks the backend for it once the keys rest and counts it read after a while on
    /// screen, as in the terminal app. Only a commit (a click, Enter, `i`) makes the chat a
    /// recent one in the switcher and asks for a group's members.
    fn show_chat(&mut self, n: Network, id: &str, commit: bool) -> Out {
        self.list_cursor = None;
        let now = self.now_ms;
        let visible = self.visible(n);
        let first_open = self.ns(n).open.as_deref() != Some(id);
        if first_open {
            // A note being recorded stays with the chat it was started in.
            self.record_leave();
            self.section_stay = self
                .ns(n)
                .data
                .chats
                .iter()
                .find(|c| c.id == id)
                .map(|c| (n, id.to_string(), view::Section::of(c)));
            let store = self.store.clone();
            let ns = self.ns_mut(n);
            let unread = ns
                .data
                .chats
                .iter()
                .find(|c| c.id == id)
                .map_or(0, |c| c.unread);
            ns.open = Some(id.to_string());
            ns.sel_msg = None;
            ns.fresh = None;
            ns.msgs_rev += 1;
            ns.reader.show(id, now, visible);
            ns.new_line = Some(NewLine {
                unread,
                before: None,
                batches: 0,
            });
            settle_new_line(ns, id, false);
            if ns.open_is_group() {
                let cached = store
                    .and_then(|s| s.members(n, id, MEMBERS_MAX as u32).ok())
                    .filter(|rows| !rows.is_empty());
                if let Some(rows) = cached {
                    ns.data.seed_members(id, rows);
                }
            }
            self.draft_epoch += 1;
            self.pin_epoch += 1;
            self.box_cursor = self.ns(n).draft().len();
            self.cursor_epoch += 1;
            self.popup = None;
            self.popup_closed = false;
        }
        let mut out: Out = Vec::new();
        if commit {
            let ns = self.ns_mut(n);
            out.extend(ns.reader.commit(id).map(|c| (n, c)));
            if visible {
                // Only when something is unread: opening a read chat costs no call.
                if ns.data.has_unread(id) {
                    out.push((n, ns.data.mark_read(id)));
                }
            } else {
                // Not on screen: nothing was read. It counts as read 2 s after it is shown.
                ns.reader.previewing = true;
            }
        }
        // A preview neither joins the switcher's recent chats nor asks for members: both wait
        // until the chat is opened for good, which can follow a preview of it.
        if commit {
            self.remember_chat(n, id);
            if self.settings.gui.side_panel_kept && !self.panel_open() {
                self.set_panel_open(true);
            }
            // The side panel stays open from chat to chat: this group's members are asked
            // for (once per chat per run).
            if self.panel_open() {
                out.extend(self.ask_members(n));
            }
        }
        // "Stopped recording" for a note that was cancelled by leaving its chat.
        out.extend(self.take_rec_out());
        out
    }

    /// Enter in the message box. Text is trimmed and cleaned; nothing empty is sent. The
    /// message shows at once as pending, under a local id, until the backend answers.
    pub fn send(&mut self, n: Network, text: &str) -> Out {
        let text = clean_msg(text).trim().to_string();
        let Some(chat_id) = self.ns(n).open.clone() else {
            return Vec::new();
        };
        // While editing, Enter saves the edit instead of sending a new message.
        if matches!(self.ns(n).targets.get(&chat_id), Some(Target::Edit { .. })) {
            return self.send_edit(n, chat_id, text);
        }
        // Files waiting in the box go out with the text as their caption.
        if self
            .ns(n)
            .cards
            .get(&chat_id)
            .is_some_and(|c| !c.is_empty())
        {
            return self.send_cards(n, chat_id, text);
        }
        if text.is_empty() {
            return Vec::new();
        }
        // Refuse here, with the draft kept, instead of sending what the network would reject.
        if !limits::text_fits(n, &text) {
            self.push_notice(n, &too_long(n), true);
            return Vec::new();
        }
        let reply_to = match self.ns_mut(n).targets.remove(&chat_id) {
            Some(Target::Reply(q)) => Some(q),
            _ => None,
        };
        // Only the people whose `@name` still stands in the text are mentioned.
        let mentions = self
            .ns_mut(n)
            .mentions
            .remove(&chat_id)
            .map(|chosen| compose::mentions_in(&chosen, &text))
            .unwrap_or_default();
        self.popup = None;
        self.next_client += 1;
        // The clock makes ids unique across runs: Teams stores a failed send under this id, and
        // a repeat of "local-1" would overwrite the earlier run's NOT SENT message.
        let client_id = format!("local-{}-{}", self.now_ms, self.next_client);
        let msg = ChatMessage {
            network: n,
            chat_id: chat_id.clone(),
            id: client_id.clone(),
            ts: self.now_ms,
            sender: "You".to_string(),
            from_me: true,
            text: text.clone(),
            state: MessageState::Pending,
            reply_to: reply_to.clone(),
            mentions: mentions.clone(),
            ..ChatMessage::blank(n)
        };
        let ns = self.ns_mut(n);
        ns.drafts.remove(&chat_id);
        upsert_message(ns.data.messages.entry(chat_id.clone()).or_default(), msg);
        ns.fresh = Some(client_id.clone());
        ns.msgs_rev += 1;
        let paused = ns.composing.remove(&chat_id);
        let mut out = vec![(
            n,
            Command::Send {
                chat_id: chat_id.clone(),
                text,
                client_id,
                reply_to,
                mentions,
            },
        )];
        if paused {
            out.push((
                n,
                Command::Typing {
                    chat_id,
                    active: false,
                },
            ));
        }
        self.draft_epoch += 1;
        self.cursor_epoch += 1;
        self.box_cursor = 0;
        self.pin_epoch += 1;
        out
    }

    /// The text of the message box changed. It is kept per chat. The first keystroke into an
    /// empty box tells WhatsApp you are typing, at most once every 5 s per chat and only with
    /// `[whatsapp] send_typing` on.
    pub fn draft_edited(&mut self, n: Network, text: &str) -> Out {
        let mut out = self.draft_typing(n, text);
        // An edit opens the lists again, even after Esc closed one.
        self.popup_closed = false;
        out.extend(self.refresh_popup(n));
        out
    }

    fn draft_typing(&mut self, n: Network, text: &str) -> Out {
        let now = self.now_ms;
        let enabled = self.settings.whatsapp.send_typing && n == Network::WhatsApp;
        let ns = self.ns_mut(n);
        let Some(chat_id) = ns.open.clone() else {
            return Vec::new();
        };
        let was_empty = ns.draft().is_empty();
        if text.is_empty() {
            ns.drafts.remove(&chat_id);
        } else {
            ns.drafts.insert(chat_id.clone(), text.to_string());
        }
        if !(enabled && was_empty && !text.is_empty())
            || !typing::may_send_composing(ns.typed_at.get(&chat_id).copied(), now)
        {
            return Vec::new();
        }
        ns.typed_at.insert(chat_id.clone(), now);
        ns.composing.insert(chat_id.clone());
        vec![(
            n,
            Command::Typing {
                chat_id,
                active: true,
            },
        )]
    }

    /// The user is at the top of the open chat: ask for the page before the oldest message.
    pub fn older(&mut self, n: Network) -> Out {
        let ns = self.ns_mut(n);
        let Some(chat_id) = ns.open.clone() else {
            return Vec::new();
        };
        let asked = ns.data.begin_older(&chat_id);
        // The top row of the list reads "Loading older messages..." from now on.
        ns.msgs_rev += 1;
        asked.map(|c| (n, c)).into_iter().collect()
    }

    /// The Sign in or Link device button.
    pub fn login(&mut self, n: Network) -> Out {
        vec![(n, Command::Login)]
    }

    /// A command the shell could not hand to its backend (channel closed). A send must not stay
    /// pending for ever: it fails now, with the reason.
    pub fn command_undelivered(&mut self, net: Network, cmd: &Command) {
        const REASON: &str = "Backend stopped: restart chatcli.";
        // An older-history request that never left: the chat must not stay "loading older...".
        if let Command::LoadOlder { chat_id, .. } = cmd {
            let ns = self.ns_mut(net);
            ns.data.older.remove(chat_id);
            ns.msgs_rev += 1;
        }
        if let Command::Send {
            chat_id, client_id, ..
        }
        | Command::SendMedia {
            chat_id, client_id, ..
        }
        | Command::SendVoice {
            chat_id, client_id, ..
        }
        | Command::SendSticker {
            chat_id, client_id, ..
        } = cmd
        {
            self.handle_event(Event::MessageFailed {
                network: net,
                chat_id: chat_id.clone(),
                client_id: client_id.clone(),
                error: REASON.to_string(),
            });
        }
        self.push_notice(net, REASON, true);
    }
}

/// Picks the message the NEW line goes before from the history held now. `batch` is true for an
/// arriving history batch: the first two place it (Teams sends the stored copy first, then what
/// the network answers); later ones never move it.
fn settle_new_line(ns: &mut NetState, chat_id: &str, batch: bool) {
    let Some(line) = ns
        .new_line
        .as_mut()
        .filter(|l| l.batches < NEW_LINE_BATCHES)
    else {
        return;
    };
    line.before = view::first_unread(&ns.data, chat_id, line.unread);
    if batch {
        line.batches += 1;
    }
}

#[cfg(test)]
mod tests {
    use chatcli_core::model::{ChatFlags, ChatSummary, MUTE_FOREVER};
    use chatcli_core::runtime::NoNotifier;

    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const N: Network = Network::WhatsApp;

    fn app() -> GuiApp {
        GuiApp::new(
            Arc::new(Settings::default()),
            None,
            Arc::new(NoNotifier),
            T0,
        )
    }

    fn chat(id: &str, unread: u32) -> ChatSummary {
        ChatSummary {
            id: id.into(),
            title: format!("Chat {id}"),
            unread,
            last_ts: Some(T0),
            ..ChatSummary::blank(N)
        }
    }

    fn incoming(id: &str, chat_id: &str, ts: i64) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            chat_id: chat_id.into(),
            sender: "Alex".into(),
            sender_id: "alex".into(),
            ts,
            text: "hello".into(),
            ..ChatMessage::blank(N)
        }
    }

    /// A WhatsApp tab that is online with one chat `a` holding `unread` unread messages, and a
    /// window that is focused, so a chat opened now can be seen.
    fn online(unread: u32) -> GuiApp {
        let mut a = app();
        a.set_active(N);
        a.handle_event(Event::Status(
            N,
            Status::Online {
                live: true,
                detail: None,
            },
        ));
        a.handle_event(Event::Chats(N, vec![chat("a", unread), chat("b", 0)]));
        a.set_focus(true);
        a
    }

    fn mark_read() -> (Network, Command) {
        (
            N,
            Command::MarkRead {
                chat_id: "a".into(),
            },
        )
    }

    fn open_chat_cmd() -> (Network, Command) {
        (
            N,
            Command::OpenChat {
                chat_id: "a".into(),
            },
        )
    }

    fn has_mark_read(out: &Out) -> bool {
        out.iter()
            .any(|(_, c)| matches!(c, Command::MarkRead { .. }))
    }

    #[test]
    fn a_visible_chat_is_requested_once_and_read_at_once() {
        let mut a = online(2);
        assert!(a.visible(N));
        assert_eq!(a.screen(), "empty");
        let out = a.open_chat(N, "a");
        assert_eq!(out, vec![open_chat_cmd(), mark_read()]);
        assert_eq!(a.screen(), "chat");
        assert_eq!(a.ns(N).data.chats[0].unread, 0);
        // Clicking it again asks for nothing new and has nothing to read.
        assert!(a.open_chat(N, "a").is_empty());
    }

    #[test]
    fn an_unfocused_window_never_marks_read() {
        let mut a = online(2);
        a.set_focus(false);
        assert!(!a.visible(N));
        let out = a.open_chat(N, "a");
        assert_eq!(
            out,
            vec![open_chat_cmd()],
            "the history is asked for, nothing is read"
        );
        assert_eq!(a.ns(N).data.chats[0].unread, 2);
        // Not even after the read timer's time has passed.
        a.tick(T0 + 60_000);
        assert!(a.fire_timers().is_empty());
        assert_eq!(a.next_deadline(), None);
    }

    #[test]
    fn a_minimised_window_never_marks_read() {
        let mut a = online(2);
        a.set_minimized(true);
        assert!(!a.visible(N));
        assert!(!has_mark_read(&a.open_chat(N, "a")));
        a.tick(T0 + 60_000);
        assert!(!has_mark_read(&a.fire_timers()));
        assert_eq!(a.ns(N).data.chats[0].unread, 2);
    }

    #[test]
    fn another_tab_settings_and_the_sign_in_panel_hide_the_conversation() {
        let mut a = online(2);
        a.set_active(Network::Teams);
        assert!(!a.visible(N), "the other network's tab is active");
        assert!(!has_mark_read(&a.open_chat(N, "a")));
        a.set_active(N);
        a.set_settings_open(true);
        assert!(!a.visible(N), "settings are on screen");
        a.set_settings_open(false);
        a.handle_event(Event::Status(N, Status::NeedsLogin { reason: None }));
        assert!(!a.visible(N), "the sign-in panel is on screen");
        assert_eq!(a.screen(), "signin");
        a.handle_event(Event::Status(N, Status::Qr { code: "c".into() }));
        assert!(!a.visible(N));
        assert_eq!(a.ns(N).data.chats[0].unread, 2);
    }

    #[test]
    fn focusing_the_window_reads_the_chat_two_seconds_later() {
        let mut a = online(2);
        a.set_focus(false);
        a.open_chat(N, "a");
        assert_eq!(a.next_deadline(), None, "no timer while it cannot be seen");
        a.tick(T0 + 10_000);
        a.set_focus(true);
        assert_eq!(a.next_deadline(), Some(T0 + 12_000));
        a.tick(T0 + 11_999);
        assert!(a.fire_timers().is_empty(), "not before 2 s");
        a.tick(T0 + 12_000);
        assert_eq!(a.fire_timers(), vec![mark_read()]);
        assert_eq!(a.ns(N).data.chats[0].unread, 0);
        assert_eq!(a.next_deadline(), None);
        a.tick(T0 + 20_000);
        assert!(a.fire_timers().is_empty(), "read once");
    }

    #[test]
    fn losing_focus_before_the_two_seconds_stops_the_read() {
        let mut a = online(2);
        a.set_focus(false);
        a.open_chat(N, "a");
        a.set_focus(true);
        assert!(a.next_deadline().is_some());
        a.tick(T0 + 1_000);
        a.set_focus(false);
        assert_eq!(a.next_deadline(), None);
        a.tick(T0 + 30_000);
        assert!(a.fire_timers().is_empty());
        assert_eq!(a.ns(N).data.chats[0].unread, 2);
    }

    #[test]
    fn a_message_in_the_visible_chat_is_read_but_not_in_an_unfocused_window() {
        let mut a = online(0);
        a.open_chat(N, "a");
        let out = a.handle_event(Event::Message(incoming("m1", "a", T0)));
        assert_eq!(out, vec![mark_read()]);
        a.set_focus(false);
        let out = a.handle_event(Event::Message(incoming("m2", "a", T0 + 1)));
        assert!(out.is_empty(), "nobody saw it");
        // A chat update that carries an unread count is not read either.
        let mut c = chat("a", 1);
        c.last_ts = Some(T0 + 1);
        assert!(a.handle_event(Event::ChatUpdated(c)).is_empty());
        a.tick(T0 + 5_000);
        a.set_focus(true);
        a.tick(T0 + 7_000);
        assert_eq!(a.fire_timers(), vec![mark_read()]);
    }

    #[test]
    fn a_message_of_your_own_or_in_another_chat_reads_nothing() {
        let mut a = online(0);
        a.open_chat(N, "a");
        let mut mine = incoming("m1", "a", T0);
        mine.from_me = true;
        assert!(a.handle_event(Event::Message(mine)).is_empty());
        assert!(a
            .handle_event(Event::Message(incoming("m2", "b", T0)))
            .is_empty());
    }

    #[test]
    fn sending_shows_a_pending_copy_and_sends_it_once() {
        let mut a = online(0);
        a.open_chat(N, "a");
        let out = a.send(N, "  hello\u{1b}[2J there \n");
        let Some((
            n,
            Command::Send {
                chat_id,
                text,
                client_id,
                ..
            },
        )) = out.first().cloned()
        else {
            panic!("a send command: {out:?}");
        };
        assert_eq!(
            (n, chat_id.as_str(), text.as_str()),
            (N, "a", "hello [2J there")
        );
        assert!(client_id.starts_with(&format!("local-{T0}-")));
        let held = &a.ns(N).data.messages["a"];
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].state, MessageState::Pending);
        assert!(held[0].from_me && held[0].id == client_id);
        // The network confirms: the pending copy is replaced, not doubled.
        let mut real = held[0].clone();
        real.id = "net-1".into();
        real.state = MessageState::Sent;
        a.handle_event(Event::MessageConfirmed {
            client_id,
            message: real,
        });
        let held = &a.ns(N).data.messages["a"];
        assert_eq!((held.len(), held[0].id.as_str()), (1, "net-1"));
    }

    #[test]
    fn empty_text_and_no_open_chat_never_send() {
        let mut a = online(0);
        assert!(a.send(N, "hi").is_empty(), "no chat is open");
        a.open_chat(N, "a");
        assert!(a.send(N, "").is_empty());
        assert!(a.send(N, " \n\t ").is_empty());
        assert!(a.ns(N).data.messages.get("a").is_none_or(Vec::is_empty));
    }

    #[test]
    fn a_message_too_long_is_refused_with_the_draft_kept() {
        let mut a = online(0);
        a.open_chat(N, "a");
        a.draft_edited(N, "draft");
        let long = "x".repeat(limits::WHATSAPP_TEXT_MAX_CHARS + 1);
        assert!(a.send(N, &long).is_empty());
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text.starts_with("MESSAGE TOO LONG")));
        assert_eq!(a.ns(N).draft(), "draft");
    }

    #[test]
    fn a_failed_send_shows_why_and_a_dead_backend_fails_it_now() {
        let mut a = online(0);
        a.open_chat(N, "a");
        let out = a.send(N, "hi");
        let (_, cmd) = out[0].clone();
        a.command_undelivered(N, &cmd);
        let m = &a.ns(N).data.messages["a"][0];
        assert!(matches!(&m.state, MessageState::Failed(r) if r.contains("Backend stopped")));
        assert!(a.notice().is_some_and(|n| n.is_error));
        // The backend's own refusal.
        let out = a.send(N, "again");
        let Command::Send { client_id, .. } = out[0].1.clone() else {
            panic!("send");
        };
        a.handle_event(Event::MessageFailed {
            network: N,
            chat_id: "a".into(),
            client_id,
            error: "refused".into(),
        });
        let last = a.ns(N).data.messages["a"].last().unwrap().state.clone();
        assert_eq!(last, MessageState::Failed("refused".into()));
    }

    #[test]
    fn drafts_are_kept_per_chat_and_cleared_by_a_send() {
        let mut a = online(0);
        a.open_chat(N, "a");
        a.draft_edited(N, "half a thought");
        a.open_chat(N, "b");
        assert_eq!(a.ns(N).draft(), "");
        a.draft_edited(N, "other");
        a.open_chat(N, "a");
        assert_eq!(a.ns(N).draft(), "half a thought");
        let before = a.draft_epoch;
        a.send(N, "half a thought");
        assert_eq!(a.ns(N).draft(), "");
        assert!(a.draft_epoch > before, "the box is told to empty");
        a.open_chat(N, "b");
        assert_eq!(a.ns(N).draft(), "other");
    }

    #[test]
    fn composing_goes_out_once_per_five_seconds_and_paused_follows_the_send() {
        let mut a = online(0);
        a.open_chat(N, "a");
        let typing = |active| {
            (
                N,
                Command::Typing {
                    chat_id: "a".into(),
                    active,
                },
            )
        };
        assert_eq!(a.draft_edited(N, "h"), vec![typing(true)]);
        assert!(a.draft_edited(N, "he").is_empty(), "the box was not empty");
        a.draft_edited(N, "");
        a.tick(T0 + 1_000);
        assert!(a.draft_edited(N, "h").is_empty(), "not again inside 5 s");
        a.tick(T0 + 5_000);
        a.draft_edited(N, "");
        assert_eq!(a.draft_edited(N, "h"), vec![typing(true)]);
        let out = a.send(N, "h");
        assert_eq!(out.len(), 2);
        assert_eq!(out[1], typing(false));
        // Teams has no typing indicator.
        let mut t = app();
        t.handle_event(Event::Chats(
            Network::Teams,
            vec![ChatSummary {
                id: "t".into(),
                ..ChatSummary::blank(Network::Teams)
            }],
        ));
        t.set_active(Network::Teams);
        t.open_chat(Network::Teams, "t");
        assert!(t.draft_edited(Network::Teams, "h").is_empty());
    }

    #[test]
    fn older_history_is_asked_for_once_until_it_answers() {
        let mut a = online(0);
        a.open_chat(N, "a");
        assert!(a.older(N).is_empty(), "nothing held to ask from");
        let m = |id: &str, ts: i64| incoming(id, "a", ts);
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: vec![m("m2", 200), m("m3", 300)],
        });
        let out = a.older(N);
        assert_eq!(out.len(), 1);
        assert!(
            matches!(&out[0].1, Command::LoadOlder { before_ts: 200, before_id, .. } if before_id == "m2")
        );
        assert!(a.older(N).is_empty(), "one request at a time");
        a.handle_event(Event::OlderMessages {
            network: N,
            chat_id: "a".into(),
            messages: vec![m("m0", 50), m("m1", 100)],
            at_start: true,
        });
        let ids: Vec<&str> = a.ns(N).data.messages["a"]
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(ids, ["m0", "m1", "m2", "m3"]);
        assert!(a.older(N).is_empty(), "the start was reached");
    }

    #[test]
    fn a_failed_older_request_shows_the_reason_and_may_be_asked_again() {
        let mut a = online(0);
        a.open_chat(N, "a");
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: vec![incoming("m2", "a", 200)],
        });
        assert_eq!(a.older(N).len(), 1);
        a.handle_event(Event::OlderFailed {
            network: N,
            chat_id: "a".into(),
            error: "no network".into(),
        });
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text == "no network"));
        assert_eq!(a.older(N).len(), 1);
    }

    #[test]
    fn the_new_line_goes_before_the_first_unread_message_once_history_arrives() {
        let mut a = online(2);
        a.open_chat(N, "a");
        assert_eq!(a.ns(N).new_before(), None, "no history yet");
        let mut mine = incoming("m2", "a", 2);
        mine.from_me = true;
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: vec![
                incoming("m1", "a", 1),
                mine,
                incoming("m3", "a", 3),
                incoming("m4", "a", 4),
            ],
        });
        assert_eq!(a.ns(N).new_before(), Some("m3"));
        // A message that arrives later does not move it, and the read count going to 0 does not
        // remove it while the chat stays open.
        a.handle_event(Event::Message(incoming("m5", "a", 5)));
        assert_eq!(a.ns(N).new_before(), Some("m3"));
    }

    #[test]
    fn typing_shows_and_a_message_from_the_sender_ends_it() {
        let mut a = online(0);
        a.open_chat(N, "a");
        a.handle_event(Event::Typing {
            network: N,
            chat_id: "a".into(),
            sender: "Alex".into(),
            active: true,
        });
        assert_eq!(view::typing_line(&a.ns(N).data, "a"), "Alex is typing...");
        a.tick(T0 + 11_000);
        assert_eq!(view::typing_line(&a.ns(N).data, "a"), "", "ends after 10 s");
        a.handle_event(Event::Typing {
            network: N,
            chat_id: "a".into(),
            sender: "Alex".into(),
            active: true,
        });
        a.handle_event(Event::Message(incoming("m1", "a", T0)));
        assert_eq!(view::typing_line(&a.ns(N).data, "a"), "");
    }

    #[test]
    fn a_network_that_was_online_and_connects_again_is_reconnecting() {
        let mut a = online(0);
        assert!(!a.ns(N).reconnecting());
        a.handle_event(Event::Status(N, Status::Connecting));
        assert!(a.ns(N).reconnecting());
        a.handle_event(Event::Status(N, Status::NeedsLogin { reason: None }));
        a.handle_event(Event::Status(N, Status::Connecting));
        assert!(!a.ns(N).reconnecting(), "a first connect after signing in");
    }

    #[test]
    fn a_notice_fades_after_six_seconds_and_does_not_repeat_the_status() {
        let mut a = online(0);
        a.handle_event(Event::Notice {
            network: N,
            text: "demo: refreshed".into(),
            is_error: false,
        });
        assert_eq!(a.notice().map(|n| n.text.as_str()), Some("demo: refreshed"));
        assert_eq!(a.notice_deadline(), Some(T0 + NOTICE_TTL_MS));
        assert!(!a.tick(T0 + NOTICE_TTL_MS - 1) || a.notice().is_some());
        assert!(
            a.tick(T0 + NOTICE_TTL_MS),
            "the screen is told when it goes"
        );
        assert!(a.notice().is_none());
        a.handle_event(Event::Status(
            N,
            Status::Error {
                message: "bad".into(),
            },
        ));
        a.handle_event(Event::Notice {
            network: N,
            text: "bad".into(),
            is_error: true,
        });
        assert!(a.notice().is_none(), "the banner already says it");
    }

    #[test]
    fn the_minute_turning_asks_for_a_redraw() {
        let mut a = online(0);
        assert!(!a.tick(T0 + 1_000));
        assert!(a.tick(T0 + 60_000));
    }

    fn toasts(a: &mut GuiApp) -> Vec<Toast> {
        a.queued_toasts()
    }

    #[test]
    fn a_toast_comes_for_a_chat_you_are_not_looking_at() {
        let mut a = online(0);
        a.open_chat(N, "a");
        a.handle_event(Event::Message(incoming("m1", "a", T0)));
        assert!(toasts(&mut a).is_empty(), "you are looking at it");
        a.handle_event(Event::Message(incoming("m2", "b", T0)));
        let t = toasts(&mut a);
        assert_eq!(t.len(), 1);
        assert_eq!(
            (t[0].title.as_str(), t[0].body.as_str()),
            ("Chat b", "Alex: hello")
        );
    }

    #[test]
    fn an_unfocused_or_minimised_window_gets_a_toast_for_the_open_chat() {
        let mut a = online(0);
        a.open_chat(N, "a");
        a.set_focus(false);
        a.handle_event(Event::Message(incoming("m1", "a", T0)));
        assert_eq!(toasts(&mut a).len(), 1);
        let mut a = online(0);
        a.open_chat(N, "a");
        a.set_minimized(true);
        a.handle_event(Event::Message(incoming("m1", "a", T0)));
        assert_eq!(toasts(&mut a).len(), 1);
    }

    #[test]
    fn muted_stale_own_and_disabled_give_no_toast() {
        let mut a = online(0);
        a.set_focus(false);
        let mut muted = chat("m", 0);
        muted.flags = ChatFlags {
            muted_until: Some(MUTE_FOREVER),
            ..ChatFlags::default()
        };
        a.handle_event(Event::ChatUpdated(muted));
        a.handle_event(Event::Message(incoming("x1", "m", T0)));
        a.handle_event(Event::Message(incoming("x2", "b", T0 - 10 * 60_000)));
        let mut own = incoming("x3", "b", T0);
        own.from_me = true;
        a.handle_event(Event::Message(own));
        assert!(toasts(&mut a).is_empty());
        let mut settings = Settings::default();
        settings.notifications.enabled = false;
        let mut off = GuiApp::new(Arc::new(settings), None, Arc::new(NoNotifier), T0);
        off.handle_event(Event::Message(incoming("y1", "b", T0)));
        assert!(toasts(&mut off).is_empty());
    }

    #[test]
    fn a_timed_mute_ends_by_itself_for_the_badge_the_mention_and_the_toasts() {
        let mut a = online(0);
        a.set_focus(false);
        let mut m = chat("m", 3);
        m.mentions = 1;
        m.flags.muted_until = Some(T0 + 30_000);
        a.handle_event(Event::ChatUpdated(m));
        a.handle_event(Event::Message(incoming("x1", "m", T0)));
        assert!(toasts(&mut a).is_empty(), "muted: no toast");
        let tab = |a: &GuiApp| {
            let t = view::tab(&a.ns(N).data, false);
            (t.unread, t.mention)
        };
        assert_eq!(tab(&a), (0, false), "a muted chat's mention does not count");
        assert!(!a.tick(T0 + 10_000), "nothing changed yet");
        assert_eq!(tab(&a), (0, false));
        // Same minute, so only the ending mute can make this tick report a change.
        assert!(a.tick(T0 + 31_000), "the mute ended: redraw");
        assert_eq!(tab(&a), (3, true), "the badge counts again");
        a.handle_event(Event::Message(incoming("x2", "m", T0 + 31_000)));
        assert_eq!(toasts(&mut a).len(), 1, "toasts are back");
        assert!(!a.tick(T0 + 32_000), "and it reports the change once");
    }

    #[test]
    fn toasts_fold_per_chat_and_the_folded_one_comes_when_the_window_ends() {
        let mut a = online(0);
        a.set_focus(false);
        for i in 0..3 {
            a.tick(T0 + i * 1_000);
            a.handle_event(Event::Message(incoming(
                &format!("m{i}"),
                "b",
                T0 + i * 1_000,
            )));
        }
        assert_eq!(toasts(&mut a).len(), 1, "one toast, the rest held");
        assert_eq!(a.next_deadline(), Some(T0 + notify::FOLD_MS));
        a.tick(T0 + notify::FOLD_MS);
        a.fire_timers();
        let t = toasts(&mut a);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].body, "2 new messages");
        assert_eq!(a.next_deadline(), None);
    }

    #[test]
    fn the_sign_in_button_sends_login() {
        let mut a = online(0);
        assert_eq!(a.login(N), vec![(N, Command::Login)]);
    }

    #[test]
    fn the_status_chip_and_tab_follow_events() {
        let mut a = app();
        a.handle_event(Event::Status(
            N,
            Status::NeedsLogin {
                reason: Some("expired".into()),
            },
        ));
        assert_eq!(view::tab(&a.ns(N).data, false).status, "SIGN-IN NEEDED");
        assert_eq!(a.screen(), "empty", "the other network is active");
        a.set_active(N);
        assert_eq!(a.screen(), "signin");
    }

    #[test]
    fn the_hidden_ui_epoch_moves_when_a_chat_opens() {
        let mut a = online(0);
        let (d, p) = (a.draft_epoch, a.pin_epoch);
        a.open_chat(N, "a");
        assert!(a.draft_epoch > d && a.pin_epoch > p);
        let (d, p) = (a.draft_epoch, a.pin_epoch);
        a.open_chat(N, "a");
        assert_eq!(
            (a.draft_epoch, a.pin_epoch),
            (d, p),
            "the same chat again changes nothing"
        );
    }

    #[test]
    fn only_the_newest_arriving_or_sent_message_fades_in_never_a_history_load() {
        let fresh = |a: &GuiApp| a.ns(N).fresh.clone();
        let mut a = online(0);
        a.open_chat(N, "a");
        assert_eq!(fresh(&a), None);
        // A history page is not animated, however many rows it adds.
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: vec![incoming("m1", "a", 1), incoming("m2", "a", 2)],
        });
        assert_eq!(fresh(&a), None);
        // A message that arrives live in the open chat is the one that fades.
        a.handle_event(Event::Message(incoming("m3", "a", 3)));
        assert_eq!(fresh(&a).as_deref(), Some("m3"));
        a.handle_event(Event::Message(incoming("m4", "a", 4)));
        assert_eq!(fresh(&a).as_deref(), Some("m4"), "one at a time");
        // Older messages added above, or a fresh history batch, end it.
        a.handle_event(Event::OlderMessages {
            network: N,
            chat_id: "a".into(),
            messages: vec![incoming("m0", "a", 0)],
            at_start: true,
        });
        assert_eq!(fresh(&a), None);
        // A message in a chat that is not open has no row on screen to fade.
        a.handle_event(Event::Message(incoming("x1", "b", 5)));
        assert_eq!(fresh(&a), None);
        // Your own message shows pending under its local id and fades in too.
        let out = a.send(N, "hi");
        let Some((_, Command::Send { client_id, .. })) = out.first().cloned() else {
            panic!("a send: {out:?}");
        };
        assert_eq!(fresh(&a), Some(client_id));
        // Opening another chat clears it.
        a.open_chat(N, "b");
        assert_eq!(fresh(&a), None);
    }

    fn rev(a: &GuiApp) -> u64 {
        a.ns(N).msgs_rev
    }

    #[test]
    fn the_rows_are_built_again_only_after_something_they_show_changed() {
        let mut a = online(0);
        a.open_chat(N, "a");
        let r = rev(&a);
        a.draft_edited(N, "typing");
        a.tick(T0 + 2_000);
        a.handle_event(Event::Typing {
            network: N,
            chat_id: "a".into(),
            sender: "Alex".into(),
            active: true,
        });
        a.handle_event(Event::ChatUpdated(chat("a", 0)));
        assert_eq!(
            rev(&a),
            r,
            "a key press, a tick and a chat update change no row"
        );
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: vec![incoming("m2", "a", 200)],
        });
        assert!(rev(&a) > r, "a history batch does");
        let r = rev(&a);
        a.send(N, "hi");
        assert!(rev(&a) > r, "so does your own pending message");
        let r = rev(&a);
        a.older(N);
        assert!(rev(&a) > r, "so does the top row turning to Loading");
        let r = rev(&a);
        a.handle_event(Event::Message(incoming("m3", "a", 300)));
        assert!(rev(&a) > r);
        let r = rev(&a);
        a.handle_event(Event::Capabilities {
            network: N,
            caps: chatcli_core::model::Capabilities::all(),
        });
        assert!(
            rev(&a) > r,
            "what the network can do decides each message's buttons"
        );
        // Another network's events do not touch this one's rows.
        let r = rev(&a);
        a.handle_event(Event::Message(ChatMessage {
            chat_id: "t".into(),
            ..ChatMessage::blank(Network::Teams)
        }));
        assert_eq!(rev(&a), r);
    }

    #[test]
    fn the_new_line_is_placed_by_the_first_two_history_batches_and_then_stays() {
        let mut a = online(2);
        a.open_chat(N, "a");
        let batch = |ids: &[&str]| Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: ids
                .iter()
                .enumerate()
                .map(|(i, id)| incoming(id, "a", 10 + i as i64))
                .collect(),
        };
        // Teams sends its stored copy first: two old messages stand in for the unread two.
        a.handle_event(batch(&["old1", "old2"]));
        assert_eq!(a.ns(N).new_before(), Some("old1"));
        // The network's answer has the real unread two at the end: the line moves to them.
        a.handle_event(batch(&["old1", "old2", "new1", "new2"]));
        assert_eq!(a.ns(N).new_before(), Some("new1"));
        // Later batches and live messages never move it again.
        a.handle_event(batch(&["old1", "old2", "new1", "new2", "new3"]));
        assert_eq!(a.ns(N).new_before(), Some("new1"));
    }

    #[test]
    fn the_tab_already_shown_keeps_the_reader_where_it_was() {
        let mut a = online(0);
        a.open_chat(N, "a");
        let (d, p) = (a.draft_epoch, a.pin_epoch);
        a.set_active(N);
        assert_eq!(
            (a.draft_epoch, a.pin_epoch),
            (d, p),
            "no jump to the bottom"
        );
        // From the settings it still brings the conversation back.
        a.set_settings_open(true);
        a.set_active(N);
        assert!(!a.settings_open());
        assert_eq!((a.draft_epoch, a.pin_epoch), (d, p));
        // Another tab does change the pane.
        a.set_active(Network::Teams);
        assert!(a.pin_epoch > p);
    }

    #[test]
    fn a_locked_or_disconnected_session_is_not_looking() {
        let mut a = online(2);
        a.set_away(true);
        assert!(a.is_away() && !a.visible(N));
        assert!(
            !has_mark_read(&a.open_chat(N, "a")),
            "nothing is read for nobody"
        );
        a.handle_event(Event::Message(incoming("m1", "a", T0)));
        assert_eq!(
            toasts(&mut a).len(),
            1,
            "a toast, since nobody saw the message"
        );
        a.tick(T0 + 60_000);
        assert!(!has_mark_read(&a.fire_timers()));
        // Back: the chat on screen is read after the usual two seconds.
        a.set_away(false);
        assert!(a.visible(N));
        assert!(a.next_deadline().is_some());
    }
}
