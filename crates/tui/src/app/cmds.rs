//! Commands: the `:` command bar and `:command` at the start of the message box both end in
//! `run_cmd`. `App` stays pure: a command that needs a backend returns an `Out`.

use chatcli_core::model::{Command, Status};
use ratatui::layout::Position;

use super::{App, Focus, Out, Prompt};
use crate::commands::{self, Cmd, CmdId, COMMANDS_TITLE};
use crate::keymap::Action;
use crate::palette::{PalItem, Palette};
use crate::popup::{Popup, PopupItem};
use crate::settings_view::{Section, SettingsPage};
use crate::ui;

impl App {
    pub(crate) fn palette(&self) -> Option<&Palette> {
        self.palette.as_ref()
    }

    pub(crate) fn settings_page(&self) -> Option<&SettingsPage> {
        self.settings_page.as_ref()
    }

    pub(crate) fn demo(&self) -> bool {
        self.demo
    }

    /// Why a command cannot run right now, as the notice text. `None` = it can.
    pub(crate) fn cmd_unavailable(&self, id: CmdId) -> Option<String> {
        let ns = self.active();
        let label = ns.data.network.label();
        match id {
            CmdId::Refresh if ns.data.panel() => Some("REFRESH - sign in first".to_string()),
            CmdId::ReadAll if ns.data.panel() => Some("READALL - sign in first".to_string()),
            CmdId::SignIn => match ns.data.status {
                Status::NeedsLogin { .. } => None,
                Status::LoggingIn | Status::Qr { .. } => {
                    Some(format!("Sign-in to {label} is already running"))
                }
                Status::Online { .. } => Some(format!("Already signed in to {label}")),
                _ => Some(format!("{label} is not ready to sign in")),
            },
            CmdId::SignOut if matches!(ns.data.status, Status::NeedsLogin { .. }) => {
                Some(format!("Not signed in to {label}"))
            }
            CmdId::SearchChat if self.active().open.is_none() => {
                Some("SEARCHCHAT - open a chat first".to_string())
            }
            CmdId::Tour if !self.demo => Some("TOUR - run chatcli --demo --tour".to_string()),
            _ => None,
        }
    }

    /// Why `run_cmd` would not run: (notice, is it an error). None when it runs.
    pub(crate) fn cmd_refusal(&self, id: CmdId, arg: Option<&str>) -> Option<(String, bool)> {
        if let Some(reason) = self.cmd_unavailable(id) {
            return Some((reason, false));
        }
        let takes_arg = id == CmdId::Theme;
        if arg.is_some() && !takes_arg {
            let name = commands::COMMANDS
                .iter()
                .find(|c| c.id == id)
                .map_or("", |c| c.name);
            return Some((format!(":{name} takes no arguments"), true));
        }
        None
    }

    /// Runs one command for the active network. `arg` is what followed the name, if anything.
    pub(crate) fn run_cmd(&mut self, id: CmdId, arg: Option<&str>) -> Out {
        let n = self.active;
        if let Some((text, is_error)) = self.cmd_refusal(id, arg) {
            self.push_global_notice(&text, is_error);
            return Vec::new();
        }
        match id {
            CmdId::Help => self.help = Some(0),
            CmdId::Settings => self.open_settings(Section::Appearance),
            CmdId::Theme => return self.cmd_theme(arg),
            CmdId::Keys => self.open_settings(Section::Keys),
            CmdId::Layout => self.open_settings(Section::Layout),
            CmdId::Notifications => self.open_settings(Section::Notifications),
            CmdId::About => self.open_settings(Section::About),
            CmdId::Search => self.open_search(),
            CmdId::SearchChat => self.open_chat_search(n),
            CmdId::Refresh => return self.refresh(n),
            CmdId::ReadAll => self.ask_mark_all_read(n),
            CmdId::SignIn => return vec![(n, Command::Login)],
            CmdId::SignOut => self.prompt = Some(Prompt::SignOut(n)),
            CmdId::Tour => self.start_tour(),
            CmdId::Quit => self.quit = true,
        }
        Vec::new()
    }

    // ---- the command bar ----

    pub(super) fn open_palette(&mut self) {
        self.popup = None;
        self.palette = Some(Palette::default());
    }

    /// The bar's items: matching commands, then (once something is typed) chats of the active
    /// network whose title contains the text. Not in the sign-in panel: it has no chats.
    pub(crate) fn palette_items(&self) -> Vec<PalItem> {
        let Some(p) = &self.palette else {
            return Vec::new();
        };
        let query = p.query.text().trim_start_matches([':', '/']).trim();
        let word = query.split_whitespace().next().unwrap_or("");
        let mut items: Vec<PalItem> = commands::matching(word)
            .into_iter()
            .map(|c| PalItem::Cmd(c.id))
            .collect();
        let ns = self.active();
        if !query.is_empty() && !ns.data.panel() {
            items.extend(
                ns.data
                    .chats
                    .iter()
                    .filter(|c| ns.show_hidden || !c.flags.hidden)
                    .filter(|c| crate::list::matches(&c.title, query))
                    .map(|c| PalItem::Chat(c.id.clone())),
            );
        }
        items
    }

    /// Rows of the bar that fit on screen (0 when it is too small to draw).
    fn palette_rows_shown(&self) -> usize {
        ui::palette_geometry(self.layout_in(self.size).body).map_or(1, |g| g.rows)
    }

    /// Puts the window back on the selection after the items or the selection changed.
    pub(super) fn palette_fit(&mut self) {
        let items = self.palette_items();
        let shown = self.palette_rows_shown();
        if let Some(p) = self.palette.as_mut() {
            p.sel = p.sel.min(items.len().saturating_sub(1));
            p.keep_visible(&items, shown);
        }
    }

    pub(super) fn palette_type(&mut self, text: &str) {
        if let Some(p) = self.palette.as_mut() {
            p.query.insert_str(text);
            p.sel = 0;
            p.top = 0;
        }
    }

    /// Page keys: about a screenful, clamped.
    pub(super) fn palette_page(&mut self, up: bool) {
        let len = self.palette_items().len();
        let step = (self.palette_rows_shown() as isize - 1).max(1);
        if let Some(p) = self.palette.as_mut() {
            p.page(len, if up { -step } else { step });
        }
        self.palette_fit();
    }

    pub(super) fn palette_action(&mut self, action: Action) -> Out {
        let items = self.palette_items();
        match action {
            Action::Up | Action::Down => {
                let delta = if action == Action::Up { -1 } else { 1 };
                if let Some(p) = self.palette.as_mut() {
                    p.step(items.len(), delta);
                }
                self.palette_fit();
            }
            Action::Accept => {
                let Some(p) = self.palette.as_ref() else {
                    return Vec::new();
                };
                let Some(item) = items.get(p.sel).cloned() else {
                    // Nothing matches: the bar stays open.
                    return Vec::new();
                };
                let rest = p.query.text().trim_start_matches([':', '/']).trim();
                let arg = rest
                    .split_once(char::is_whitespace)
                    .map(|(_, a)| a.trim().to_string())
                    .filter(|a| !a.is_empty());
                self.palette = None;
                return match item {
                    PalItem::Cmd(id) => self.run_cmd(id, arg.as_deref()),
                    PalItem::Chat(id) => self.open_chat_by_id(&id),
                };
            }
            Action::Back => self.palette = None,
            _ => {}
        }
        Vec::new()
    }

    /// A left click in the bar: an item runs like Enter on it, outside the box closes it, the
    /// query row and the headings do nothing.
    pub(super) fn palette_click(&mut self, pos: Position) -> Out {
        let Some(g) = ui::palette_geometry(self.layout_in(self.size).body) else {
            // Too small to draw: the note says Esc closes, a click does too.
            self.palette = None;
            return Vec::new();
        };
        if !g.outer.contains(pos) {
            self.palette = None;
            return Vec::new();
        }
        if !g.list.contains(pos) {
            return Vec::new();
        }
        let items = self.palette_items();
        let row = self.palette.as_ref().map_or(0, |p| p.top) + (pos.y - g.list.y) as usize;
        match crate::palette::rows(&items).get(row) {
            Some(&crate::palette::PalRow::Item(i)) => {
                if let Some(p) = self.palette.as_mut() {
                    p.sel = i;
                }
                self.palette_action(Action::Accept)
            }
            _ => Vec::new(),
        }
    }

    /// The wheel in the bar moves the choice a few items, clamped, and the window follows.
    pub(super) fn palette_wheel(&mut self, up: bool) {
        let len = self.palette_items().len();
        let step = if up {
            -super::WHEEL_LINES
        } else {
            super::WHEEL_LINES
        };
        if let Some(p) = self.palette.as_mut() {
            p.page(len, step);
        }
        self.palette_fit();
    }

    /// Enter on a chat in the bar: select it and go into it like Enter in the list (its newest
    /// message selected, or its message box while it has none).
    fn open_chat_by_id(&mut self, id: &str) -> Out {
        let n = self.active;
        let ns = self.ns_mut(n);
        ns.filter.clear();
        ns.focus = Focus::List;
        ns.selected = Some(id.to_string());
        self.fix_selection(n, true);
        self.select_chat(n)
    }

    // ---- `:` in the message box ----

    /// The list above the message box while the draft starts with `:word`: the matching commands
    /// first (`commands::typed_matches`), then the matching emoji shortcodes. Enter takes the
    /// highlighted item; a space or punctuation closes the list and the text stays text.
    pub(super) fn refresh_command_popup(&mut self, query: &str) -> Out {
        // An edit is always text: no commands while one is under way.
        let editing = matches!(self.active().target(), Some(super::Target::Edit { .. }));
        let words = if editing {
            Vec::new()
        } else {
            commands::typed_matches(query)
        };
        let commands: Vec<PopupItem> = words
            .into_iter()
            .map(|c: &Cmd| PopupItem {
                // Padded so the docs line up in the list.
                label: format!("{:<14}", format!(":{}", c.name)),
                detail: c.doc.to_string(),
                insert: String::new(),
                person: None,
                command: Some(c.id),
            })
            .collect();
        let title = if commands.is_empty() {
            "Emoji"
        } else {
            COMMANDS_TITLE
        };
        if self
            .popup
            .as_ref()
            .is_some_and(|p| p.title == title && p.query == query)
        {
            return Vec::new();
        }
        let mut items = commands;
        if crate::emoji::shortcode_query(&format!(":{query}")).is_some() {
            items.extend(super::emoji_items(query));
        }
        self.popup = if items.is_empty() {
            None
        } else {
            // The colon plus what was typed after it.
            let replace = 1 + query.chars().count();
            Some(Popup::new(items, query.to_string(), replace).titled(title))
        };
        Vec::new()
    }

    /// Enter on a command in the list: the draft was a command, not a message, so it goes. A
    /// command that cannot run now keeps it, with the reason.
    pub(super) fn run_chosen_command(&mut self, n: chatcli_core::model::Network, id: CmdId) -> Out {
        if self.cmd_refusal(id, None).is_none() {
            if let Some(chat) = self.ns(n).open.clone() {
                self.ns_mut(n).drafts.remove(&chat);
            }
        }
        self.run_cmd(id, None)
    }
}
