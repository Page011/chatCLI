//! The keyboard: the terminal app's keymap (`chatcli_client::keymap`, with the user's `[keys]`
//! over it) read in the same places as in the terminal. The chat list, where moving shows a chat
//! without opening it for good; message selection; and the message box, where only the keys that
//! do not edit text are taken, so typing, the cursor keys and the clipboard stay the box's own.
//! Keys only the window has (Ctrl+K, Ctrl+O, the pickers' own keys) stay in the `.slint` files.

use std::collections::HashSet;

use chatcli_client::chats;
use chatcli_client::keymap::{Action, Context, KeyChord, KeyCode, KeyModifiers, Step};
use chatcli_core::model::{Command, Network};
use chatcli_core::settings::{SettingsProblem, Severity};

use super::chatlist::ChatAction;
use super::{idx, GuiApp, MsgAction, Out};
use crate::markup;
use crate::prefs::Page;
use crate::view;

/// Chats a page key moves through the list.
const LIST_PAGE: usize = 10;
/// How far Shift+Left and Shift+Right move the audio that plays.
const SEEK_STEP_MS: i64 = 5_000;
/// Messages a page key moves the selection.
const SELECT_PAGE: isize = 10;

/// Slint's F1 to F24 arrive as these characters (`i-slint-common`'s key table).
const F1: char = '\u{F704}';
const F24: char = '\u{F71B}';

/// A key from the window (the text Slint gives it and the modifiers held) as a chord of the
/// keymap. None for a key the keymap never names: a modifier alone, a media key.
pub fn chord(text: &str, ctrl: bool, alt: bool, shift: bool) -> Option<KeyChord> {
    use slint::platform::Key as K;
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    let named = [
        (K::Return, KeyCode::Enter),
        (K::Escape, KeyCode::Esc),
        (K::Tab, KeyCode::Tab),
        (K::Backtab, KeyCode::BackTab),
        (K::Backspace, KeyCode::Backspace),
        (K::Delete, KeyCode::Delete),
        (K::Insert, KeyCode::Insert),
        (K::UpArrow, KeyCode::Up),
        (K::DownArrow, KeyCode::Down),
        (K::LeftArrow, KeyCode::Left),
        (K::RightArrow, KeyCode::Right),
        (K::Home, KeyCode::Home),
        (K::End, KeyCode::End),
        (K::PageUp, KeyCode::PageUp),
        (K::PageDown, KeyCode::PageDown),
    ];
    let code = if let Some((_, code)) = named.iter().find(|(k, _)| char::from(*k) == c) {
        *code
    } else if (F1..=F24).contains(&c) {
        KeyCode::F(u8::try_from(c as u32 - F1 as u32 + 1).ok()?)
    } else if c.is_control() || ('\u{F700}'..='\u{F8FF}').contains(&c) {
        return None;
    } else {
        KeyCode::Char(c)
    };
    let mut mods = KeyModifiers::NONE;
    for (on, m) in [
        (ctrl, KeyModifiers::CONTROL),
        (alt, KeyModifiers::ALT),
        (shift, KeyModifiers::SHIFT),
    ] {
        if on {
            mods |= m;
        }
    }
    Some(KeyChord::new(code, mods))
}

/// The keymap context a part of the window reads keys in.
pub fn context(name: &str) -> Option<Context> {
    match name {
        "list" => Some(Context::List),
        "select" => Some(Context::Select),
        "composer" => Some(Context::Composer),
        _ => None,
    }
}

/// One line of the Keys page: the keys and what they do. A heading has no keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyLine {
    pub keys: String,
    pub what: String,
}

/// One section of the Keys page: the context, its heading, and (action, what it does) lines.
type Section = (Context, &'static str, &'static [(Action, &'static str)]);

/// What the Keys page lists from the keymap, per context, in the window's words. Only what the
/// window does: a key of the terminal app with no window meaning is left out.
const PAGE: &[Section] = &[
    (
        Context::List,
        "Chat list",
        &[
            (
                Action::Up,
                "Previous chat (shown; counts as read after 2 seconds)",
            ),
            (Action::Down, "Next chat"),
            (Action::Top, "First chat"),
            (Action::Bottom, "Last chat"),
            (Action::PageUp, "Ten chats up"),
            (Action::PageDown, "Ten chats down"),
            (
                Action::Accept,
                "Open the chat and select its newest message",
            ),
            (Action::Compose, "Open the chat and go to the message box"),
            (Action::Back, "Close the chat"),
            (Action::NextUnread, "Next chat with unread messages"),
            (Action::PrevUnread, "Previous chat with unread messages"),
            (Action::MarkRead, "Mark the chat read"),
            (Action::Pin, "Pin or unpin the chat"),
            (Action::Mute, "Mute or unmute the chat"),
            (Action::Hide, "Hide the chat, or show it again"),
            (Action::ShowHidden, "Show or hide the chats you hid"),
            (Action::Refresh, "Ask the network for a fresh chat list"),
            (Action::FilterStart, "Find a chat"),
        ],
    ),
    (
        Context::Select,
        "Selected message",
        &[
            (Action::Up, "Older message"),
            (Action::Down, "Newer message"),
            (Action::PageUp, "Ten messages older"),
            (Action::PageDown, "Ten messages newer"),
            (Action::Top, "Oldest message loaded"),
            (Action::Bottom, "Newest message"),
            (Action::Back, "Back to the chat list"),
            (Action::Compose, "Back to the message box"),
            (Action::Reply, "Reply"),
            (Action::React, "React"),
            (Action::Edit, "Edit (yours)"),
            (Action::Delete, "Delete (yours), after a question"),
            (Action::Copy, "Copy the text"),
            (Action::OpenMedia, "Open the attachment"),
            (Action::PlayAudio, "Play or pause the audio"),
            (Action::SeekBack, "Back 5 seconds in the audio"),
            (Action::SeekForward, "On 5 seconds in the audio"),
            (Action::OpenLink, "Open the link, after a question"),
            (Action::SearchChat, "Search saved messages"),
        ],
    ),
    (
        Context::Composer,
        "Message box",
        &[
            (
                Action::Back,
                "Drop the reply or edit; then select the newest message; with none, the chat list",
            ),
            (Action::EmojiPicker, "Emoji picker (inserts at the cursor)"),
        ],
    ),
    (
        Context::Common,
        "Everywhere",
        &[
            (Action::NextNetwork, "Next network"),
            (Action::PrevNetwork, "Previous network"),
            (Action::GotoNetwork1, "First network"),
            (Action::GotoNetwork2, "Second network"),
            (Action::CommandBar, "Find a chat or run a command"),
            (
                Action::Search,
                "Search every saved message, or the open chat (Tab switches); Enter jumps to the chosen one",
            ),
            (Action::Settings, "Open or close settings"),
            (Action::ZoomIn, "Zoom in (larger text and controls)"),
            (Action::ZoomOut, "Zoom out"),
            (Action::ZoomReset, "Zoom back to 100%"),
            (Action::Help, "This page"),
        ],
    ),
];

/// Keys of the window itself, not in the keymap.
const WINDOW_KEYS: &[(&str, &str)] = &[
    ("Ctrl+K", "Find a chat or run a command"),
    ("Enter", "Send, or save an edit"),
    ("Shift+Enter", "A new line in the message box"),
    ("Up", "In an empty message box: select the newest message"),
    (
        "@",
        "In a group: mention a member (Up / Down, Tab or Enter picks, Esc closes)",
    ),
    (
        ":",
        "In the message box: emoji by name, two letters or more",
    ),
    ("Ctrl+O", "Attach files"),
    ("Ctrl+S", "Save the Teams boxes"),
    ("Right-click", "Chat menu: pin, mute, hide, mark as read"),
];

/// The one notice for the bindings the keymap refused: the problem itself when there is one,
/// a count and where to read them when there are more (each notice replaces the one before).
pub(super) fn refused_notice(problems: &[SettingsProblem]) -> Option<(String, bool)> {
    let is_error = problems.iter().any(|p| p.severity == Severity::Error);
    match problems {
        [] => None,
        [p] => Some((p.text(), is_error)),
        many => Some((
            format!(
                "{} key bindings in settings.toml were not used. `chatcli settings check` lists them.",
                many.len()
            ),
            is_error,
        )),
    }
}

/// A place the chat list's keys can stop.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Stop {
    Chat(String),
    Head(view::Section),
}

impl GuiApp {
    /// The keyboard is on the chat list.
    pub fn list_keys(&self) -> bool {
        self.list_keys
    }

    /// A click took the keyboard from the chat list (into the message box, say).
    pub fn keys_left(&mut self) {
        self.list_keys = false;
    }

    /// Moves the keyboard to the chat list or away from it; the window follows the focus token.
    pub(super) fn set_list_keys(&mut self, on: bool) {
        if self.list_keys != on {
            self.list_keys = on;
            self.focus_epoch += 1;
        }
    }

    /// A key pressed where `ctx` reads keys. Some: the keymap names it and it was done (the
    /// window takes the key). None: the window does what it does with it (types it, moves the
    /// cursor, or a window key such as Ctrl+K).
    pub fn key(&mut self, ctx: Context, chord: KeyChord) -> Option<Out> {
        let held = self.held.take().filter(|(c, _)| *c == ctx).map(|(_, k)| k);
        match self.keys.step(ctx, held, chord) {
            Step::Action(a) => self.run_key(a, ctx),
            Step::Pending => {
                self.held = Some((ctx, chord));
                Some(Vec::new())
            }
            Step::Cancel => Some(Vec::new()),
            // A zoom key this pane unbinds stays unbound: the window must not zoom instead.
            Step::Unbound if self.keys.unbinds(ctx, chord) && self.zoom_of(chord).is_some() => {
                Some(Vec::new())
            }
            Step::Unbound => None,
        }
    }

    fn run_key(&mut self, action: Action, ctx: Context) -> Option<Out> {
        let n = self.active;
        let all = Network::ALL;
        let to = match action {
            Action::NextNetwork => Some(all[(idx(n) + 1) % all.len()]),
            Action::PrevNetwork => Some(all[(idx(n) + all.len() - 1) % all.len()]),
            Action::GotoNetwork1 => Some(all[0]),
            Action::GotoNetwork2 => all.get(1).copied(),
            _ => None,
        };
        if let Some(to) = to {
            self.set_active(to);
            return Some(Vec::new());
        }
        match action {
            Action::Help => {
                self.set_page(Page::Keys);
                self.set_settings_open(true);
            }
            Action::Settings => {
                let open = self.settings_open;
                self.set_settings_open(!open);
            }
            Action::Search => self.find_open(),
            Action::CommandBar => self.switcher_show(),
            Action::ZoomIn | Action::ZoomOut | Action::ZoomReset => {
                return Some(self.zoom_key(action))
            }
            _ => {
                return match ctx {
                    // The sign-in panel: Enter there is the window's sign-in key.
                    Context::List if !self.ns(n).data.panel() => self.list_key(n, action),
                    Context::Select => self.select_key(n, action),
                    Context::Composer => self.composer_key(n, action),
                    _ => None,
                };
            }
        }
        Some(Vec::new())
    }

    /// A key of the window as a whole, which no pane took: Some when it is a zoom key. Zoom works
    /// in every pane, the settings and the sign-in too.
    pub fn window_key(&mut self, chord: KeyChord) -> Option<Out> {
        let action = self.zoom_of(chord)?;
        Some(self.zoom_key(action))
    }

    /// The zoom action `chord` has for the window as a whole, if any.
    fn zoom_of(&self, chord: KeyChord) -> Option<Action> {
        self.keys
            .lookup(Context::Panel, chord)
            .filter(|a| matches!(a, Action::ZoomIn | Action::ZoomOut | Action::ZoomReset))
    }

    /// Where the list's keys can stop, in the order the list shows them: every chat, and in the
    /// sections the heading of each folded one (it has no chat to land on, so the heading is the
    /// only way to open it from the keyboard). The heading of an open section is a stop only
    /// while the keys are on it, so Up and Down move on from where they are.
    fn list_stops(&self, n: Network) -> Vec<Stop> {
        let shown = self.shown_chats(n);
        let Some(sections) = self.sections() else {
            return shown.iter().map(|c| Stop::Chat(c.id.clone())).collect();
        };
        view::sectioned(&shown, &sections)
            .into_iter()
            .flat_map(|(s, chats)| {
                if sections.folded.contains(&s) {
                    vec![Stop::Head(s)]
                } else {
                    let head = (sections.cursor == Some(s)).then_some(Stop::Head(s));
                    head.into_iter()
                        .chain(chats.iter().map(|c| Stop::Chat(c.id.clone())))
                        .collect()
                }
            })
            .collect()
    }

    /// The chats of `n` in list order, as the list shows them.
    fn list_ids(&self, n: Network) -> Vec<String> {
        self.list_stops(n)
            .into_iter()
            .filter_map(|s| match s {
                Stop::Chat(id) => Some(id),
                Stop::Head(_) => None,
            })
            .collect()
    }

    /// Where the keys are now among `stops`: on a heading, on the open chat, or on the heading
    /// of the folded section that holds the open chat.
    fn stop_now(&self, n: Network, stops: &[Stop]) -> Option<usize> {
        let find = |want: &Stop| stops.iter().position(|s| s == want);
        if let Some(s) = self.heading_cursor() {
            if let Some(at) = find(&Stop::Head(s)) {
                return Some(at);
            }
        }
        let ns = self.ns(n);
        let open = ns.open.as_deref()?;
        find(&Stop::Chat(open.to_string())).or_else(|| {
            let held = ns.data.chats.iter().find(|c| c.id == open)?;
            self.sections()?;
            find(&Stop::Head(view::Section::of(held)))
        })
    }

    /// Why `n` / `N` found no chat to go to. A muted chat is never gone to; an unmuted chat with
    /// unread messages can still be out of reach, under a folded section or outside the list (a
    /// filter, or a hidden chat). The first reason that holds is said.
    fn no_unread_reason(&self, n: Network) -> &'static str {
        let shown = self.shown_chats(n);
        let listed: HashSet<&str> = shown.iter().map(|c| c.id.as_str()).collect();
        let folded: HashSet<&str> = self.sections().map_or_else(HashSet::new, |sections| {
            view::sectioned(&shown, &sections)
                .into_iter()
                .filter(|(s, _)| sections.folded.contains(s))
                .flat_map(|(_, chats)| chats)
                .map(|c| c.id.as_str())
                .collect()
        });
        let (mut in_fold, mut outside, mut muted) = (false, false, false);
        for c in self.ns(n).data.chats.iter().filter(|c| c.unread > 0) {
            if chats::is_muted(c, self.now_ms) {
                muted = true;
            } else if folded.contains(c.id.as_str()) {
                in_fold = true;
            } else if !listed.contains(c.id.as_str()) {
                outside = true;
            }
        }
        if in_fold {
            "Unread chats are in a folded section."
        } else if outside {
            "No unread chats in this list."
        } else if muted {
            "Only muted chats have unread messages."
        } else {
            "No unread chats."
        }
    }

    fn list_key(&mut self, n: Network, action: Action) -> Option<Out> {
        let stops = self.list_stops(n);
        let open = self.ns(n).open.clone();
        let at = self.stop_now(n, &stops);
        let last = stops.len().checked_sub(1);
        let to = match action {
            Action::Up => at.map_or(Some(0), |i| Some(i.saturating_sub(1))),
            Action::Down => at.map_or(Some(0), |i| Some(i + 1)),
            Action::PageUp => at.map_or(Some(0), |i| Some(i.saturating_sub(LIST_PAGE))),
            Action::PageDown => at.map_or(Some(0), |i| Some(i + LIST_PAGE)),
            // An open section's heading can lead the stops while the keys are on it: skip it.
            Action::Top => Some(usize::from(stops.first().is_some_and(
                |s| matches!(s, Stop::Head(h) if self.sections().is_some_and(|x| !x.folded.contains(h))),
            ))),
            Action::Bottom => last,
            Action::NextUnread | Action::PrevUnread => {
                let ids = self.list_ids(n);
                let at_id = open
                    .as_deref()
                    .and_then(|o| ids.iter().position(|i| i == o));
                let to = self.unread_after(n, &ids, at_id, action == Action::NextUnread);
                if to.is_none() {
                    // As in the terminal: say why nothing moved.
                    let words = self.no_unread_reason(n);
                    self.push_notice(n, words, false);
                }
                to.and_then(|t| stops.iter().position(|s| *s == Stop::Chat(ids[t].clone())))
            }
            _ => return self.list_verb(n, action, open),
        };
        // An empty list, or no unread chat: the key is still the list's, and does nothing.
        match to.zip(last).map(|(t, l)| stops[t.min(l)].clone()) {
            Some(Stop::Chat(id)) => Some(self.show_chat(n, &id, false)),
            Some(Stop::Head(s)) => {
                self.list_cursor = Some(s);
                Some(Vec::new())
            }
            None => Some(Vec::new()),
        }
    }

    /// The next (or previous) chat with unread messages after `at`, round the end of the list.
    /// Muted chats are skipped, as in the terminal: you muted them to stop being told.
    fn unread_after(
        &self,
        n: Network,
        ids: &[String],
        at: Option<usize>,
        forward: bool,
    ) -> Option<usize> {
        let unread = |id: &String| {
            self.ns(n)
                .data
                .chats
                .iter()
                .any(|c| &c.id == id && c.unread > 0 && !chats::is_muted(c, self.now_ms))
        };
        let len = ids.len();
        let start = at.unwrap_or(if forward { len.saturating_sub(1) } else { 0 });
        (1..=len)
            .map(|step| {
                if forward {
                    (start + step) % len
                } else {
                    (start + len * step - step) % len
                }
            })
            .find(|&i| unread(&ids[i]))
    }

    /// The list's keys that act on the chat shown, not move to another one.
    fn list_verb(&mut self, n: Network, action: Action, open: Option<String>) -> Option<Out> {
        let chat_flag = |action| match action {
            Action::MarkRead => Some(ChatAction::MarkRead),
            Action::Pin => Some(ChatAction::Pin),
            Action::Mute => Some(ChatAction::Mute),
            Action::Hide => Some(ChatAction::Hide),
            _ => None,
        };
        let head = self.heading_cursor();
        match action {
            // Enter on a section's heading folds it or opens it.
            Action::Accept if head.is_some() => {
                if let Some(s) = head {
                    self.fold_toggle(s);
                }
                Some(Vec::new())
            }
            Action::Accept | Action::Compose => {
                let id = open.or_else(|| self.list_ids(n).into_iter().next())?;
                let out = self.open_chat(n, &id);
                if action == Action::Accept {
                    // Nothing to select yet (the history is on its way): the message box.
                    self.select_newest(n);
                }
                Some(out)
            }
            Action::Back => {
                open?;
                self.close_chat(n);
                Some(Vec::new())
            }
            Action::Refresh => Some(vec![(n, Command::Refresh)]),
            Action::ShowHidden => {
                self.show_hidden = !self.show_hidden;
                Some(Vec::new())
            }
            Action::FilterStart => {
                self.switcher_show();
                Some(Vec::new())
            }
            a => {
                let flag = chat_flag(a)?;
                Some(self.chat_action(n, &open?, flag))
            }
        }
    }

    /// Esc in the chat list: the pane empties, nothing is pending for the chat.
    pub(crate) fn close_chat(&mut self, n: Network) {
        let ns = self.ns_mut(n);
        if ns.open.take().is_some() {
            ns.reader.close();
            ns.sel_msg = None;
            ns.new_line = None;
            ns.fresh = None;
            ns.msgs_rev += 1;
            self.popup = None;
            self.draft_epoch += 1;
        }
    }

    fn select_key(&mut self, n: Network, action: Action) -> Option<Out> {
        let id = self.selected(n)?.to_string();
        let msg_action = match action {
            Action::Reply => Some(MsgAction::Reply),
            Action::React => Some(MsgAction::React),
            Action::Edit => Some(MsgAction::Edit),
            Action::Delete => Some(MsgAction::Delete),
            Action::Copy => Some(MsgAction::Copy),
            _ => None,
        };
        if let Some(a) = msg_action {
            return Some(self.message_action(n, &id, a));
        }
        match action {
            Action::Up => self.select_step(n, -1),
            Action::Down => self.select_step(n, 1),
            Action::PageUp => self.select_step(n, -SELECT_PAGE),
            Action::PageDown => self.select_step(n, SELECT_PAGE),
            Action::Top => self.select_oldest(n),
            Action::Bottom => {
                self.select_newest(n);
            }
            Action::Back => {
                self.select_clear(n);
                self.set_list_keys(true);
            }
            Action::Compose => self.select_clear(n),
            Action::OpenMedia => return Some(self.file_clicked(n, &id, 0)),
            Action::PlayAudio => return Some(self.audio_toggle_selected(n)),
            Action::SeekBack => self.audio_nudge(n, &id, -SEEK_STEP_MS),
            Action::SeekForward => self.audio_nudge(n, &id, SEEK_STEP_MS),
            Action::OpenLink => {
                let url = self
                    .message(n, &id)
                    .and_then(|m| markup::urls(&m.text).into_iter().next());
                match url {
                    Some(url) => self.ask_link(&url),
                    None => self.push_notice(n, "No link in this message.", false),
                }
            }
            Action::SearchChat => self.find_open(),
            Action::CancelReply => {
                self.cancel_target(n);
            }
            _ => return None,
        }
        Some(Vec::new())
    }

    fn composer_key(&mut self, n: Network, action: Action) -> Option<Out> {
        match action {
            // A reply or edit goes first; then the newest message; with none, the chat list.
            // A chosen file stays: it has its own remove button.
            Action::Back => {
                if !self.cancel_target(n) && !self.select_newest(n) {
                    self.set_list_keys(true);
                }
            }
            Action::CancelReply => {
                self.cancel_target(n);
            }
            Action::EmojiPicker => self.compose_emoji(n),
            _ => return None,
        }
        Some(Vec::new())
    }

    /// The Keys page: the keymap's keys for what the window does, then the window's own keys.
    pub fn key_lines(&self) -> Vec<KeyLine> {
        let mut out = Vec::new();
        for (ctx, heading, actions) in PAGE {
            out.push(KeyLine {
                keys: String::new(),
                what: (*heading).to_string(),
            });
            for (action, what) in *actions {
                let keys = self.keys.keys_for(*ctx, *action);
                if !keys.is_empty() {
                    out.push(KeyLine {
                        keys: keys.join(" / "),
                        what: (*what).to_string(),
                    });
                }
            }
        }
        out.push(KeyLine {
            keys: String::new(),
            what: "Window".to_string(),
        });
        out.extend(WINDOW_KEYS.iter().map(|(keys, what)| KeyLine {
            keys: (*keys).to_string(),
            what: (*what).to_string(),
        }));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chatcli_client::keymap::parse_key;
    use chatcli_core::model::{Capabilities, ChatMessage, ChatSummary, Event, Status};
    use chatcli_core::runtime::NoNotifier;
    use chatcli_core::settings::Settings;
    use chatcli_core::store::Store;
    use std::sync::Arc;

    const T0: i64 = 1_800_000_000_000;
    const N: Network = Network::Teams;

    fn chat(id: &str, unread: u32) -> ChatSummary {
        ChatSummary {
            id: id.into(),
            title: format!("Chat {id}"),
            unread,
            last_ts: Some(T0),
            ..ChatSummary::blank(N)
        }
    }

    fn msg(id: &str, ts: i64) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            chat_id: "a".into(),
            sender: "Alex".into(),
            sender_id: "alex".into(),
            ts,
            text: format!("text {id}"),
            ..ChatMessage::blank(N)
        }
    }

    /// A focused window, Teams online with every capability, chats a, b (2 unread) and c, and
    /// two messages held in a. Nothing open.
    fn app() -> GuiApp {
        app_with(Settings::default())
    }

    fn app_with(settings: Settings) -> GuiApp {
        let mut a = GuiApp::new(
            Arc::new(settings),
            Some(Store::open_in_memory().unwrap()),
            Arc::new(NoNotifier),
            T0,
        );
        a.set_active(N);
        a.handle_event(Event::Status(
            N,
            Status::Online {
                live: true,
                detail: None,
            },
        ));
        a.handle_event(Event::Capabilities {
            network: N,
            caps: Capabilities::all(),
        });
        a.handle_event(Event::Chats(
            N,
            vec![chat("a", 0), chat("b", 2), chat("c", 0)],
        ));
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: vec![msg("m1", T0 - 2), msg("m2", T0 - 1)],
        });
        a.set_focus(true);
        a
    }

    fn press(a: &mut GuiApp, ctx: Context, key: &str) -> Option<Out> {
        a.key(ctx, parse_key(key).expect("key"))
    }

    fn open(a: &GuiApp) -> Option<&str> {
        a.ns(N).open.as_deref()
    }

    fn marks_read(out: &Out) -> bool {
        out.iter()
            .any(|(_, c)| matches!(c, Command::MarkRead { .. }))
    }

    #[test]
    fn slint_keys_become_the_keymaps_chords() {
        use slint::platform::Key as K;
        let s = |k: K| String::from(char::from(k));
        assert_eq!(
            chord(&s(K::UpArrow), false, false, false),
            parse_key("up").ok()
        );
        assert_eq!(
            chord(&s(K::Escape), false, false, false),
            parse_key("esc").ok()
        );
        assert_eq!(
            chord(&s(K::Tab), false, false, true),
            parse_key("shift+tab").ok()
        );
        assert_eq!(chord(&s(K::F1), false, false, false), parse_key("f1").ok());
        assert_eq!(
            chord(&s(K::F24), false, false, false),
            parse_key("f24").ok()
        );
        assert_eq!(
            chord(&s(K::PageDown), false, false, false),
            parse_key("pgdn").ok()
        );
        // Slint sends a capital with Shift held: the same key as `G` in settings.toml.
        assert_eq!(chord("G", false, false, true), parse_key("G").ok());
        assert_eq!(chord("k", true, false, false), parse_key("ctrl+k").ok());
        assert_eq!(chord("K", true, false, false), parse_key("ctrl+k").ok());
        assert_eq!(chord(" ", false, false, false), parse_key("space").ok());
        // A modifier alone, and text longer than one character, are no chord.
        assert_eq!(chord(&s(K::Shift), false, false, true), None);
        assert_eq!(chord("ab", false, false, false), None);
        assert_eq!(chord("", false, false, false), None);
    }

    #[test]
    fn moving_in_the_list_shows_a_chat_without_reading_it_and_enter_reads_it() {
        let mut a = app();
        assert!(a.list_keys());
        // Nothing open: j shows the first chat.
        let out = press(&mut a, Context::List, "j").expect("taken");
        assert_eq!(open(&a), Some("a"));
        assert!(out.is_empty());
        let out = press(&mut a, Context::List, "j").expect("taken");
        assert_eq!(open(&a), Some("b"));
        assert!(!marks_read(&out), "a preview is not a read");
        assert!(a.list_keys());
        // Enter opens it for good: read at once, keys leave the list.
        let out = press(&mut a, Context::List, "enter").expect("taken");
        assert!(marks_read(&out));
        assert!(!a.list_keys());
    }

    #[test]
    fn the_list_stops_at_its_ends_and_g_and_capital_g_jump() {
        let mut a = app();
        press(&mut a, Context::List, "G");
        assert_eq!(open(&a), Some("c"));
        press(&mut a, Context::List, "j");
        assert_eq!(open(&a), Some("c"));
        press(&mut a, Context::List, "g");
        assert_eq!(open(&a), Some("a"));
        press(&mut a, Context::List, "k");
        assert_eq!(open(&a), Some("a"));
    }

    #[test]
    fn n_goes_to_the_next_unread_chat_round_the_end() {
        let mut a = app();
        press(&mut a, Context::List, "G");
        press(&mut a, Context::List, "n");
        assert_eq!(open(&a), Some("b"));
        press(&mut a, Context::List, "N");
        assert_eq!(open(&a), Some("b"), "b is the only unread chat");
        // A muted chat is skipped, as in the terminal, and the notice says why nothing moved.
        press(&mut a, Context::List, "g");
        let b = a
            .ns_mut(N)
            .data
            .chats
            .iter_mut()
            .find(|c| c.id == "b")
            .unwrap();
        b.flags.muted_until = Some(chatcli_core::model::MUTE_FOREVER);
        press(&mut a, Context::List, "n");
        assert_ne!(open(&a), Some("b"));
        assert_eq!(
            a.notice().map(|n| n.text.clone()).as_deref(),
            Some("Only muted chats have unread messages.")
        );
        let b = a
            .ns_mut(N)
            .data
            .chats
            .iter_mut()
            .find(|c| c.id == "b")
            .unwrap();
        b.unread = 0;
        press(&mut a, Context::List, "n");
        assert_eq!(
            a.notice().map(|n| n.text.clone()).as_deref(),
            Some("No unread chats.")
        );
    }

    #[test]
    fn n_with_unread_folded_says_it_is_folded() {
        let mut s = Settings::default();
        s.gui.chat_sections = true;
        s.gui.folded_sections = vec!["unread".into()];
        let mut a = app_with(s);
        press(&mut a, Context::List, "n");
        assert_ne!(open(&a), Some("b"));
        assert_eq!(
            a.notice().map(|n| n.text.clone()).as_deref(),
            Some("Unread chats are in a folded section.")
        );
        assert_eq!(a.settings().gui.folded_sections, ["unread".to_string()]);
        a.ns_mut(N)
            .data
            .chats
            .iter_mut()
            .find(|c| c.id == "b")
            .unwrap()
            .flags
            .muted_until = Some(chatcli_core::model::MUTE_FOREVER);
        press(&mut a, Context::List, "n");
        assert_eq!(
            a.notice().map(|n| n.text.clone()).as_deref(),
            Some("Only muted chats have unread messages.")
        );
    }

    #[test]
    fn n_with_a_filter_names_only_the_chats_the_list_shows() {
        let mut a = app();
        // c is a group with nothing unread; b, the only unread chat, is not a group.
        a.ns_mut(N)
            .data
            .chats
            .iter_mut()
            .find(|c| c.id == "c")
            .unwrap()
            .kind = chatcli_core::model::ChatKind::Group;
        a.set_list_filter(view::ListFilter::Groups);
        press(&mut a, Context::List, "n");
        assert_ne!(open(&a), Some("b"), "b is not in the list");
        assert_eq!(
            a.notice().map(|n| n.text.clone()).as_deref(),
            Some("No unread chats in this list.")
        );
        // b read, and a muted unread group in the list: that is why nothing moved.
        for c in &mut a.ns_mut(N).data.chats {
            match c.id.as_str() {
                "b" => c.unread = 0,
                "c" => {
                    c.unread = 1;
                    c.flags.muted_until = Some(chatcli_core::model::MUTE_FOREVER);
                }
                _ => {}
            }
        }
        press(&mut a, Context::List, "n");
        assert_eq!(
            a.notice().map(|n| n.text.clone()).as_deref(),
            Some("Only muted chats have unread messages.")
        );
    }

    #[test]
    fn i_opens_the_box_and_esc_walks_back_to_the_list() {
        let mut a = app();
        press(&mut a, Context::List, "i");
        assert_eq!(open(&a), Some("a"));
        assert!(!a.list_keys());
        assert_eq!(a.selected(N), None);
        // Esc in the box: the newest message.
        press(&mut a, Context::Composer, "esc").expect("taken");
        assert_eq!(a.selected(N), Some("m2"));
        // k moves up, Esc goes back to the list.
        press(&mut a, Context::Select, "k");
        assert_eq!(a.selected(N), Some("m1"));
        press(&mut a, Context::Select, "esc").expect("taken");
        assert_eq!(a.selected(N), None);
        assert!(a.list_keys());
        // Esc in the list closes the chat.
        press(&mut a, Context::List, "esc").expect("taken");
        assert_eq!(open(&a), None);
    }

    #[test]
    fn enter_in_the_list_selects_the_newest_message_and_i_leaves_it_for_the_box() {
        let mut a = app();
        press(&mut a, Context::List, "enter");
        assert_eq!(a.selected(N), Some("m2"));
        press(&mut a, Context::Select, "i");
        assert_eq!(a.selected(N), None);
        assert!(!a.list_keys());
    }

    #[test]
    fn typing_and_editing_keys_stay_with_the_message_box() {
        let mut a = app();
        press(&mut a, Context::List, "i");
        for k in [
            "j",
            "k",
            "g",
            "G",
            "i",
            "?",
            ":",
            "/",
            "left",
            "ctrl+w",
            "backspace",
            "enter",
        ] {
            assert_eq!(press(&mut a, Context::Composer, k), None, "{k}");
        }
        assert_eq!(a.selected(N), None);
    }

    #[test]
    fn up_and_down_in_the_box_are_left_to_the_text_field() {
        // Guard: the shared keymap gives Up and Down a meaning in the message box (for the
        // terminal app); the window app's text field moves between rows itself.
        let mut a = app();
        press(&mut a, Context::List, "i");
        for k in ["up", "down"] {
            assert_eq!(press(&mut a, Context::Composer, k), None, "{k}");
        }
        assert_eq!(a.selected(N), None);
    }

    #[test]
    fn esc_in_the_box_drops_a_reply_before_anything_else() {
        let mut a = app();
        press(&mut a, Context::List, "enter");
        press(&mut a, Context::Select, "r").expect("taken");
        assert_eq!(a.target_bar(N).0, "reply");
        press(&mut a, Context::Composer, "esc");
        assert_eq!(a.target_bar(N).0, "");
        assert_eq!(a.selected(N), None);
    }

    #[test]
    fn tab_switches_network_and_an_empty_tab_gives_the_keys_to_its_list() {
        let mut a = app();
        press(&mut a, Context::List, "i");
        assert!(!a.list_keys());
        press(&mut a, Context::Composer, "tab").expect("taken");
        assert_eq!(a.active(), Network::WhatsApp);
        assert!(a.list_keys());
    }

    #[test]
    fn user_bindings_apply_in_the_window_too() {
        let report = chatcli_core::settings::parse(
            "[keys.list]\nx = \"down\"\n",
            std::path::Path::new("settings.toml"),
        );
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        let mut a = app();
        a.keys = chatcli_client::keymap::Keymap::build(&report.settings.keys).0;
        press(&mut a, Context::List, "x");
        assert_eq!(open(&a), Some("a"));
    }

    #[test]
    fn a_preview_joins_recent_chats_and_asks_for_members_only_once_opened() {
        let mut a = app();
        a.handle_event(Event::Chats(
            N,
            vec![
                chat("a", 0),
                ChatSummary {
                    kind: chatcli_core::model::ChatKind::Group,
                    ..chat("g", 0)
                },
            ],
        ));
        a.set_panel_open(true);
        let asks = |out: &Out| {
            out.iter()
                .filter(|(_, c)| matches!(c, Command::LoadMembers { .. }))
                .count()
        };
        press(&mut a, Context::List, "j");
        let out = press(&mut a, Context::List, "j").expect("taken");
        assert_eq!(open(&a), Some("g"));
        assert_eq!(asks(&out), 0, "a preview asks for no members");
        assert!(a.recent_chats.is_empty(), "a preview is not a recent chat");
        // Opening the previewed chat for good does both.
        let out = press(&mut a, Context::List, "i").expect("taken");
        assert_eq!(asks(&out), 1);
        assert_eq!(a.recent_chats.first(), Some(&(N, "g".to_string())));
    }

    #[test]
    fn reply_or_edit_from_the_mouse_gives_the_box_the_keys() {
        let mut a = app();
        press(&mut a, Context::List, "j");
        assert!(a.list_keys());
        a.message_action(N, "m2", MsgAction::Reply);
        assert!(!a.list_keys());
    }

    #[test]
    fn refused_bindings_make_one_notice() {
        let report = chatcli_core::settings::parse(
            "[keys.list]\nx = \"nope\"\ny = \"nada\"\n",
            std::path::Path::new("settings.toml"),
        );
        let refused = chatcli_client::keymap::Keymap::build(&report.settings.keys).1;
        assert_eq!(refused.len(), 2, "{refused:?}");
        let (text, _) = refused_notice(&refused).expect("a notice");
        assert!(text.starts_with("2 key bindings"), "{text}");
        let (one, _) = refused_notice(&refused[..1]).expect("a notice");
        assert_eq!(one, refused[0].text());
        assert_eq!(refused_notice(&[]), None);
    }

    fn zoom(a: &GuiApp) -> u16 {
        a.settings().gui.zoom
    }

    #[test]
    fn the_zoom_keys_step_and_reset_in_every_pane() {
        for ctx in [Context::List, Context::Composer] {
            let mut a = app();
            for (key, want) in [
                ("ctrl++", 110),
                ("ctrl+=", 120),
                ("ctrl+-", 110),
                ("ctrl+0", 100),
                ("ctrl+-", 90),
            ] {
                press(&mut a, ctx, key).expect("taken");
                assert_eq!(zoom(&a), want, "{ctx:?} {key}");
            }
        }
        // A message is selected: the keys still reach the zoom.
        let mut a = app();
        press(&mut a, Context::List, "enter");
        assert_eq!(a.selected(N), Some("m2"));
        press(&mut a, Context::Select, "ctrl++").expect("taken");
        assert_eq!(zoom(&a), 110);
        assert_eq!(a.selected(N), Some("m2"), "the selection stays");
        // A key no pane took (the settings page, the sign-in): the window's own handler.
        let chord = |k: &str| parse_key(k).expect("key");
        assert!(a.window_key(chord("ctrl+=")).is_some());
        assert_eq!(zoom(&a), 120);
        assert!(a.window_key(chord("ctrl+0")).is_some());
        assert_eq!(zoom(&a), 100);
        assert!(a.window_key(chord("j")).is_none(), "only the zoom keys");
        assert!(a.window_key(chord("ctrl+k")).is_none());
    }

    #[test]
    fn the_zoom_stops_at_80_and_200_and_a_key_says_where_it_is() {
        let mut a = app();
        for _ in 0..20 {
            press(&mut a, Context::List, "ctrl++");
        }
        assert_eq!(zoom(&a), 200);
        assert_eq!(a.notice().map(|n| n.text.as_str()), Some("Zoom 200%"));
        for _ in 0..20 {
            press(&mut a, Context::List, "ctrl+-");
        }
        assert_eq!(zoom(&a), 80);
        press(&mut a, Context::List, "ctrl+0");
        assert_eq!(a.notice().map(|n| n.text.as_str()), Some("Zoom 100%"));
        press(&mut a, Context::List, "ctrl++");
        let n = a.notice().expect("a notice");
        assert_eq!((n.text.as_str(), n.is_error), ("Zoom 110%", false));
    }

    #[test]
    fn the_zoom_keys_can_be_rebound_and_taken_away() {
        let report = chatcli_core::settings::parse(
            "[keys.common]
\"alt+z\" = \"zoom_in\"
\"ctrl+0\" = \"unbound\"
",
            std::path::Path::new("settings.toml"),
        );
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        let mut a = app_with(report.settings);
        press(&mut a, Context::List, "alt+z").expect("taken");
        assert_eq!(zoom(&a), 110);
        assert!(a.window_key(parse_key("alt+z").unwrap()).is_some());
        assert_eq!(zoom(&a), 120);
        // Ctrl+0 is unbound: nothing resets, and the window leaves the key alone.
        assert_eq!(press(&mut a, Context::List, "ctrl+0"), None);
        assert!(a.window_key(parse_key("ctrl+0").unwrap()).is_none());
        assert_eq!(zoom(&a), 120);
    }

    #[test]
    fn a_zoom_key_unbound_in_one_pane_does_not_zoom_from_there() {
        let report = chatcli_core::settings::parse(
            "[keys.list]
\"ctrl+=\" = \"unbound\"
",
            std::path::Path::new("settings.toml"),
        );
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        let mut a = app_with(report.settings);
        // The list takes the key and does nothing, so the window's own handler never sees it.
        press(&mut a, Context::List, "ctrl+=").expect("taken");
        assert_eq!(zoom(&a), 100);
        // Elsewhere the key still zooms.
        press(&mut a, Context::Composer, "ctrl+=").expect("taken");
        assert_eq!(zoom(&a), 110);
        assert!(a.window_key(parse_key("ctrl+=").unwrap()).is_some());
        assert_eq!(zoom(&a), 120);
    }

    #[test]
    fn a_zoom_that_cannot_be_saved_keeps_the_error_in_view() {
        let mut a = app();
        // The settings file would sit under a file, not a folder, so the write fails.
        let blocker =
            std::env::temp_dir().join(format!("chatcli-zoom-save-{}", std::process::id()));
        std::fs::write(&blocker, b"").expect("a file");
        a.files.settings = Some(blocker.join("settings.toml"));
        press(&mut a, Context::List, "ctrl++").expect("taken");
        assert_eq!(zoom(&a), 110, "the zoom still applies for this run");
        let n = a.notice().expect("a notice");
        assert!(n.is_error, "the failed save stays in view: {}", n.text);
        let _ = std::fs::remove_file(&blocker);
    }

    #[test]
    fn the_keys_page_lists_the_zoom_keys() {
        let lines = app().key_lines();
        let line = |what: &str| {
            lines
                .iter()
                .find(|l| l.what == what)
                .map(|l| l.keys.clone())
        };
        assert_eq!(
            line("Zoom in (larger text and controls)").as_deref(),
            Some("Ctrl++ / Ctrl+=")
        );
        assert_eq!(line("Zoom out").as_deref(), Some("Ctrl+-"));
        assert_eq!(line("Zoom back to 100%").as_deref(), Some("Ctrl+0"));
    }

    #[test]
    fn the_keys_page_lists_keys_from_the_keymap() {
        let a = app();
        let lines = a.key_lines();
        let line = |what: &str| {
            lines
                .iter()
                .find(|l| l.what == what)
                .map(|l| l.keys.clone())
        };
        assert_eq!(line("Next chat").as_deref(), Some("Down / j"));
        assert_eq!(
            line("Back to the chat list").as_deref(),
            Some("Esc / h / Left")
        );
        assert!(lines
            .iter()
            .any(|l| l.keys.is_empty() && l.what == "Chat list"));
    }
}
