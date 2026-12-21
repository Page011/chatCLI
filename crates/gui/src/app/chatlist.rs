//! What you can do to a chat from the list and from the quick switcher: pin, mute, hide, mark
//! read, jump to one on either network, run a command. The terminal app's flags and wording
//! (`crates/tui/src/app/everyday.rs`) in plain state.

use chatcli_client::chats;
use chatcli_core::model::{
    ChatFlag, ChatSummary, Command, MuteLength, Network, Status, MUTE_FOREVER,
};
use chatcli_core::settings::GuiTheme;

use super::{GuiApp, Out, Prompt};
use crate::prefs;
use crate::switcher::{self, Action, Cmd, Entry};
use crate::view::{self, ListFilter, SwitchItem};

/// The rows of the chat menu: (action word, label).
pub type MenuRows = Vec<(&'static str, &'static str)>;

/// A chat action of the right-click menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatAction {
    Pin,
    /// The mute row: Unmute when muted, else the choice of lengths (or Always at once where
    /// the network offers nothing else).
    Mute,
    /// One of the lengths of that choice.
    MuteFor(MuteLength),
    Hide,
    MarkRead,
}

impl ChatAction {
    pub fn from_word(word: &str) -> Option<ChatAction> {
        match word {
            "pin" => Some(ChatAction::Pin),
            "mute" => Some(ChatAction::Mute),
            "hide" => Some(ChatAction::Hide),
            "read" => Some(ChatAction::MarkRead),
            w => MuteLength::from_word(w).map(ChatAction::MuteFor),
        }
    }
}

/// The menu while it is open: which chat (and which message of it, for a message's "more"
/// button), and where the pointer was.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ChatMenu {
    pub network: Network,
    pub chat_id: String,
    pub message: Option<String>,
    /// The chat list's own menu (the header's), not a chat's.
    pub list: bool,
    /// The chat's mute row was chosen: the rows are the lengths to mute for.
    pub mute_choice: bool,
    pub x: f32,
    pub y: f32,
}

/// The quick switcher while it is open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SwitcherState {
    pub query: String,
    pub sel: usize,
}

/// Most chats remembered as recently opened.
const RECENT_CHATS_MAX: usize = 8;

impl GuiApp {
    fn chat(&self, n: Network, id: &str) -> Option<&ChatSummary> {
        self.ns(n).data.chats.iter().find(|c| c.id == id)
    }

    // ---- the right-click menu ----

    pub fn menu_open(&mut self, n: Network, chat_id: &str, x: f32, y: f32) {
        if self.chat(n, chat_id).is_some() {
            self.switcher = None;
            self.picker = None;
            self.menu = Some(ChatMenu {
                network: n,
                chat_id: chat_id.to_string(),
                message: None,
                list: false,
                mute_choice: false,
                x,
                y,
            });
        }
    }

    pub fn menu_close(&mut self) {
        self.menu = None;
    }

    /// The header's menu of the chat list, for the active network.
    pub fn list_menu_open(&mut self, x: f32, y: f32) {
        self.switcher = None;
        self.picker = None;
        self.menu = Some(ChatMenu {
            network: self.active,
            chat_id: String::new(),
            message: None,
            list: true,
            mute_choice: false,
            x,
            y,
        });
    }

    /// The chip chosen under "Find a chat".
    pub fn list_filter(&self) -> ListFilter {
        self.list_filter
    }

    /// How the list is grouped: None for the plain list (`chat_sections` off).
    pub fn sections(&self) -> Option<view::Sections> {
        self.settings.gui.chat_sections.then(|| view::Sections {
            stay: self
                .section_stay
                .as_ref()
                .filter(|(n, ..)| *n == self.active)
                .map(|(_, id, s)| (id.clone(), *s)),
            ..view::Sections::of(&self.settings.gui.folded_sections, self.list_cursor)
        })
    }

    /// The heading the keys are on, by its name; None when they are on a chat.
    pub fn list_cursor_key(&self) -> Option<&'static str> {
        self.heading_cursor().map(view::Section::key)
    }

    /// The heading the keys are on, only while that heading is drawn: a filter, the hidden
    /// chats, another network or a chat update can leave its section empty.
    pub(super) fn heading_cursor(&self) -> Option<view::Section> {
        let sections = self.sections()?;
        let s = self.list_cursor?;
        view::sectioned(&self.shown_chats(self.active), &sections)
            .iter()
            .any(|(h, _)| *h == s)
            .then_some(s)
    }

    /// The chats of `n` the list shows, in its order: the hidden ones only when they are shown,
    /// and only those the filter keeps.
    pub(super) fn shown_chats(&self, n: Network) -> Vec<&ChatSummary> {
        let ns = self.ns(n);
        view::listed(&ns.data, self.show_hidden)
            .filter(|c| self.list_filter.keeps(c, ns.open.as_deref()))
            .collect()
    }

    /// A click on a section's heading: it folds or opens, and the keys are on it (Enter does
    /// the same again).
    pub fn section_toggled(&mut self, key: &str) {
        let Some(s) = view::Section::from_key(key) else {
            return;
        };
        self.fold_toggle(s);
        self.list_cursor = Some(s);
        self.set_list_keys(true);
    }

    pub(super) fn fold_toggle(&mut self, s: view::Section) {
        let mut folded = self.settings.gui.folded_sections.clone();
        match folded.iter().position(|f| f == s.key()) {
            Some(at) => {
                folded.remove(at);
            }
            None => folded.push(s.key().to_string()),
        }
        let (new, edits) = prefs::change_folded_sections(&self.settings, folded);
        self.apply_settings(new);
        self.save_edits(&edits);
    }

    /// A chip click. The open chat is not touched: it stays open, and shown under Unread.
    pub fn set_list_filter(&mut self, f: ListFilter) {
        self.list_filter = f;
    }

    /// The number on the Unread chip: chats of the active network with unread messages or a
    /// mention.
    pub fn unread_chats(&self) -> usize {
        view::unread_chats(&self.ns(self.active).data, self.show_hidden)
    }

    /// What the list says when the chosen chip leaves nothing; empty when it left rows, or
    /// when the chip is All.
    pub fn list_empty_text(&self) -> &'static str {
        let ns = self.ns(self.active);
        let any = view::listed(&ns.data, self.show_hidden)
            .any(|c| self.list_filter.keeps(c, ns.open.as_deref()));
        if any {
            ""
        } else {
            self.list_filter.empty_text()
        }
    }

    /// Chats of `n` with unread messages: what "Mark all as read" marks.
    fn unread_ids(&self, n: Network) -> Vec<String> {
        self.ns(n)
            .data
            .chats
            .iter()
            .filter(|c| c.unread > 0)
            .map(|c| c.id.clone())
            .collect()
    }

    /// "Mark all as read" asks first, with the count.
    pub(super) fn ask_mark_all_read(&mut self, n: Network) {
        if !self.unread_ids(n).is_empty() {
            self.prompt = Some(Prompt::MarkAllRead(n));
        }
    }

    /// The question's words: how many chats, counted as the list stands now.
    pub(super) fn mark_all_read_count(&self, n: Network) -> usize {
        self.unread_ids(n).len()
    }

    /// The yes: the same mark one chat's "Mark as read" sends, one per unread chat and none
    /// for a read one. Whether read receipts go out is the backend's setting, as for one chat.
    pub(super) fn mark_all_read(&mut self, n: Network) -> Out {
        let ids = self.unread_ids(n);
        ids.iter()
            .map(|id| (n, self.ns_mut(n).data.mark_read(id)))
            .collect()
    }

    /// The menu's place and rows: (action word, label). A row exists only when the network can
    /// do it (pin, mute and hide are whatever the backend reported; mark as read needs unread
    /// messages). Labels flip with the chat's state: Pin / Unpin, Mute / Unmute, Hide / Unhide.
    pub fn menu_view(&self) -> Option<(f32, f32, MenuRows)> {
        let m = self.menu.as_ref()?;
        if m.list {
            return Some((m.x, m.y, vec![("readall", "Mark all as read")]));
        }
        if let Some(id) = &m.message {
            return Some((m.x, m.y, self.message_menu_rows(m.network, id)));
        }
        let c = self.chat(m.network, &m.chat_id)?;
        let caps = self.ns(m.network).data.caps;
        if m.mute_choice {
            let rows = MuteLength::offered(&caps)
                .into_iter()
                .map(|l| (l.word(), l.label()))
                .collect();
            return Some((m.x, m.y, rows));
        }
        let muted = chats::is_muted(c, self.now_ms);
        let mut rows = Vec::new();
        if c.unread > 0 {
            rows.push(("read", "Mark as read"));
        }
        if caps.pin {
            rows.push(("pin", if c.flags.pinned { "Unpin" } else { "Pin" }));
        }
        if caps.mute {
            rows.push(("mute", if muted { "Unmute" } else { "Mute" }));
        }
        if caps.hide {
            rows.push(("hide", if c.flags.hidden { "Unhide" } else { "Hide" }));
        }
        Some((m.x, m.y, rows))
    }

    /// The line above a chat's menu rows: when its mute ends ("Muted until Tue 14:00"), so the
    /// end can be read before choosing Unmute. Empty for other menus and for a mute for good.
    pub fn menu_note(&self) -> String {
        let Some(m) = self
            .menu
            .as_ref()
            .filter(|m| !m.list && m.message.is_none())
        else {
            return String::new();
        };
        if m.mute_choice {
            return String::new();
        }
        let now = self.now_ms;
        match self.chat(m.network, &m.chat_id) {
            Some(c) if chatcli_client::chats::is_muted(c, now) => match c.flags.muted_until {
                Some(until) if until != chatcli_core::model::MUTE_FOREVER => {
                    self.clock().mute_note(until, self.fmt())
                }
                _ => String::new(),
            },
            _ => String::new(),
        }
    }

    /// A menu row. Pin, mute and hide ask the backend to flip the flag: the list changes when
    /// the backend answers with the chat, so what is shown is what was stored. Mark as read is
    /// an explicit ask, so it does not wait for the chat to be on screen.
    pub fn chat_action(&mut self, n: Network, chat_id: &str, action: ChatAction) -> Out {
        // A mute choice opens where the menu was (or near the list, from a key).
        let (x, y) = self.menu.take().map_or((24.0, 96.0), |m| (m.x, m.y));
        let now = self.now_ms;
        let Some(c) = self.chat(n, chat_id).cloned() else {
            return Vec::new();
        };
        let caps = self.ns(n).data.caps;
        let flag = |flag, on| {
            vec![(
                n,
                Command::SetChatFlag {
                    chat_id: c.id.clone(),
                    flag,
                    on,
                },
            )]
        };
        match action {
            ChatAction::Pin if caps.pin => flag(ChatFlag::Pinned, !c.flags.pinned),
            ChatAction::Mute if caps.mute && chats::is_muted(&c, now) => {
                flag(ChatFlag::Muted, false)
            }
            ChatAction::Mute if caps.mute && caps.mute_until => {
                self.menu = Some(ChatMenu {
                    network: n,
                    chat_id: c.id.clone(),
                    message: None,
                    list: false,
                    mute_choice: true,
                    x,
                    y,
                });
                Vec::new()
            }
            ChatAction::Mute if caps.mute => flag(ChatFlag::Muted, true),
            ChatAction::MuteFor(len) if caps.mute && MuteLength::offered(&caps).contains(&len) => {
                match len.until(now) {
                    MUTE_FOREVER => flag(ChatFlag::Muted, true),
                    until => vec![(
                        n,
                        Command::MuteChat {
                            chat_id: c.id.clone(),
                            until,
                        },
                    )],
                }
            }
            ChatAction::Hide if caps.hide => {
                if !c.flags.hidden {
                    self.push_notice(
                        n,
                        "Chat hidden. Ctrl+K, Show hidden chats, brings it back.",
                        false,
                    );
                }
                flag(ChatFlag::Hidden, !c.flags.hidden)
            }
            ChatAction::MarkRead if c.unread > 0 => {
                vec![(n, self.ns_mut(n).data.mark_read(chat_id))]
            }
            _ => Vec::new(),
        }
    }

    // ---- the quick switcher ----

    pub fn switcher_open(&self) -> bool {
        self.switcher.is_some()
    }

    pub fn switcher_show(&mut self) {
        self.menu = None;
        self.picker = None;
        self.find = None;
        self.popup = None;
        self.switcher = Some(SwitcherState::default());
    }

    pub fn switcher_close(&mut self) {
        if self.switcher.take().is_some() {
            self.focus_epoch += 1;
        }
    }

    pub fn switcher_query(&mut self, text: &str) {
        if let Some(s) = self.switcher.as_mut() {
            s.query = text.to_string();
            s.sel = 0;
        }
    }

    /// The chosen row (an index into `switcher_entries`).
    pub fn switcher_sel(&self) -> usize {
        self.switcher.as_ref().map_or(0, |s| s.sel)
    }

    /// Up or Down, wrapping at both ends.
    pub fn switcher_step(&mut self, delta: isize) {
        let len = self.switcher_entries().len();
        if let Some(s) = self.switcher.as_mut() {
            s.sel = if len == 0 {
                0
            } else {
                (s.sel as isize + delta).rem_euclid(len as isize) as usize
            };
        }
    }

    /// The commands that apply now, in the order they are listed when nothing is typed.
    pub(super) fn commands(&self) -> Vec<Cmd> {
        let mut out = vec![Cmd {
            action: Action::Settings,
            name: "Open settings".to_string(),
            aliases: &["prefs", "options", "config"],
            doc: "theme, layout, notifications and more",
        }];
        out.push(Cmd {
            action: Action::SwitchTheme,
            name: if self.dark {
                "Switch to light theme".to_string()
            } else {
                "Switch to dark theme".to_string()
            },
            aliases: &["colours", "colors", "dark", "light"],
            doc: "dark or light colours",
        });
        out.push(Cmd {
            action: Action::Refresh,
            name: "Refresh chat list".to_string(),
            aliases: &["reload"],
            doc: "reload the chat list",
        });
        if self.ns(self.active).open.is_some() && !self.ns(self.active).data.panel() {
            out.push(Cmd {
                action: Action::SidePanel,
                name: if self.panel_open() {
                    "Hide side panel".to_string()
                } else {
                    "Show side panel".to_string()
                },
                aliases: &["details", "members", "media", "docs", "links"],
                doc: "members, media, docs and links of this chat",
            });
        }
        for n in Network::ALL {
            let signed_out = matches!(self.ns(n).data.status, Status::NeedsLogin { .. });
            let busy = matches!(
                self.ns(n).data.status,
                Status::LoggingIn | Status::Qr { .. }
            );
            if signed_out {
                out.push(Cmd {
                    action: Action::SignIn(n),
                    name: match n {
                        Network::Teams => "Sign in to Teams".to_string(),
                        Network::WhatsApp => "Link WhatsApp".to_string(),
                    },
                    aliases: &["login"],
                    doc: "sign in",
                });
            } else if !busy {
                out.push(Cmd {
                    action: Action::SignOut(n),
                    name: format!("Sign out of {}", n.label()),
                    aliases: &["logout"],
                    doc: "sign out, after a question",
                });
            }
        }
        out.push(Cmd {
            action: Action::ShowHidden,
            name: if self.show_hidden {
                "Hide hidden chats".to_string()
            } else {
                "Show hidden chats".to_string()
            },
            aliases: &["unhide"],
            doc: "the chats you hid",
        });
        out
    }

    /// The rows the switcher lists for what is typed. Hidden chats count only while they are
    /// shown in the list.
    pub fn switcher_entries(&self) -> Vec<Entry> {
        let Some(s) = self.switcher.as_ref() else {
            return Vec::new();
        };
        let chats: Vec<&ChatSummary> = Network::ALL
            .iter()
            .flat_map(|n| self.ns(*n).data.chats.iter())
            .filter(|c| self.show_hidden || !c.flags.hidden)
            .collect();
        switcher::search(&s.query, &chats, &self.recent_chats, &self.commands())
    }

    /// The rows the switcher draws: headings, the chats with their avatar and last message, the
    /// commands, and the chosen row marked.
    pub fn switcher_rows(&self) -> Vec<SwitchItem> {
        let entries = self.switcher_entries();
        let sel = self.switcher_sel();
        let clock = self.clock();
        let fmt = self.fmt();
        switcher::rows(&entries)
            .into_iter()
            .map(|row| match row {
                switcher::Row::Heading(h) => SwitchItem {
                    kind: "heading",
                    index: -1,
                    title: h.to_string(),
                    bold: None,
                    detail: String::new(),
                    time: String::new(),
                    initials: String::new(),
                    tint: (0, 0, 0),
                    keys: "",
                    net: None,
                    person: String::new(),
                    photo: false,
                    selected: false,
                },
                switcher::Row::Entry(i) => match &entries[i] {
                    Entry::Chat {
                        network,
                        id,
                        title,
                        bold,
                    } => {
                        let chat = self.chat(*network, id);
                        let ns = self.ns(*network);
                        let person =
                            chat.map_or_else(String::new, |c| view::direct_person(c, &ns.data));
                        SwitchItem {
                            photo: !person.is_empty() && ns.media.photos.get(&person).is_some(),
                            person,
                            net: Some(*network),
                            keys: "",
                            kind: "chat",
                            index: i as i32,
                            title: title.clone(),
                            bold: *bold,
                            detail: format!(
                                "{}  {}",
                                network.label(),
                                chat.map_or_else(String::new, view::preview_line)
                            ),
                            time: chat
                                .and_then(|c| c.last_ts)
                                .map_or_else(String::new, |t| clock.list_time(t, fmt)),
                            initials: view::initials(title),
                            tint: view::tint(id),
                            selected: i == sel,
                        }
                    }
                    Entry::Command { name, bold, action } => SwitchItem {
                        kind: "command",
                        index: i as i32,
                        title: name.clone(),
                        bold: *bold,
                        detail: String::new(),
                        time: String::new(),
                        initials: String::new(),
                        tint: (0, 0, 0),
                        // Settings is the one command with a key of its own.
                        keys: if *action == Action::Settings {
                            "F2"
                        } else {
                            ""
                        },
                        net: None,
                        person: String::new(),
                        photo: false,
                        selected: i == sel,
                    },
                },
            })
            .collect()
    }

    /// A click on row `index`.
    pub fn switcher_pick(&mut self, index: usize) -> Out {
        if let Some(s) = self.switcher.as_mut() {
            s.sel = index;
        }
        self.switcher_accept()
    }

    /// A menu row, by its action word, on the chat the menu is open on.
    pub fn menu_pick(&mut self, word: &str) -> Out {
        let Some(m) = self.menu.clone() else {
            return Vec::new();
        };
        if m.list {
            self.menu = None;
            if word == "readall" {
                self.ask_mark_all_read(m.network);
            }
            return Vec::new();
        }
        if let Some(id) = &m.message {
            return self.message_menu_pick(m.network, id, word);
        }
        match ChatAction::from_word(word) {
            Some(a) => self.chat_action(m.network, &m.chat_id, a),
            None => Vec::new(),
        }
    }

    /// Enter on the chosen row. A chat opens (on the other network too: its tab comes
    /// forward); a command runs.
    pub fn switcher_accept(&mut self) -> Out {
        let entries = self.switcher_entries();
        let Some(entry) = entries.get(self.switcher_sel()).cloned() else {
            return Vec::new();
        };
        self.switcher_close();
        match entry {
            Entry::Chat { network, id, .. } => {
                self.set_active(network);
                self.open_chat(network, &id)
            }
            Entry::Command { action, .. } => self.run_command(action),
        }
    }

    fn run_command(&mut self, action: Action) -> Out {
        match action {
            Action::Settings => {
                self.set_settings_open(true);
                Vec::new()
            }
            Action::SwitchTheme => {
                let to = if self.dark { "Light" } else { "Dark" };
                self.set_pref(prefs::Id::Theme.key(), to)
            }
            Action::Refresh => {
                let n = self.active;
                vec![(n, Command::Refresh)]
            }
            Action::SignIn(n) => {
                self.set_active(n);
                self.login(n)
            }
            Action::SignOut(n) => {
                self.prompt = Some(Prompt::SignOut(n));
                Vec::new()
            }
            Action::ShowHidden => {
                self.show_hidden = !self.show_hidden;
                Vec::new()
            }
            Action::SidePanel => {
                let n = self.active;
                self.panel_toggle(n)
            }
        }
    }

    pub fn show_hidden(&self) -> bool {
        self.show_hidden
    }

    /// The chat opened, for the switcher's "recent" list: newest first, once each.
    pub(super) fn remember_chat(&mut self, n: Network, id: &str) {
        self.recent_chats
            .retain(|(rn, rid)| !(*rn == n && rid == id));
        self.recent_chats.insert(0, (n, id.to_string()));
        self.recent_chats.truncate(RECENT_CHATS_MAX);
    }

    /// Whether the window is on dark colours now (the setting, or the system's when the
    /// setting follows it). The window reports it; "Switch theme" goes the other way.
    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
    }

    /// The setting the theme follows.
    pub fn gui_theme(&self) -> GuiTheme {
        self.settings.gui.theme
    }
}

#[cfg(test)]
mod tests {
    use chatcli_core::model::{Capabilities, ChatFlags, Event, MUTE_FOREVER};
    use chatcli_core::runtime::NoNotifier;
    use chatcli_core::settings::Settings;
    use std::sync::Arc;

    use super::*;

    const T0: i64 = 1_800_000_000_000;

    fn chat(n: Network, id: &str, title: &str, unread: u32, ts: i64) -> ChatSummary {
        ChatSummary {
            id: id.into(),
            title: title.into(),
            unread,
            last_ts: Some(ts),
            ..ChatSummary::blank(n)
        }
    }

    fn online(a: &mut GuiApp, n: Network, chats: Vec<ChatSummary>) {
        a.handle_event(Event::Status(
            n,
            Status::Online {
                live: true,
                detail: None,
            },
        ));
        a.handle_event(Event::Capabilities {
            network: n,
            // Teams cannot end a mute by itself, WhatsApp can.
            caps: Capabilities {
                mute_until: n == Network::WhatsApp,
                ..Capabilities::all()
            },
        });
        a.handle_event(Event::Chats(n, chats));
    }

    fn app() -> GuiApp {
        let mut a = GuiApp::new(
            Arc::new(Settings::default()),
            None,
            Arc::new(NoNotifier),
            T0,
        );
        online(
            &mut a,
            Network::Teams,
            vec![
                chat(Network::Teams, "t1", "Alex Example", 2, T0 - 10),
                chat(Network::Teams, "t2", "Sam Sample", 0, T0 - 20),
            ],
        );
        online(
            &mut a,
            Network::WhatsApp,
            vec![chat(Network::WhatsApp, "w1", "Max Mustermann", 0, T0 - 5)],
        );
        a.set_active(Network::Teams);
        a.set_focus(true);
        a
    }

    fn flag_cmd(out: &Out) -> Option<(ChatFlag, bool)> {
        match out.first() {
            Some((_, Command::SetChatFlag { flag, on, .. })) => Some((*flag, *on)),
            _ => None,
        }
    }

    #[test]
    fn pin_mute_and_hide_ask_the_backend_to_flip_the_flag_and_say_which_way() {
        let mut a = app();
        let t = Network::Teams;
        assert_eq!(
            flag_cmd(&a.chat_action(t, "t1", ChatAction::Pin)),
            Some((ChatFlag::Pinned, true))
        );
        assert_eq!(
            flag_cmd(&a.chat_action(t, "t1", ChatAction::Mute)),
            Some((ChatFlag::Muted, true))
        );
        assert_eq!(
            flag_cmd(&a.chat_action(t, "t1", ChatAction::Hide)),
            Some((ChatFlag::Hidden, true))
        );
        // Already pinned, muted and hidden: the same rows undo them.
        let mut c = chat(t, "t1", "Alex Example", 2, T0);
        c.flags = ChatFlags {
            pinned: true,
            muted_until: Some(MUTE_FOREVER),
            hidden: true,
        };
        a.handle_event(Event::ChatUpdated(c));
        assert_eq!(
            flag_cmd(&a.chat_action(t, "t1", ChatAction::Pin)),
            Some((ChatFlag::Pinned, false))
        );
        assert_eq!(
            flag_cmd(&a.chat_action(t, "t1", ChatAction::Mute)),
            Some((ChatFlag::Muted, false))
        );
        assert_eq!(
            flag_cmd(&a.chat_action(t, "t1", ChatAction::Hide)),
            Some((ChatFlag::Hidden, false))
        );
        assert!(a.chat_action(t, "nope", ChatAction::Pin).is_empty());
    }

    fn menu_words(a: &GuiApp) -> Vec<(&'static str, &'static str)> {
        a.menu_view().expect("a menu").2
    }

    #[test]
    fn mute_asks_for_a_length_and_each_length_sets_its_end() {
        let mut a = app();
        let w = Network::WhatsApp;
        a.menu_open(w, "w1", 10.0, 20.0);
        assert!(menu_words(&a).contains(&("mute", "Mute")));
        assert!(
            a.menu_pick("mute").is_empty(),
            "the choice is not a command"
        );
        let (x, y, rows) = a.menu_view().expect("the choice stays open");
        assert_eq!((x, y), (10.0, 20.0), "where the menu was");
        assert_eq!(
            rows,
            vec![
                ("mute8h", "8 hours"),
                ("mute1w", "1 week"),
                ("mutealways", "Always")
            ]
        );
        assert_eq!(a.menu_label(), "Mute for");
        let until = |out: Out| match out.as_slice() {
            [(_, Command::MuteChat { chat_id, until })] if chat_id == "w1" => Some(*until),
            _ => None,
        };
        assert_eq!(until(a.menu_pick("mute8h")), Some(T0 + 8 * 3_600_000));
        assert!(a.menu_view().is_none(), "a choice closes the menu");
        a.menu_open(w, "w1", 0.0, 0.0);
        a.menu_pick("mute");
        assert_eq!(until(a.menu_pick("mute1w")), Some(T0 + 7 * 86_400_000));
        a.menu_open(w, "w1", 0.0, 0.0);
        a.menu_pick("mute");
        assert_eq!(
            flag_cmd(&a.menu_pick("mutealways")),
            Some((ChatFlag::Muted, true))
        );
        // A key (no menu open) opens the same choice.
        assert!(a.chat_action(w, "w1", ChatAction::Mute).is_empty());
        assert_eq!(menu_words(&a).len(), 3);
    }

    #[test]
    fn unmute_is_one_click_and_clears_a_timed_mute() {
        let mut a = app();
        let w = Network::WhatsApp;
        let mut c = chat(w, "w1", "Max Mustermann", 0, T0);
        c.flags.muted_until = Some(T0 + 1_000);
        a.handle_event(Event::ChatUpdated(c));
        a.menu_open(w, "w1", 0.0, 0.0);
        assert!(menu_words(&a).contains(&("mute", "Unmute")));
        assert!(
            a.menu_note().starts_with("Muted until "),
            "the menu says when it ends: {:?}",
            a.menu_note()
        );
        assert_eq!(
            flag_cmd(&a.menu_pick("mute")),
            Some((ChatFlag::Muted, false))
        );
        // Muted for good: no end to show.
        let mut c = chat(w, "w1", "Max Mustermann", 0, T0);
        c.flags.muted_until = Some(MUTE_FOREVER);
        a.handle_event(Event::ChatUpdated(c));
        a.menu_open(w, "w1", 0.0, 0.0);
        assert_eq!(a.menu_note(), "");
    }

    #[test]
    fn teams_offers_only_always_and_it_is_one_click() {
        let mut a = app();
        let t = Network::Teams;
        assert_eq!(
            MuteLength::offered(&a.ns(t).data.caps),
            [MuteLength::Always]
        );
        a.menu_open(t, "t2", 0.0, 0.0);
        assert!(menu_words(&a).contains(&("mute", "Mute")));
        assert_eq!(
            flag_cmd(&a.menu_pick("mute")),
            Some((ChatFlag::Muted, true)),
            "no choice to make"
        );
        assert!(
            a.chat_action(t, "t2", ChatAction::MuteFor(MuteLength::Hours8))
                .is_empty(),
            "a length the network cannot do is not sent"
        );
    }

    #[test]
    fn a_muted_row_says_until_when() {
        let mut a = app();
        let w = Network::WhatsApp;
        let mut c = chat(w, "w1", "Max Mustermann", 0, T0);
        c.flags.muted_until = Some(MUTE_FOREVER);
        a.handle_event(Event::ChatUpdated(c.clone()));
        let note = |a: &GuiApp| {
            view::chat_items(
                &a.ns(w).data,
                &a.clock(),
                a.fmt(),
                false,
                &crate::pics::NetMedia::default(),
            )
            .into_iter()
            .find(|i| i.id == "w1")
            .map(|i| i.muted_note)
        };
        assert_eq!(note(&a).as_deref(), Some("Muted"));
        c.flags.muted_until = Some(T0 + 3_600_000);
        a.handle_event(Event::ChatUpdated(c));
        assert!(note(&a).is_some_and(|n| n.starts_with("Muted until ")));
        a.tick(T0 + 3_600_000);
        assert_eq!(note(&a).as_deref(), Some(""), "ended: no icon, no note");
    }

    #[test]
    fn a_mute_that_has_ended_reads_as_not_muted() {
        let mut a = app();
        let mut c = chat(Network::Teams, "t1", "Alex Example", 0, T0);
        c.flags.muted_until = Some(T0 - 1);
        a.handle_event(Event::ChatUpdated(c));
        assert_eq!(
            flag_cmd(&a.chat_action(Network::Teams, "t1", ChatAction::Mute)),
            Some((ChatFlag::Muted, true))
        );
    }

    #[test]
    fn hiding_says_how_to_get_the_chat_back_and_unhiding_says_nothing() {
        let mut a = app();
        a.chat_action(Network::Teams, "t1", ChatAction::Hide);
        assert!(a
            .notice()
            .is_some_and(|n| n.text.contains("Show hidden chats")));
    }

    #[test]
    fn mark_as_read_zeroes_the_badge_and_asks_once_and_only_when_unread() {
        let mut a = app();
        a.ns_mut(Network::Teams).data.chats[0].mentions = 1;
        let out = a.chat_action(Network::Teams, "t1", ChatAction::MarkRead);
        assert_eq!(
            out,
            vec![(
                Network::Teams,
                Command::MarkRead {
                    chat_id: "t1".into()
                }
            )]
        );
        assert_eq!(a.ns(Network::Teams).data.chats[0].unread, 0);
        assert_eq!(
            a.ns(Network::Teams).data.chats[0].mentions,
            0,
            "a mention is an unread message: it goes too"
        );
        assert!(a
            .chat_action(Network::Teams, "t1", ChatAction::MarkRead)
            .is_empty());
    }

    #[test]
    fn an_action_the_network_cannot_do_is_not_offered_and_not_sent() {
        let mut a = app();
        a.handle_event(Event::Capabilities {
            network: Network::Teams,
            caps: Capabilities {
                pin: true,
                ..Capabilities::default()
            },
        });
        a.menu_open(Network::Teams, "t2", 10.0, 20.0);
        let (x, y, rows) = a.menu_view().expect("a menu");
        assert_eq!((x, y), (10.0, 20.0));
        assert_eq!(
            rows,
            vec![("pin", "Pin")],
            "no mute, no hide, nothing unread"
        );
        assert!(a
            .chat_action(Network::Teams, "t2", ChatAction::Mute)
            .is_empty());
        assert!(a
            .chat_action(Network::Teams, "t2", ChatAction::Hide)
            .is_empty());
        assert!(a.menu_view().is_none(), "an action closes the menu");
    }

    #[test]
    fn the_menu_words_flip_with_the_chat() {
        let mut a = app();
        a.menu_open(Network::Teams, "t1", 0.0, 0.0);
        let words = |a: &GuiApp| {
            a.menu_view()
                .unwrap()
                .2
                .into_iter()
                .map(|(_, l)| l)
                .collect::<Vec<_>>()
        };
        assert_eq!(words(&a), ["Mark as read", "Pin", "Mute", "Hide"]);
        let mut c = chat(Network::Teams, "t1", "Alex Example", 0, T0);
        c.flags = ChatFlags {
            pinned: true,
            muted_until: Some(MUTE_FOREVER),
            hidden: true,
        };
        a.handle_event(Event::ChatUpdated(c));
        assert_eq!(words(&a), ["Unpin", "Unmute", "Unhide"]);
        a.menu_close();
        assert!(a.menu_view().is_none());
        a.menu_open(Network::Teams, "gone", 0.0, 0.0);
        assert!(a.menu_view().is_none());
    }

    #[test]
    fn the_switcher_finds_chats_on_both_networks_and_opens_one_on_the_other_tab() {
        let mut a = app();
        a.switcher_show();
        a.switcher_query("mus");
        let entries = a.switcher_entries();
        assert!(
            matches!(&entries[0], Entry::Chat { network: Network::WhatsApp, id, .. } if id == "w1")
        );
        assert_eq!(a.active(), Network::Teams);
        let out = a.switcher_accept();
        assert_eq!(a.active(), Network::WhatsApp, "its tab comes forward");
        assert_eq!(a.ns(Network::WhatsApp).open.as_deref(), Some("w1"));
        assert!(out
            .iter()
            .any(|(n, c)| *n == Network::WhatsApp && matches!(c, Command::OpenChat { .. })));
        assert!(!a.switcher_open());
    }

    #[test]
    fn nothing_typed_shows_the_chat_opened_last_first() {
        let mut a = app();
        a.open_chat(Network::Teams, "t2");
        a.switcher_show();
        let first = &a.switcher_entries()[0];
        assert!(
            matches!(first, Entry::Chat { id, .. } if id == "t2"),
            "{first:?}"
        );
        a.open_chat(Network::Teams, "t1");
        a.switcher_show();
        assert!(matches!(&a.switcher_entries()[0], Entry::Chat { id, .. } if id == "t1"));
    }

    #[test]
    fn up_and_down_wrap_and_typing_goes_back_to_the_first_row() {
        let mut a = app();
        a.switcher_show();
        let len = a.switcher_entries().len();
        assert!(len > 2);
        a.switcher_step(-1);
        assert_eq!(
            a.switcher_sel(),
            len - 1,
            "up from the first wraps to the last"
        );
        a.switcher_step(1);
        assert_eq!(a.switcher_sel(), 0);
        a.switcher_step(1);
        a.switcher_query("a");
        assert_eq!(a.switcher_sel(), 0);
        a.switcher_query("zzzz");
        assert!(a.switcher_entries().is_empty());
        assert!(
            a.switcher_accept().is_empty(),
            "Enter on nothing does nothing"
        );
    }

    #[test]
    fn hidden_chats_are_found_only_while_they_are_shown() {
        let mut a = app();
        let mut c = chat(Network::Teams, "t2", "Sam Sample", 0, T0);
        c.flags.hidden = true;
        a.handle_event(Event::ChatUpdated(c));
        a.switcher_show();
        a.switcher_query("sam");
        assert!(a
            .switcher_entries()
            .iter()
            .all(|e| !matches!(e, Entry::Chat { .. })));
        a.switcher_close();
        a.switcher_show();
        a.switcher_query("show hidden");
        assert!(a.switcher_accept().is_empty());
        assert!(a.show_hidden());
        a.switcher_show();
        a.switcher_query("sam");
        assert!(a
            .switcher_entries()
            .iter()
            .any(|e| matches!(e, Entry::Chat { id, .. } if id == "t2")));
        // The command now reads the other way.
        a.switcher_query("hidden");
        assert!(a
            .switcher_entries()
            .iter()
            .any(|e| matches!(e, Entry::Command { name, .. } if name == "Hide hidden chats")));
    }

    #[test]
    fn commands_open_settings_switch_the_theme_refresh_and_sign_out_after_asking() {
        let mut a = app();
        let run = |a: &mut GuiApp, q: &str| {
            a.switcher_show();
            a.switcher_query(q);
            a.switcher_accept()
        };
        assert!(run(&mut a, "settings").is_empty());
        assert!(a.settings_open(), "the settings opened");
        a.set_settings_open(false);

        a.set_dark(true);
        run(&mut a, "theme");
        assert_eq!(a.gui_theme(), GuiTheme::Light, "dark goes to light");
        a.set_dark(false);
        run(&mut a, "theme");
        assert_eq!(a.gui_theme(), GuiTheme::Dark);

        assert_eq!(
            run(&mut a, "refresh"),
            vec![(Network::Teams, Command::Refresh)]
        );

        // Signed in: sign out asks first, and only yes signs out.
        assert!(run(&mut a, "sign out of teams").is_empty());
        assert!(a.prompt_view().is_some());
        assert_eq!(a.prompt_yes(), vec![(Network::Teams, Command::Logout)]);
    }

    #[test]
    fn sign_in_is_offered_only_to_a_network_that_is_signed_out_and_brings_its_tab_forward() {
        let mut a = app();
        a.handle_event(Event::Status(
            Network::WhatsApp,
            Status::NeedsLogin { reason: None },
        ));
        let names: Vec<String> = a.commands().into_iter().map(|c| c.name).collect();
        assert!(names.contains(&"Link WhatsApp".to_string()));
        assert!(names.contains(&"Sign out of Teams".to_string()));
        assert!(!names.contains(&"Sign in to Teams".to_string()));
        assert!(!names.contains(&"Sign out of WhatsApp".to_string()));
        a.switcher_show();
        a.switcher_query("link");
        let out = a.switcher_accept();
        assert_eq!(a.active(), Network::WhatsApp);
        assert_eq!(out, vec![(Network::WhatsApp, Command::Login)]);
        // While a sign-in is under way neither is offered.
        a.handle_event(Event::Status(Network::WhatsApp, Status::LoggingIn));
        let names: Vec<String> = a.commands().into_iter().map(|c| c.name).collect();
        assert!(!names.iter().any(|n| n.contains("WhatsApp")));
    }

    #[test]
    fn the_theme_command_names_the_theme_it_switches_to() {
        let mut a = app();
        a.set_dark(true);
        assert!(a
            .commands()
            .iter()
            .any(|c| c.name == "Switch to light theme"));
        a.set_dark(false);
        assert!(a
            .commands()
            .iter()
            .any(|c| c.name == "Switch to dark theme"));
    }

    // ---- the filter chips and "Mark all as read" ----

    const W: Network = Network::WhatsApp;

    /// WhatsApp, newest first: p (pinned, read), g1 (group, read), g2 (group, 3 unread, muted),
    /// d1 (direct, 2 unread), d2 (direct, 1 unread, a mention), d3 (direct, read).
    fn mixed() -> GuiApp {
        let mut a = app();
        let mut p = chat(W, "p", "Pinned One", 0, T0 - 1);
        p.flags.pinned = true;
        let mut g1 = chat(W, "g1", "Group One", 0, T0 - 2);
        g1.kind = chatcli_core::model::ChatKind::Group;
        let mut g2 = chat(W, "g2", "Group Two", 3, T0 - 3);
        g2.kind = chatcli_core::model::ChatKind::Group;
        g2.flags.muted_until = Some(MUTE_FOREVER);
        let d1 = chat(W, "d1", "Direct One", 2, T0 - 4);
        let mut d2 = chat(W, "d2", "Direct Two", 1, T0 - 5);
        d2.mentions = 1;
        let d3 = chat(W, "d3", "Direct Three", 0, T0 - 6);
        online(&mut a, W, vec![p, g1, g2, d1, d2, d3]);
        a.set_active(W);
        a
    }

    fn listed(a: &GuiApp) -> Vec<(&'static str, String)> {
        let ns = a.ns(W);
        crate::view::chat_items_in(
            &ns.data,
            &a.clock(),
            a.fmt(),
            a.show_hidden(),
            crate::view::ListQuery {
                filter: a.list_filter(),
                open: ns.open.as_deref(),
                sections: a.sections().as_ref(),
            },
            &ns.media,
        )
        .into_iter()
        .map(|c| (c.section, c.id))
        .collect()
    }

    fn ids(a: &GuiApp) -> Vec<String> {
        listed(a)
            .into_iter()
            .filter(|(s, _)| s.is_empty())
            .map(|(_, id)| id)
            .collect()
    }

    #[test]
    fn unread_hides_read_chats_and_all_brings_them_back_without_a_reload() {
        let mut a = mixed();
        assert_eq!(ids(&a), ["p", "g1", "g2", "d1", "d2", "d3"]);
        a.set_list_filter(ListFilter::Unread);
        assert_eq!(
            ids(&a),
            ["g2", "d1", "d2"],
            "an unread count, a mention included"
        );
        a.set_list_filter(ListFilter::All);
        assert_eq!(ids(&a).len(), 6);
    }

    #[test]
    fn the_unread_count_is_the_number_of_unread_chats_and_muted_chats_are_in_it() {
        let a = mixed();
        assert_eq!(
            a.unread_chats(),
            3,
            "g2 (muted), d1, d2: chats, not messages"
        );
        let mut a = a;
        a.set_list_filter(ListFilter::Unread);
        let ns = a.ns(W);
        let item = crate::view::chat_items_in(
            &ns.data,
            &a.clock(),
            a.fmt(),
            false,
            crate::view::ListQuery {
                filter: ListFilter::Unread,
                ..Default::default()
            },
            &ns.media,
        );
        assert!(
            item.iter().any(|c| c.id == "g2" && c.muted),
            "dimmed as today"
        );
    }

    #[test]
    fn the_open_chat_stays_under_unread_and_a_filter_never_closes_it() {
        let mut a = mixed();
        a.open_chat(W, "d3");
        a.set_list_filter(ListFilter::Unread);
        assert_eq!(ids(&a), ["g2", "d1", "d2", "d3"]);
        assert_eq!(a.ns(W).open.as_deref(), Some("d3"));
        a.set_list_filter(ListFilter::Groups);
        assert_eq!(
            a.ns(W).open.as_deref(),
            Some("d3"),
            "still open, only not listed"
        );
        assert_eq!(a.unread_chats(), 3, "the open chat is not counted");
    }

    #[test]
    fn groups_lists_group_chats_and_headings_hide_when_empty() {
        let mut a = mixed();
        assert_eq!(listed(&a)[0], ("Pinned", String::new()));
        a.set_list_filter(ListFilter::Groups);
        assert_eq!(ids(&a), ["g1", "g2"]);
        assert!(
            listed(&a).iter().all(|(s, _)| s.is_empty()),
            "the pinned chat is not a group: no Pinned or Chats heading"
        );
        a.set_list_filter(ListFilter::Unread);
        assert!(listed(&a).iter().all(|(s, _)| s.is_empty()));
    }

    #[test]
    fn an_empty_filter_says_so() {
        let mut a = app();
        a.set_active(Network::WhatsApp);
        assert_eq!(a.list_empty_text(), "");
        a.set_list_filter(ListFilter::Unread);
        assert_eq!(a.list_empty_text(), "No unread chats");
        a.set_list_filter(ListFilter::Groups);
        assert_eq!(a.list_empty_text(), "No group chats");
        a.set_list_filter(ListFilter::All);
        assert_eq!(a.list_empty_text(), "");
    }

    #[test]
    fn mark_all_read_asks_with_the_count_then_sends_one_mark_per_unread_chat_only() {
        let mut a = mixed();
        a.list_menu_open(1.0, 2.0);
        assert_eq!(a.menu_label(), "Chat list actions");
        assert_eq!(
            a.menu_view().map(|(_, _, r)| r),
            Some(vec![("readall", "Mark all as read")])
        );
        assert!(a.menu_pick("readall").is_empty(), "it asks first");
        assert!(a.menu_view().is_none());
        let q = a.prompt_view().expect("a question");
        assert_eq!(
            q.title, "Mark 3 WhatsApp chats read?",
            "g2, d1 and d2: the chats with a count"
        );
        let out = a.prompt_yes();
        let mark = |id: &str| (W, Command::MarkRead { chat_id: id.into() });
        assert_eq!(
            out,
            vec![mark("g2"), mark("d1"), mark("d2")],
            "none for the read chats"
        );
        assert!(a.ns(W).data.chats.iter().all(|c| c.unread == 0));
        assert!(a.prompt_view().is_none());
        // Nothing unread now: no question, nothing sent.
        a.list_menu_open(1.0, 2.0);
        a.menu_pick("readall");
        assert!(a.prompt_view().is_none());
        // The other network is not touched.
        assert_eq!(a.ns(Network::Teams).data.chats[0].unread, 2);
    }

    #[test]
    fn mark_all_read_sends_what_one_chat_sends_whatever_the_receipt_setting() {
        // Whether a receipt goes out is the backend's call on the setting, so the command is
        // the same as the single-chat one, with the setting on or off.
        for receipts in [true, false] {
            let mut s = Settings::default();
            s.whatsapp.send_read_receipts = receipts;
            let mut a = GuiApp::new(Arc::new(s), None, Arc::new(NoNotifier), T0);
            online(
                &mut a,
                W,
                vec![chat(W, "x", "X", 1, T0), chat(W, "y", "Y", 1, T0 - 1)],
            );
            a.set_active(W);
            let one = a.chat_action(W, "x", ChatAction::MarkRead);
            a.ask_mark_all_read(W);
            let all = a.prompt_yes();
            assert_eq!(
                all,
                vec![(
                    W,
                    Command::MarkRead {
                        chat_id: "y".into()
                    }
                )],
                "x was already read by the single mark"
            );
            assert_eq!(
                one[0].1,
                Command::MarkRead {
                    chat_id: "x".into()
                }
            );
        }
    }

    #[test]
    fn n_and_capital_n_walk_the_unread_chats_of_the_list_as_it_is_filtered() {
        use chatcli_client::keymap::{parse_key, Context};
        let mut a = mixed();
        a.set_list_filter(ListFilter::Unread);
        let press = |a: &mut GuiApp, k: &str| a.key(Context::List, parse_key(k).unwrap());
        // g2 is unread but muted: skipped, as in the terminal.
        press(&mut a, "n");
        assert_eq!(a.ns(W).open.as_deref(), Some("d1"));
        press(&mut a, "n");
        assert_eq!(a.ns(W).open.as_deref(), Some("d2"));
        press(&mut a, "n");
        assert_eq!(a.ns(W).open.as_deref(), Some("d1"), "wraps round");
        press(&mut a, "N");
        assert_eq!(a.ns(W).open.as_deref(), Some("d2"), "and back");
    }

    // ---- the sections of the list ----

    fn sectioned() -> GuiApp {
        let mut a = mixed();
        a.set_pref("gui.chat_sections", "On");
        a
    }

    fn pairs(rows: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
        rows.iter().map(|(s, id)| (*s, id.to_string())).collect()
    }

    #[test]
    fn the_sections_are_headings_in_the_one_list_and_the_filters_apply_inside_them() {
        let mut a = sectioned();
        assert_eq!(
            listed(&a),
            pairs(&[
                ("Pinned", ""),
                ("", "p"),
                ("Unread", ""),
                ("", "g2"),
                ("", "d1"),
                ("", "d2"),
                ("Groups", ""),
                ("", "g1"),
                ("Direct", ""),
                ("", "d3"),
            ])
        );
        // Off is today's list: Pinned and Chats only.
        a.set_pref("gui.chat_sections", "Off");
        assert_eq!(listed(&a)[0].0, "Pinned");
        assert_eq!(listed(&a)[2].0, "Chats");
        a.set_pref("gui.chat_sections", "On");
        // A section the filter leaves empty is not drawn.
        a.set_list_filter(ListFilter::Groups);
        assert_eq!(
            listed(&a),
            pairs(&[("Unread", ""), ("", "g2"), ("Groups", ""), ("", "g1")])
        );
        a.set_list_filter(ListFilter::Unread);
        assert_eq!(
            listed(&a).iter().filter(|(s, _)| !s.is_empty()).count(),
            1,
            "only Unread has chats"
        );
    }

    #[test]
    fn a_chat_read_on_screen_stays_in_its_section_until_another_is_shown() {
        let mut a = sectioned();
        a.open_chat(W, "d1");
        // Read while on screen: it would be Direct now, but it stays under Unread.
        a.ns_mut(W)
            .data
            .chats
            .iter_mut()
            .find(|c| c.id == "d1")
            .unwrap()
            .unread = 0;
        let under = |a: &GuiApp, id: &str| {
            let rows = listed(a);
            let at = rows.iter().position(|(_, c)| c == id).expect("listed");
            rows[..at]
                .iter()
                .rev()
                .find(|(s, _)| !s.is_empty())
                .map(|(s, _)| *s)
        };
        assert_eq!(under(&a, "d1"), Some("Unread"), "no jump while it is read");
        a.open_chat(W, "d3");
        assert_eq!(
            under(&a, "d1"),
            Some("Direct"),
            "it moves once another chat is shown"
        );
    }

    fn heading(a: &GuiApp, key: &str) -> crate::view::ChatItem {
        let ns = a.ns(W);
        crate::view::chat_items_in(
            &ns.data,
            &a.clock(),
            a.fmt(),
            a.show_hidden(),
            crate::view::ListQuery {
                filter: a.list_filter(),
                open: ns.open.as_deref(),
                sections: a.sections().as_ref(),
            },
            &ns.media,
        )
        .into_iter()
        .find(|c| c.section_key == key)
        .expect("a heading")
    }

    #[test]
    fn a_click_folds_a_section_and_the_folded_one_keeps_its_unread_number() {
        let mut a = sectioned();
        a.section_toggled("unread");
        assert_eq!(a.settings().gui.folded_sections, ["unread"]);
        assert_eq!(ids(&a), ["p", "g1", "d3"], "its chats are not listed");
        let h = heading(&a, "unread");
        assert!(h.folded && h.foldable);
        assert_eq!(h.count, 3);
        assert_eq!(h.unread, 3, "d1 and d2: the muted g2 is not counted");
        assert!(h.mention);
        // A new message in a chat of the folded section moves the number.
        let mut d1 = chat(W, "d1", "Direct One", 5, T0);
        d1.kind = chatcli_core::model::ChatKind::Direct;
        a.handle_event(Event::ChatUpdated(d1));
        assert_eq!(heading(&a, "unread").unread, 6);
        a.section_toggled("unread");
        assert!(a.settings().gui.folded_sections.is_empty());
        assert_eq!(ids(&a).len(), 6);
    }

    #[test]
    fn folded_sections_survive_a_settings_reload() {
        let dir = std::env::temp_dir().join(format!("chatcli-gui-fold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("settings.toml");
        std::fs::write(&path, "[gui]\nradius = 4\n").expect("a file");
        let mut a = mixed().with_files(
            crate::app::Files {
                settings: Some(path.clone()),
                config: None,
            },
            None,
        );
        a.set_pref("gui.chat_sections", "On");
        a.section_toggled("groups");
        a.section_toggled("pinned");
        let loaded = chatcli_core::settings::load_from(&path);
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        assert_eq!(loaded.settings.gui.folded_sections, ["groups", "pinned"]);
        assert!(loaded.settings.gui.chat_sections);
        assert_eq!(loaded.settings.gui.radius, 4, "the other keys stay");
        let again = GuiApp::new(Arc::new(loaded.settings), None, Arc::new(NoNotifier), T0);
        assert_eq!(
            again.sections().map(|s| s.folded),
            Some(vec![
                crate::view::Section::Groups,
                crate::view::Section::Pinned
            ])
        );
        a.section_toggled("groups");
        a.section_toggled("pinned");
        let loaded = chatcli_core::settings::load_from(&path);
        assert!(loaded.settings.gui.folded_sections.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_heading_the_filter_hides_is_not_where_the_keys_are() {
        use chatcli_client::keymap::{parse_key, Context};
        let mut a = sectioned();
        a.section_toggled("direct");
        assert_eq!(a.list_cursor_key(), Some("direct"));
        a.set_list_filter(ListFilter::Groups);
        assert_eq!(a.list_cursor_key(), None, "Direct is not in the list");
        a.key(Context::List, parse_key("enter").unwrap());
        assert_eq!(a.settings().gui.folded_sections, ["direct".to_string()]);
    }

    #[test]
    fn unfolding_a_heading_away_from_the_open_chat_keeps_the_keys_there() {
        use chatcli_client::keymap::{parse_key, Context};
        let mut a = sectioned();
        let press = |a: &mut GuiApp, k: &str| a.key(Context::List, parse_key(k).unwrap());
        press(&mut a, "G");
        assert_eq!(a.ns(W).open.as_deref(), Some("d3"));
        a.section_toggled("unread");
        press(&mut a, "enter");
        assert!(a.settings().gui.folded_sections.is_empty());
        press(&mut a, "j");
        assert_eq!(a.ns(W).open.as_deref(), Some("g2"), "down goes into Unread");
        a.section_toggled("unread");
        press(&mut a, "enter");
        press(&mut a, "k");
        assert_eq!(a.ns(W).open.as_deref(), Some("p"));
    }

    #[test]
    fn top_from_an_open_heading_opens_the_first_chat() {
        use chatcli_client::keymap::{parse_key, Context};
        let mut a = sectioned();
        a.section_toggled("pinned");
        a.section_toggled("pinned");
        assert_eq!(a.list_cursor_key(), Some("pinned"));
        a.key(Context::List, parse_key("g").unwrap());
        assert_eq!(a.ns(W).open.as_deref(), Some("p"));
    }

    #[test]
    fn n_says_so_when_the_open_chat_kept_in_a_folded_section_gets_unread() {
        use chatcli_client::keymap::{parse_key, Context};
        let mut a = sectioned();
        let press = |a: &mut GuiApp, k: &str| a.key(Context::List, parse_key(k).unwrap());
        press(&mut a, "G");
        assert_eq!(a.ns(W).open.as_deref(), Some("d3"));
        for c in &mut a.ns_mut(W).data.chats {
            c.unread = u32::from(c.id == "d3");
        }
        a.section_toggled("direct");
        press(&mut a, "n");
        assert_eq!(
            a.notice().map(|n| n.text.clone()).as_deref(),
            Some("Unread chats are in a folded section.")
        );
    }

    #[test]
    fn n_names_unread_chats_a_filter_leaves_out_before_a_muted_one_it_shows() {
        use chatcli_client::keymap::{parse_key, Context};
        let mut a = sectioned();
        let notice = |a: &GuiApp| a.notice().map(|n| n.text.clone());
        // Unread folded, Groups on: g2 (muted, unread) is in the list; d1 and d2 (unread) are not.
        a.section_toggled("unread");
        a.set_list_filter(ListFilter::Groups);
        a.key(Context::List, parse_key("n").unwrap());
        assert_eq!(notice(&a).as_deref(), Some("No unread chats in this list."));
        // With d1 and d2 read, only the muted group has unread messages.
        for c in &mut a.ns_mut(W).data.chats {
            if c.id.starts_with('d') {
                c.unread = 0;
            }
        }
        a.key(Context::List, parse_key("n").unwrap());
        assert_eq!(
            notice(&a).as_deref(),
            Some("Only muted chats have unread messages.")
        );
    }

    #[test]
    fn up_and_down_skip_the_headings_and_enter_on_a_folded_one_opens_it() {
        use chatcli_client::keymap::{parse_key, Context};
        let mut a = sectioned();
        let press = |a: &mut GuiApp, k: &str| a.key(Context::List, parse_key(k).unwrap());
        let mut seen = Vec::new();
        for _ in 0..6 {
            press(&mut a, "j");
            seen.push(a.ns(W).open.clone().unwrap_or_default());
        }
        assert_eq!(
            seen,
            ["p", "g2", "d1", "d2", "g1", "d3"],
            "no stop on a heading"
        );
        press(&mut a, "k");
        assert_eq!(a.ns(W).open.as_deref(), Some("g1"));
        // A folded section has no chat to land on: its heading is the stop, and Enter opens it.
        a.section_toggled("unread");
        press(&mut a, "g");
        assert_eq!(a.ns(W).open.as_deref(), Some("p"));
        press(&mut a, "j");
        assert_eq!(a.list_cursor_key(), Some("unread"), "the folded heading");
        assert_eq!(a.ns(W).open.as_deref(), Some("p"), "no chat opened");
        press(&mut a, "enter");
        assert!(
            a.settings().gui.folded_sections.is_empty(),
            "Enter opened it"
        );
        press(&mut a, "j");
        assert_eq!(
            a.ns(W).open.as_deref(),
            Some("g2"),
            "and the keys go on into it"
        );
        assert_eq!(a.list_cursor_key(), None);
    }

    #[test]
    fn a_preset_writes_its_keys_and_changing_a_row_reads_custom() {
        use chatcli_core::settings::{GuiDensity, MessageLayout, NetworkColumn};
        let mut a = mixed();
        let preset = |a: &GuiApp| {
            a.page_rows()
                .into_iter()
                .find(|r| r.id == prefs::Id::Preset)
                .map(|r| r.value)
        };
        a.set_page(prefs::Page::Layout);
        assert_eq!(preset(&a).as_deref(), Some("Classic"));
        a.set_pref("gui.preset", "Grouped");
        let g = a.settings().gui.clone();
        assert!(g.chat_sections && g.side_panel_kept && !g.top_bar);
        assert_eq!(g.networks, NetworkColumn::Thin);
        assert_eq!(g.message_layout, MessageLayout::Bubbles);
        assert!(a.panel_open(), "Grouped shows the side panel at once");
        assert_eq!(preset(&a).as_deref(), Some("Grouped"));
        a.set_pref("gui.preset", "Compact");
        let g = a.settings().gui.clone();
        assert!(g.top_bar && !g.chat_sections && !g.side_panel_kept);
        assert_eq!(g.density, GuiDensity::Compact);
        assert!(!a.panel_open());
        assert_eq!(preset(&a).as_deref(), Some("Compact"));
        a.set_pref("gui.density", "Comfortable");
        assert_eq!(preset(&a).as_deref(), Some("Custom"));
        a.set_pref("gui.preset", "Classic");
        assert_eq!(
            a.settings().gui,
            chatcli_core::settings::GuiSettings::default()
        );
        assert_eq!(preset(&a).as_deref(), Some("Classic"));
    }

    #[test]
    fn the_side_panel_setting_keeps_the_panel_beside_every_chat() {
        let mut a = mixed();
        a.open_chat(W, "d1");
        assert!(!a.panel_open(), "closed: the header button opens it");
        a.set_pref("gui.side_panel", "Open");
        assert!(a.panel_open(), "shown at once");
        a.panel_close();
        a.open_chat(W, "d2");
        assert!(a.panel_open(), "and back beside the next chat");
        a.set_pref("gui.side_panel", "Closed");
        a.panel_close();
        a.open_chat(W, "d3");
        assert!(!a.panel_open());
    }
}
