//! What you can do to a message and to the message box around it: select a message with the
//! keyboard, reply with a quote, react, edit and delete your own. The terminal app's rules
//! (`crates/tui/src/app/msg.rs`) in plain state: a reply or an edit waits in the open chat's
//! message box until it is sent or cancelled, and the box keeps your earlier draft for an edit.

use chatcli_core::limits;
use chatcli_core::model::{ChatMessage, Command, MessageState, Network, QuotedRef};
use unicode_segmentation::UnicodeSegmentation;

use super::chatlist::{ChatMenu, MenuRows};
use super::stickers::{PickerTab, STICKER_COLS};
use super::{media, too_long, GuiApp, Out, Prompt};
use crate::emoji::{self, Pick};
use crate::markup;
use crate::view::{EmojiItem, PickerView};

/// Longest quote preview (the contract says 120 characters).
const PREVIEW_MAX: usize = 120;
/// Emoji per row of the picker's grid.
pub const PICKER_COLS: usize = 8;

/// What the message box is for besides a plain message.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Target {
    /// The next send quotes this message.
    Reply(QuotedRef),
    /// The box holds the text of one of your messages; Enter sends it as an edit. The draft that
    /// was in the box comes back when the edit ends.
    Edit {
        message_id: String,
        original: String,
        saved: String,
    },
}

/// What a message button or key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsgAction {
    Reply,
    React,
    Edit,
    Delete,
    /// Copies the message's text (the terminal's `y`).
    Copy,
}

impl MsgAction {
    pub fn from_word(word: &str) -> Option<MsgAction> {
        match word {
            "reply" => Some(MsgAction::Reply),
            "react" => Some(MsgAction::React),
            "edit" => Some(MsgAction::Edit),
            "delete" => Some(MsgAction::Delete),
            "copy" => Some(MsgAction::Copy),
            _ => None,
        }
    }
}

/// The emoji picker while it is open: over one message (a reaction), or from the message box
/// (`message_id` None: the emoji goes into the draft at the cursor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Picker {
    pub network: Network,
    pub chat_id: String,
    pub message_id: Option<String>,
    pub query: String,
    /// Index into the items the query gives.
    pub sel: usize,
    /// The tab shown: only the picker of the message box has more than the emoji.
    pub tab: PickerTab,
}

/// A message the selection may stop on: one the network has confirmed and nobody deleted.
/// Pending and failed sends have only a local id, and a deleted message has nothing to act on.
pub fn selectable(m: &ChatMessage) -> bool {
    matches!(m.state, MessageState::Sent)
}

/// The nearest selectable message to `from` (the one before it first, then the one after); the
/// newest selectable when `from` is not in the list.
pub fn nearest_selectable(list: &[ChatMessage], from: Option<&str>) -> Option<String> {
    let pos = from.and_then(|id| list.iter().position(|m| m.id == id));
    let found = match pos {
        Some(p) => list[..p]
            .iter()
            .rev()
            .find(|m| selectable(m))
            .or_else(|| list[p + 1..].iter().find(|m| selectable(m))),
        None => list.iter().rev().find(|m| selectable(m)),
    };
    found.map(|m| m.id.clone())
}

/// One line of plain text for a quote: whitespace folded, at most `PREVIEW_MAX` characters
/// (clusters, so an emoji is never cut), with "..." when it was cut.
pub fn preview_of(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let gs: Vec<&str> = flat.graphemes(true).collect();
    if gs.len() <= PREVIEW_MAX {
        return flat;
    }
    format!("{}...", gs[..PREVIEW_MAX - 3].concat())
}

/// The quote a reply to `m` carries.
pub fn quote_of(m: &ChatMessage) -> QuotedRef {
    QuotedRef {
        id: m.id.clone(),
        sender: if m.from_me {
            "You".to_string()
        } else {
            m.sender.clone()
        },
        sender_id: m.sender_id.clone(),
        preview: preview_of(&m.text),
    }
}

impl GuiApp {
    /// The held messages of the chat open on `n`.
    pub(super) fn open_messages(&self, n: Network) -> &[ChatMessage] {
        let ns = self.ns(n);
        ns.open
            .as_ref()
            .and_then(|id| ns.data.messages.get(id))
            .map_or(&[][..], Vec::as_slice)
    }

    pub(super) fn message(&self, n: Network, id: &str) -> Option<&ChatMessage> {
        self.open_messages(n).iter().find(|m| m.id == id)
    }

    /// The message the keyboard is on, in the open chat.
    pub fn selected(&self, n: Network) -> Option<&str> {
        self.ns(n).sel_msg.as_deref()
    }

    /// How the selection last moved, for the list to find the row (see `select_step`).
    pub fn select_dir(&self, n: Network) -> i32 {
        self.ns(n).sel_dir
    }

    /// Changes with every click on a quote (see `jump_to_held`).
    pub fn jump_token(&self, n: Network) -> i32 {
        self.ns(n).jumps
    }

    pub(super) fn set_selected(&mut self, n: Network, id: Option<String>, dir: i32) {
        // A selected message holds the keys, wherever they were.
        if id.is_some() {
            self.list_keys = false;
        }
        let ns = self.ns_mut(n);
        if ns.sel_msg != id {
            ns.sel_msg = id;
            ns.msgs_rev += 1;
        }
        ns.sel_dir = dir;
        self.focus_epoch += 1;
    }

    /// Up in an empty message box: the newest message of the open chat. False, and nothing
    /// changes, when it has none to select.
    pub fn select_newest(&mut self, n: Network) -> bool {
        match nearest_selectable(self.open_messages(n), None) {
            Some(id) => {
                self.set_selected(n, Some(id), 2);
                true
            }
            None => false,
        }
    }

    /// The oldest message held of the open chat (a jump: it may be far above the view).
    pub fn select_oldest(&mut self, n: Network) {
        let first = self
            .open_messages(n)
            .iter()
            .find(|m| selectable(m))
            .map(|m| m.id.clone());
        if first.is_some() {
            self.set_selected(n, first, 3);
        }
    }

    /// Up or Down while selecting (`delta` -1 or 1): stops at the first and last message.
    pub fn select_step(&mut self, n: Network, delta: isize) {
        let ids: Vec<&str> = self
            .open_messages(n)
            .iter()
            .filter(|m| selectable(m))
            .map(|m| m.id.as_str())
            .collect();
        let Some(last) = ids.len().checked_sub(1) else {
            return;
        };
        let cur = self
            .selected(n)
            .and_then(|s| ids.iter().position(|i| *i == s))
            .unwrap_or(last);
        let to = cur.saturating_add_signed(delta).min(last);
        let id = ids[to].to_string();
        self.set_selected(n, Some(id), if delta < 0 { -1 } else { 1 });
    }

    /// Esc while selecting: back to the message box.
    pub fn select_clear(&mut self, n: Network) {
        self.set_selected(n, None, 0);
    }

    /// A click on the quote of a reply: selects the quoted message and scrolls to it when the
    /// chat holds it, again on a second click after scrolling away. It does not read older
    /// history, so a quote that is not held says so, and a deleted one says that instead.
    pub fn jump_to_held(&mut self, n: Network, id: &str) {
        match self.message(n, id) {
            Some(m) if selectable(m) => {
                self.set_selected(n, Some(id.to_string()), 3);
                let ns = self.ns_mut(n);
                ns.jumps = ns.jumps.wrapping_add(1);
            }
            Some(m) if matches!(m.state, MessageState::Deleted) => {
                self.push_notice(n, "That message was deleted.", false);
            }
            _ => self.push_notice(n, "That message is not loaded.", false),
        }
    }

    /// The held messages of `chat_id` changed (history, an edit, a delete): the selection must
    /// still be on a message that can be selected. One that went away hands it to its nearest
    /// neighbour; with none left, selection ends. A delete question about a message that is
    /// gone has nothing left to ask.
    pub(super) fn keep_selection(&mut self, n: Network, chat_id: &str) {
        if self.ns(n).open.as_deref() != Some(chat_id) {
            return;
        }
        let list = self.open_messages(n);
        let has = |id: &str| list.iter().any(|m| m.id == id && selectable(m));
        let stale_prompt = matches!(
            &self.prompt,
            Some(Prompt::Delete { message_id, .. }) if !has(message_id)
        );
        let lost = self.selected(n).filter(|s| !has(s)).map(str::to_string);
        let next = lost
            .as_deref()
            .and_then(|s| nearest_selectable(list, Some(s)));
        if stale_prompt {
            self.prompt = None;
        }
        if lost.is_some() {
            self.set_selected(n, next, 0);
        }
    }

    /// Whether `action` may be done to `m` now; if not, the notice says why.
    fn allowed(&mut self, n: Network, m: &ChatMessage, action: MsgAction) -> bool {
        let caps = self.ns(n).data.caps;
        let (supported, feature) = match action {
            MsgAction::Reply => (caps.reply, "Replying"),
            MsgAction::React => (caps.react, "Reactions"),
            MsgAction::Edit => (caps.edit, "Editing"),
            MsgAction::Delete => (caps.delete, "Deleting"),
            // Copying is local: no network is asked.
            MsgAction::Copy => (true, "Copying"),
        };
        if !supported {
            let text = format!("{feature} is not available on {}.", n.label());
            self.push_notice(n, &text, false);
            return false;
        }
        if matches!(action, MsgAction::Edit | MsgAction::Delete) && !m.from_me {
            let what = if action == MsgAction::Edit {
                "edited"
            } else {
                "deleted"
            };
            self.push_notice(n, &format!("Only your own messages can be {what}."), false);
            return false;
        }
        true
    }

    /// A message button or key. Reply and Edit put the message in the message box, React opens
    /// the picker, Delete asks first.
    pub fn message_action(&mut self, n: Network, id: &str, action: MsgAction) -> Out {
        let Some(m) = self.message(n, id).filter(|m| selectable(m)).cloned() else {
            return Vec::new();
        };
        let Some(chat_id) = self.ns(n).open.clone() else {
            return Vec::new();
        };
        if !self.allowed(n, &m, action) {
            return Vec::new();
        }
        match action {
            MsgAction::Reply => {
                self.cancel_target(n);
                self.ns_mut(n)
                    .targets
                    .insert(chat_id, Target::Reply(quote_of(&m)));
                self.set_selected(n, None, 0);
                // The reply is typed next: the box takes the keys, wherever they were.
                self.set_list_keys(false);
            }
            MsgAction::React => self.open_picker(n, &chat_id, Some(&m.id)),
            MsgAction::Edit => {
                self.cancel_target(n);
                let ns = self.ns_mut(n);
                let saved = ns.drafts.remove(&chat_id).unwrap_or_default();
                ns.drafts.insert(chat_id.clone(), m.text.clone());
                ns.targets.insert(
                    chat_id,
                    Target::Edit {
                        message_id: m.id.clone(),
                        original: m.text.clone(),
                        saved,
                    },
                );
                self.draft_epoch += 1;
                self.set_selected(n, None, 0);
                self.set_list_keys(false);
            }
            MsgAction::Delete => {
                self.prompt = Some(Prompt::Delete {
                    network: n,
                    chat_id,
                    message_id: m.id.clone(),
                });
            }
            MsgAction::Copy => self.queue_copy(n, media::copy_text(&m)),
        }
        Vec::new()
    }

    // ---- the "more" menu ----

    /// The words of a message's menu: copy its text, copy its links. A row exists only when
    /// the message has that to copy.
    pub(super) fn message_menu_rows(&self, n: Network, id: &str) -> MenuRows {
        let Some(m) = self.message(n, id) else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        if !media::copy_text(m).is_empty() {
            rows.push(("copy", "Copy text"));
        }
        match markup::urls(&m.text).len() {
            0 => {}
            1 => rows.push(("copylink", "Copy link")),
            _ => rows.push(("copylink", "Copy links")),
        }
        rows
    }

    /// The "more" button of a message: its menu opens at the button. A message with nothing
    /// to copy says so instead.
    pub fn message_menu_open(&mut self, n: Network, id: &str, x: f32, y: f32) {
        let Some(chat_id) = self.ns(n).open.clone() else {
            return;
        };
        if self.message_menu_rows(n, id).is_empty() {
            self.push_notice(n, "Nothing to copy in this message.", false);
            return;
        }
        self.switcher = None;
        self.picker = None;
        self.menu = Some(ChatMenu {
            network: n,
            chat_id,
            message: Some(id.to_string()),
            list: false,
            mute_choice: false,
            x,
            y,
        });
    }

    /// A row of a message's menu.
    pub(super) fn message_menu_pick(&mut self, n: Network, id: &str, word: &str) -> Out {
        self.menu = None;
        self.focus_epoch += 1;
        let Some(m) = self.message(n, id) else {
            return Vec::new();
        };
        let text = match word {
            "copy" => media::copy_text(m),
            "copylink" => markup::urls(&m.text).join(
                "
",
            ),
            _ => return Vec::new(),
        };
        self.queue_copy(n, text);
        Vec::new()
    }

    /// What the open menu is for, for the screen reader.
    pub fn menu_label(&self) -> &'static str {
        match self.menu.as_ref() {
            Some(m) if m.list => "Chat list actions",
            Some(m) if m.message.is_some() => "Message actions",
            Some(m) if m.mute_choice => "Mute for",
            _ => "Chat actions",
        }
    }

    /// The reply or edit waiting in the open chat's message box, as the bar above it shows it:
    /// ("reply", who), ("edit", "") or ("", "").
    pub fn target_bar(&self, n: Network) -> (&'static str, String) {
        let ns = self.ns(n);
        match ns.open.as_ref().and_then(|c| ns.targets.get(c)) {
            Some(Target::Reply(q)) => ("reply", q.sender.clone()),
            Some(Target::Edit { .. }) => ("edit", String::new()),
            None => ("", String::new()),
        }
    }

    /// Drops the reply or edit in the open chat's message box. An edit gives the earlier draft
    /// back. True when there was one.
    pub fn cancel_target(&mut self, n: Network) -> bool {
        let ns = self.ns_mut(n);
        let Some(chat_id) = ns.open.clone() else {
            return false;
        };
        match ns.targets.remove(&chat_id) {
            Some(Target::Edit { saved, .. }) => {
                if saved.is_empty() {
                    ns.drafts.remove(&chat_id);
                } else {
                    ns.drafts.insert(chat_id, saved);
                }
                self.draft_epoch += 1;
                self.focus_epoch += 1;
                true
            }
            Some(Target::Reply(_)) => {
                self.focus_epoch += 1;
                true
            }
            None => false,
        }
    }

    /// Enter while editing: sends `Command::Edit`. Nothing changed cancels the edit; an empty
    /// text or one over the network limit is refused with the box kept as it is.
    pub(super) fn send_edit(&mut self, n: Network, chat_id: String, text: String) -> Out {
        let Some(Target::Edit {
            message_id,
            original,
            ..
        }) = self.ns(n).targets.get(&chat_id).cloned()
        else {
            return Vec::new();
        };
        if text.is_empty() {
            self.push_notice(
                n,
                "EDIT IS EMPTY - press Esc to cancel, or delete the message.",
                true,
            );
            return Vec::new();
        }
        if text == original.trim() {
            self.cancel_target(n);
            self.push_notice(n, "Nothing changed: edit cancelled.", false);
            return Vec::new();
        }
        if !limits::text_fits(n, &text) {
            self.push_notice(n, &too_long(n), true);
            return Vec::new();
        }
        self.cancel_target(n);
        vec![(
            n,
            Command::Edit {
                chat_id,
                message_id,
                text,
            },
        )]
    }

    /// Yes to the delete question: the message goes for everyone.
    pub(super) fn confirm_delete(&mut self, n: Network, chat_id: String, id: String) -> Out {
        let own = self
            .message(n, &id)
            .is_some_and(|m| selectable(m) && m.from_me);
        if !own {
            return Vec::new();
        }
        vec![(
            n,
            Command::Delete {
                chat_id,
                message_id: id,
            },
        )]
    }

    // ---- reactions ----

    /// A click on a reaction chip, or an emoji chosen in the picker: yours is added, or taken
    /// back when you already reacted with it. One reaction per person: another emoji replaces
    /// yours on the network.
    pub fn react(&mut self, n: Network, message_id: &str, emoji: &str) -> Out {
        let Some(m) = self
            .message(n, message_id)
            .filter(|m| selectable(m))
            .cloned()
        else {
            return Vec::new();
        };
        let Some(chat_id) = self.ns(n).open.clone() else {
            return Vec::new();
        };
        if !self.allowed(n, &m, MsgAction::React) {
            return Vec::new();
        }
        let remove = m.reactions.iter().any(|r| r.mine && r.emoji == emoji);
        if !remove {
            self.remember_emoji(emoji);
        }
        vec![(
            n,
            Command::React {
                chat_id,
                message_id: m.id,
                emoji: emoji.to_string(),
                remove,
            },
        )]
    }

    /// Moves an emoji to the front of the recents, in memory and (best effort) in the store.
    pub(super) fn remember_emoji(&mut self, emoji: &str) {
        emoji::touch_recent(&mut self.recents, emoji);
        if let Some(store) = &self.store {
            if let Err(e) = store.touch_recent_emoji(emoji, self.now_ms) {
                chatcli_core::log::error("gui", &format!("recent emoji not saved: {e}"));
            }
        }
    }

    pub(super) fn open_picker(&mut self, n: Network, chat_id: &str, message_id: Option<&str>) {
        self.menu = None;
        self.popup = None;
        self.picker = Some(Picker {
            network: n,
            chat_id: chat_id.to_string(),
            message_id: message_id.map(str::to_string),
            query: String::new(),
            sel: 0,
            tab: PickerTab::Emoji,
        });
    }

    /// The message box's emoji button and Ctrl+E: the picker opens, and the emoji chosen goes
    /// into the draft at the cursor.
    pub fn compose_emoji(&mut self, n: Network) {
        let Some(chat_id) = self.ns(n).open.clone() else {
            return;
        };
        if self.screen() == "chat" && !self.settings_open {
            self.switcher = None;
            self.find = None;
            self.open_picker(n, &chat_id, None);
        }
    }

    /// The emoji the picker shows now, empty when it is closed.
    pub fn picker_items(&self) -> Vec<Pick> {
        self.picker
            .as_ref()
            .map_or_else(Vec::new, |p| emoji::items(&self.recents, &p.query))
    }

    /// The chosen cell, when the picker is open.
    pub fn picker_sel(&self) -> Option<usize> {
        self.picker.as_ref().map(|p| p.sel)
    }

    #[cfg(test)]
    pub fn picker_open(&self) -> bool {
        self.picker.is_some()
    }

    pub fn picker_query(&mut self, text: &str) {
        if let Some(p) = self.picker.as_mut() {
            p.query = text.to_string();
            p.sel = 0;
        }
        if self.picker_tab() == PickerTab::Stickers {
            let shown = self.picker_stickers();
            self.queue_sticker_thumbs(&shown);
        }
    }

    /// How many cells the open tab shows, and how many it has to a row.
    fn picker_grid(&self) -> (usize, usize) {
        match self.picker_tab() {
            PickerTab::Emoji => (self.picker_items().len(), PICKER_COLS),
            PickerTab::Stickers => (self.picker_stickers().len(), STICKER_COLS),
        }
    }

    /// An arrow key in the picker, on a grid `PICKER_COLS` wide. Left and right wrap across
    /// rows; up and down stop at the edges.
    pub fn picker_step(&mut self, dx: isize, dy: isize) {
        let (len, cols) = self.picker_grid();
        let Some(p) = self.picker.as_mut() else {
            return;
        };
        if len == 0 {
            p.sel = 0;
            return;
        }
        let last = (len - 1) as isize;
        let cur = p.sel.min(len - 1) as isize;
        let mut sel = cur + dx + dy * cols as isize;
        if dy != 0 && (sel < 0 || sel > last) {
            sel = cur;
        }
        p.sel = sel.clamp(0, last) as usize;
    }

    pub fn picker_close(&mut self) {
        if self.picker.take().is_some() {
            self.focus_epoch += 1;
        }
    }

    /// Enter, or a click on cell `index`: reacts with that emoji and closes the picker.
    pub fn picker_pick(&mut self, index: usize) -> Out {
        let items = self.picker_items();
        let stickers = self.picker_stickers();
        let Some(p) = self.picker.take() else {
            return Vec::new();
        };
        self.focus_epoch += 1;
        if p.tab == PickerTab::Stickers {
            return match stickers.get(index) {
                Some(s) => self.send_sticker(p.network, s),
                None => Vec::new(),
            };
        }
        let Some(pick) = items.get(index) else {
            return Vec::new();
        };
        match &p.message_id {
            Some(id) => self.react(p.network, id, &pick.emoji.clone()),
            None => {
                self.insert_emoji(p.network, &pick.emoji);
                Vec::new()
            }
        }
    }

    /// The picker as the window draws it: the recents, then the common set or the matches.
    pub fn picker_view(&self) -> Option<PickerView> {
        let p = self.picker.as_ref()?;
        let tabs = p.message_id.is_none() && !self.editing_open(p.network);
        if p.tab == PickerTab::Stickers {
            let sel = p.sel.min(self.picker_stickers().len().saturating_sub(1));
            let (stickers, empty) = self.sticker_cells(sel);
            return Some(PickerView {
                recent: Vec::new(),
                rest: Vec::new(),
                heading: "",
                name: stickers
                    .get(sel)
                    .map_or_else(String::new, |s| format!(":{}", s.name)),
                tab: p.tab.word(),
                tabs,
                stickers,
                hint: "send",
                empty,
            });
        }
        let items = emoji::items(&self.recents, &p.query);
        let sel = p.sel.min(items.len().saturating_sub(1));
        let cell = |i: usize, pick: &Pick| EmojiItem {
            emoji: pick.emoji.clone(),
            name: pick.name.clone(),
            index: i as i32,
            selected: i == sel,
        };
        let split = items.iter().take_while(|p| p.recent).count();
        Some(PickerView {
            recent: items[..split]
                .iter()
                .enumerate()
                .map(|(i, p)| cell(i, p))
                .collect(),
            rest: items[split..]
                .iter()
                .enumerate()
                .map(|(i, p)| cell(split + i, p))
                .collect(),
            heading: if p.query.trim().is_empty() {
                "Common"
            } else {
                "Results"
            },
            name: items.get(sel).map_or(String::new(), |p| p.name.clone()),
            tab: p.tab.word(),
            tabs,
            stickers: Vec::new(),
            hint: if p.message_id.is_none() {
                "insert"
            } else {
                "react"
            },
            empty: String::new(),
        })
    }

    pub fn picker_accept(&mut self) -> Out {
        match self.picker_sel() {
            Some(i) => self.picker_pick(i),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use chatcli_core::model::{Capabilities, ChatSummary, Event, Reaction, Status};
    use chatcli_core::runtime::NoNotifier;
    use chatcli_core::settings::Settings;
    use chatcli_core::store::Store;
    use std::sync::Arc;

    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const N: Network = Network::WhatsApp;

    fn msg(id: &str, who: &str, text: &str) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            chat_id: "a".into(),
            sender: who.into(),
            sender_id: who.to_lowercase(),
            from_me: who == "You",
            ts: T0,
            text: text.into(),
            ..ChatMessage::blank(N)
        }
    }

    /// An online WhatsApp tab with chat `a` open and these messages held, every capability on.
    fn with(msgs: Vec<ChatMessage>) -> GuiApp {
        let store = Store::open_in_memory().unwrap();
        let mut a = GuiApp::new(
            Arc::new(Settings::default()),
            Some(store),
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
            vec![ChatSummary {
                id: "a".into(),
                title: "Chat a".into(),
                ..ChatSummary::blank(N)
            }],
        ));
        a.set_focus(true);
        a.open_chat(N, "a");
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: msgs,
        });
        a
    }

    fn two() -> GuiApp {
        with(vec![
            msg("m1", "Alex", "hello there"),
            msg("m2", "You", "my own"),
        ])
    }

    #[test]
    fn up_selects_the_newest_confirmed_message_and_moves_stop_at_the_ends() {
        let mut pending = msg("local-1", "You", "sending");
        pending.state = MessageState::Pending;
        let mut a = with(vec![
            msg("m1", "Alex", "one"),
            msg("m2", "Alex", "two"),
            msg("m3", "Alex", "three"),
            pending,
        ]);
        assert_eq!(a.selected(N), None);
        assert!(a.select_newest(N));
        assert_eq!(
            a.selected(N),
            Some("m3"),
            "a pending send cannot be selected"
        );
        a.select_step(N, -1);
        assert_eq!(a.selected(N), Some("m2"));
        a.select_step(N, -1);
        a.select_step(N, -1);
        assert_eq!(a.selected(N), Some("m1"), "stops at the first");
        a.select_step(N, 1);
        a.select_step(N, 1);
        a.select_step(N, 1);
        assert_eq!(a.selected(N), Some("m3"), "stops at the last");
        a.select_clear(N);
        assert_eq!(a.selected(N), None);
        let mut empty = with(Vec::new());
        assert!(!empty.select_newest(N));
        empty.select_step(N, -1);
        assert_eq!(empty.selected(N), None);
    }

    #[test]
    fn a_click_on_a_quote_selects_the_quoted_message_if_it_is_held() {
        let mut a = two();
        a.jump_to_held(N, "m1");
        assert_eq!(a.selected(N), Some("m1"));
        assert_eq!(a.select_dir(N), 3, "the window is told to scroll to it");
        // A second click on the same quote, after scrolling away, goes there again.
        let first = a.jump_token(N);
        a.jump_to_held(N, "m1");
        assert_ne!(a.jump_token(N), first, "the window is told to go again");
        a.select_clear(N);
        a.jump_to_held(N, "not-held");
        assert_eq!(a.selected(N), None, "nothing to select");
        assert_eq!(
            a.notice().map(|n| n.text.as_str()),
            Some("That message is not loaded.")
        );
        // A quoted message that was deleted is held, but says so instead.
        let mut gone = msg("m1", "Alex", "");
        gone.state = MessageState::Deleted;
        a.handle_event(Event::MessageChanged(gone));
        a.jump_to_held(N, "m1");
        assert_eq!(a.selected(N), None);
        assert_eq!(
            a.notice().map(|n| n.text.as_str()),
            Some("That message was deleted.")
        );
    }

    #[test]
    fn a_reply_quotes_the_message_and_goes_out_with_the_next_send_only() {
        let mut a = two();
        a.message_action(N, "m1", MsgAction::Reply);
        assert_eq!(a.target_bar(N), ("reply", "Alex".to_string()));
        let out = a.send(N, "answer");
        let Some((_, Command::Send { reply_to, text, .. })) = out.first().cloned() else {
            panic!("a send: {out:?}");
        };
        assert_eq!(text, "answer");
        assert_eq!(
            reply_to,
            Some(QuotedRef {
                id: "m1".into(),
                sender: "Alex".into(),
                sender_id: "alex".into(),
                preview: "hello there".into(),
            })
        );
        assert_eq!(
            a.target_bar(N),
            ("", String::new()),
            "the reply was used up"
        );
        let again = a.send(N, "plain");
        assert!(matches!(&again[0].1, Command::Send { reply_to: None, .. }));
        // Your own message is quoted as "You".
        a.message_action(N, "m2", MsgAction::Reply);
        assert_eq!(a.target_bar(N).1, "You");
    }

    #[test]
    fn esc_cancels_a_reply_and_a_too_long_reply_keeps_it() {
        let mut a = two();
        a.message_action(N, "m1", MsgAction::Reply);
        assert!(a.cancel_target(N));
        assert_eq!(a.target_bar(N).0, "");
        assert!(!a.cancel_target(N), "nothing left to cancel");
        a.message_action(N, "m1", MsgAction::Reply);
        let long = "x".repeat(chatcli_core::limits::WHATSAPP_TEXT_MAX_CHARS + 1);
        assert!(a.send(N, &long).is_empty());
        assert_eq!(a.target_bar(N).0, "reply", "refused sends keep the reply");
    }

    #[test]
    fn the_quote_preview_is_one_line_cut_on_whole_characters() {
        assert_eq!(preview_of("a\n  b\tc"), "a b c");
        let long = "\u{1F600}".repeat(200);
        let p = preview_of(&long);
        assert_eq!(p.chars().count(), 117 + 3);
        assert!(p.ends_with("..."));
        assert_eq!(preview_of("short"), "short");
    }

    #[test]
    fn edit_puts_the_text_in_the_box_and_keeps_the_draft_for_afterwards() {
        let mut a = two();
        a.draft_edited(N, "half typed");
        let before = a.draft_epoch;
        a.message_action(N, "m2", MsgAction::Edit);
        assert_eq!(a.ns(N).draft(), "my own");
        assert!(a.draft_epoch > before, "the box takes the text");
        assert_eq!(a.target_bar(N).0, "edit");
        // Esc: the box has the earlier draft again.
        assert!(a.cancel_target(N));
        assert_eq!(a.ns(N).draft(), "half typed");
        assert_eq!(a.target_bar(N).0, "");
    }

    #[test]
    fn enter_while_editing_sends_an_edit_with_the_rules_of_the_terminal() {
        let mut a = two();
        a.message_action(N, "m2", MsgAction::Edit);
        let out = a.send(N, "  changed  ");
        assert_eq!(
            out,
            vec![(
                N,
                Command::Edit {
                    chat_id: "a".into(),
                    message_id: "m2".into(),
                    text: "changed".into()
                }
            )]
        );
        assert_eq!(a.target_bar(N).0, "", "the edit is over");
        assert!(a.ns(N).data.messages["a"].iter().all(|m| m.id != "local"));
        // Unchanged text cancels with a notice and sends nothing.
        a.message_action(N, "m2", MsgAction::Edit);
        assert!(a.send(N, "my own").is_empty());
        assert_eq!(a.target_bar(N).0, "");
        assert!(a
            .notice()
            .is_some_and(|n| n.text.contains("Nothing changed")));
        // An empty edit is refused and the edit stays.
        a.message_action(N, "m2", MsgAction::Edit);
        assert!(a.send(N, "   ").is_empty());
        assert_eq!(a.target_bar(N).0, "edit");
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text.starts_with("EDIT IS EMPTY")));
        // Too long: refused, the edit stays.
        let long = "x".repeat(chatcli_core::limits::WHATSAPP_TEXT_MAX_CHARS + 1);
        assert!(a.send(N, &long).is_empty());
        assert!(a
            .notice()
            .is_some_and(|n| n.text.starts_with("MESSAGE TOO LONG")));
        assert_eq!(a.target_bar(N).0, "edit");
    }

    #[test]
    fn edit_and_delete_are_for_your_own_messages_and_need_the_network_to_support_them() {
        let mut a = two();
        a.message_action(N, "m1", MsgAction::Edit);
        assert_eq!(a.target_bar(N).0, "");
        assert!(a
            .notice()
            .is_some_and(|n| n.text == "Only your own messages can be edited."));
        a.message_action(N, "m1", MsgAction::Delete);
        assert!(a.prompt_view().is_none());
        assert!(a
            .notice()
            .is_some_and(|n| n.text == "Only your own messages can be deleted."));
        // A network that cannot do it: the notice names the feature and the network.
        let mut caps = Capabilities::all();
        caps.edit = false;
        caps.react = false;
        a.handle_event(Event::Capabilities { network: N, caps });
        a.message_action(N, "m2", MsgAction::Edit);
        assert!(a
            .notice()
            .is_some_and(|n| n.text == "Editing is not available on WhatsApp."));
        assert!(a.react(N, "m1", "\u{1F44D}").is_empty());
        assert!(a
            .notice()
            .is_some_and(|n| n.text == "Reactions is not available on WhatsApp."));
        assert!(a.picker_items().is_empty());
        a.message_action(N, "m1", MsgAction::React);
        assert!(
            !a.picker_open(),
            "no picker where reactions are not offered"
        );
    }

    #[test]
    fn delete_asks_first_and_only_yes_deletes() {
        let mut a = two();
        a.message_action(N, "m2", MsgAction::Delete);
        let v = a.prompt_view().expect("a question");
        assert_eq!(v.title, "Delete for everyone?");
        assert!(v.danger);
        assert!(a.prompt_no().is_empty());
        assert!(a.prompt_view().is_none());
        a.message_action(N, "m2", MsgAction::Delete);
        assert_eq!(
            a.prompt_yes(),
            vec![(
                N,
                Command::Delete {
                    chat_id: "a".into(),
                    message_id: "m2".into()
                }
            )]
        );
        assert!(a.prompt_view().is_none());
    }

    #[test]
    fn a_delete_question_about_a_message_that_went_away_is_dropped() {
        let mut a = two();
        a.message_action(N, "m2", MsgAction::Delete);
        let mut gone = msg("m2", "You", "");
        gone.state = MessageState::Deleted;
        a.handle_event(Event::MessageChanged(gone));
        assert!(a.prompt_view().is_none());
    }

    #[test]
    fn a_reaction_is_added_taken_back_or_replaced_by_the_same_rule_as_the_terminal() {
        let mut a = two();
        let thumbs = "\u{1F44D}";
        let heart = "\u{2764}\u{FE0F}";
        let sent = |out: &Out| match out.first() {
            Some((_, Command::React { emoji, remove, .. })) => Some((emoji.clone(), *remove)),
            _ => None,
        };
        assert_eq!(
            sent(&a.react(N, "m1", thumbs)),
            Some((thumbs.to_string(), false))
        );
        // Yours is on the message now: choosing it again takes it back.
        let mut m = msg("m1", "Alex", "hello there");
        m.reactions = vec![Reaction {
            emoji: thumbs.into(),
            count: 2,
            mine: true,
        }];
        a.handle_event(Event::MessageChanged(m));
        assert_eq!(
            sent(&a.react(N, "m1", thumbs)),
            Some((thumbs.to_string(), true))
        );
        // Another emoji is set (the network replaces yours), not removed.
        assert_eq!(
            sent(&a.react(N, "m1", heart)),
            Some((heart.to_string(), false))
        );
        // Somebody else's reaction with the same emoji is not yours to take back.
        let mut other = msg("m2", "You", "my own");
        other.reactions = vec![Reaction {
            emoji: heart.into(),
            count: 1,
            mine: false,
        }];
        a.handle_event(Event::MessageChanged(other));
        assert_eq!(
            sent(&a.react(N, "m2", heart)),
            Some((heart.to_string(), false))
        );
        assert!(a.react(N, "nope", thumbs).is_empty());
    }

    #[test]
    fn the_picker_lists_recents_first_searches_and_reacts_with_the_chosen_cell() {
        let mut a = two();
        let fire = "\u{1F525}";
        a.react(N, "m1", fire);
        assert_eq!(a.recents[0], fire, "a reaction is remembered");
        a.message_action(N, "m1", MsgAction::React);
        assert!(a.picker_open());
        let items = a.picker_items();
        assert_eq!((items[0].emoji.as_str(), items[0].recent), (fire, true));
        // Typing searches every emoji; the choice starts at the first hit.
        a.picker_query("tada");
        assert_eq!(a.picker_items()[0].emoji, "\u{1F389}");
        assert_eq!(a.picker_sel(), Some(0));
        let out = a.picker_accept();
        assert!(matches!(
            &out[0].1,
            Command::React { emoji, remove: false, message_id, .. }
                if emoji == "\u{1F389}" && message_id == "m1"
        ));
        assert!(!a.picker_open(), "choosing closes the picker");
        assert_eq!(a.recents[0], "\u{1F389}");
        // Esc closes without reacting.
        a.message_action(N, "m1", MsgAction::React);
        a.picker_close();
        assert!(!a.picker_open());
        assert!(a.picker_accept().is_empty());
    }

    #[test]
    fn picker_arrows_move_on_an_eight_wide_grid() {
        let mut a = two();
        a.message_action(N, "m1", MsgAction::React);
        let len = a.picker_items().len();
        assert!(len > PICKER_COLS * 2);
        a.picker_step(1, 0);
        assert_eq!(a.picker_sel(), Some(1));
        a.picker_step(0, 1);
        assert_eq!(a.picker_sel(), Some(1 + PICKER_COLS));
        a.picker_step(0, -1);
        a.picker_step(0, -1);
        assert_eq!(a.picker_sel(), Some(1), "up off the top stays put");
        a.picker_step(-1, 0);
        a.picker_step(-1, 0);
        assert_eq!(a.picker_sel(), Some(0), "left stops at the first");
        a.picker_step(0, 1000);
        assert_eq!(a.picker_sel(), Some(0), "down off the bottom stays put");
        for _ in 0..len + 5 {
            a.picker_step(1, 0);
        }
        assert_eq!(a.picker_sel(), Some(len - 1));
    }

    #[test]
    fn the_selection_moves_to_a_neighbour_when_its_message_goes_away() {
        let mut a = with(vec![
            msg("m1", "Alex", "one"),
            msg("m2", "You", "two"),
            msg("m3", "Alex", "three"),
        ]);
        a.select_newest(N);
        a.select_step(N, -1);
        assert_eq!(a.selected(N), Some("m2"));
        let mut gone = msg("m2", "You", "");
        gone.state = MessageState::Deleted;
        a.handle_event(Event::MessageChanged(gone));
        assert_eq!(a.selected(N), Some("m1"), "the one before it");
        // Everything gone: selection ends.
        for id in ["m1", "m3"] {
            let mut m = msg(id, "You", "");
            m.state = MessageState::Deleted;
            a.handle_event(Event::MessageChanged(m));
        }
        assert_eq!(a.selected(N), None);
    }

    #[test]
    fn switching_chats_drops_the_selection_and_each_chat_keeps_its_own_reply() {
        let mut a = two();
        a.handle_event(Event::Chats(
            N,
            vec![
                ChatSummary {
                    id: "a".into(),
                    title: "Chat a".into(),
                    ..ChatSummary::blank(N)
                },
                ChatSummary {
                    id: "b".into(),
                    title: "Chat b".into(),
                    ..ChatSummary::blank(N)
                },
            ],
        ));
        a.select_newest(N);
        a.message_action(N, "m1", MsgAction::Reply);
        a.open_chat(N, "b");
        assert_eq!(a.target_bar(N).0, "", "chat b has no reply");
        assert_eq!(a.selected(N), None);
        a.open_chat(N, "a");
        assert_eq!(a.target_bar(N).0, "reply", "chat a still does");
    }

    #[test]
    fn nearest_selectable_prefers_the_one_before() {
        let list = vec![msg("a", "x", ""), msg("b", "x", ""), msg("c", "x", "")];
        assert_eq!(nearest_selectable(&list, Some("b")).as_deref(), Some("a"));
        assert_eq!(nearest_selectable(&list, Some("a")).as_deref(), Some("b"));
        assert_eq!(nearest_selectable(&list, None).as_deref(), Some("c"));
        assert_eq!(nearest_selectable(&[], Some("a")), None);
    }

    #[test]
    fn the_more_menu_copies_the_text_and_the_links_and_says_so_when_there_is_nothing() {
        let mut a = with(vec![
            msg(
                "m1",
                "Alex",
                "see https://example.com/a and https://example.org/b now",
            ),
            msg("m2", "Alex", "one https://example.com/only"),
            msg("m3", "Alex", ""),
        ]);
        a.message_menu_open(N, "m1", 10.0, 20.0);
        let (x, y, rows) = a.menu_view().expect("a menu");
        assert_eq!((x, y), (10.0, 20.0));
        assert_eq!(rows, [("copy", "Copy text"), ("copylink", "Copy links")]);
        assert_eq!(a.menu_label(), "Message actions");
        a.menu_pick("copylink");
        assert_eq!(
            a.take_copy(),
            Some((
                N,
                "https://example.com/a\nhttps://example.org/b".to_string()
            ))
        );
        assert!(a.menu_view().is_none(), "a choice closes the menu");
        a.message_menu_open(N, "m1", 0.0, 0.0);
        a.menu_pick("copy");
        assert_eq!(
            a.take_copy().map(|c| c.1),
            Some("see https://example.com/a and https://example.org/b now".to_string())
        );
        // One link reads in the singular.
        a.message_menu_open(N, "m2", 0.0, 0.0);
        assert_eq!(a.menu_view().map(|v| v.2[1].1), Some("Copy link"));
        a.menu_close();
        // Nothing to copy: no menu, one line.
        a.message_menu_open(N, "m3", 0.0, 0.0);
        assert!(a.menu_view().is_none());
        assert!(a
            .notice()
            .is_some_and(|n| n.text == "Nothing to copy in this message."));
        // The key does the first row at once.
        a.message_action(N, "m2", MsgAction::Copy);
        assert_eq!(
            a.take_copy().map(|c| c.1),
            Some("one https://example.com/only".into())
        );
        // An unknown word and a message that went away do nothing.
        a.message_menu_open(N, "m1", 0.0, 0.0);
        assert!(a.menu_pick("nope").is_empty() && a.take_copy().is_none());
        // A chat's own menu keeps its label.
        a.menu_open(N, "a", 0.0, 0.0);
        assert_eq!(a.menu_label(), "Chat actions");
    }
}
