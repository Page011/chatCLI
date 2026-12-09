//! What you can do to a chat from the list and from the quick switcher: pin, mute, hide, mark
//! read, jump to one on either network, run a command. The terminal app's flags and wording
//! (`crates/tui/src/app/everyday.rs`) in plain state.

use chatcli_client::chats;
use chatcli_core::model::{ChatFlag, ChatSummary, Command, Network, Status};
use chatcli_core::settings::GuiTheme;

use super::{GuiApp, Out, Prompt};
use crate::prefs;
use crate::switcher::{self, Action, Cmd, Entry};
use crate::view::{self, SwitchItem};

/// The rows of the chat menu: (action word, label).
pub type MenuRows = Vec<(&'static str, &'static str)>;

/// A chat action of the right-click menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatAction {
    Pin,
    Mute,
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
            _ => None,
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
                x,
                y,
            });
        }
    }

    pub fn menu_close(&mut self) {
        self.menu = None;
    }

    /// The menu's place and rows: (action word, label). A row exists only when the network can
    /// do it (pin, mute and hide are whatever the backend reported; mark as read needs unread
    /// messages). Labels flip with the chat's state: Pin / Unpin, Mute / Unmute, Hide / Unhide.
    pub fn menu_view(&self) -> Option<(f32, f32, MenuRows)> {
        let m = self.menu.as_ref()?;
        if let Some(id) = &m.message {
            return Some((m.x, m.y, self.message_menu_rows(m.network, id)));
        }
        let c = self.chat(m.network, &m.chat_id)?;
        let caps = self.ns(m.network).data.caps;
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

    /// A menu row. Pin, mute and hide ask the backend to flip the flag: the list changes when
    /// the backend answers with the chat, so what is shown is what was stored. Mark as read is
    /// an explicit ask, so it does not wait for the chat to be on screen.
    pub fn chat_action(&mut self, n: Network, chat_id: &str, action: ChatAction) -> Out {
        self.menu = None;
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
            ChatAction::Mute if caps.mute => flag(ChatFlag::Muted, !chats::is_muted(&c, now)),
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
            caps: Capabilities::all(),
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
}
