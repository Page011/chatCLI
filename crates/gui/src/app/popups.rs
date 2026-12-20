//! The message box's lists and a group's members: the `@name` and `:shortcode` lists above the
//! box, the people chosen into a draft, the emoji picker's insert at the cursor, and the members
//! panel. The terminal app's rules (`crates/tui/src/app/msg.rs`, `app.rs`) in plain state; the
//! terminal has no members panel, so that part reuses its ask-once-and-cache rules.

use chatcli_client::state::MEMBERS_MAX;
use chatcli_core::model::{Command, Network, PersonRef};

use super::{GuiApp, Out};
use crate::compose::{self, Kind, Popup};
use crate::emoji;
use crate::view::{MemberItem, MembersView, PopupLine, PopupView};

/// Members that get their profile photo asked for while the panel is open.
pub(super) const PHOTO_MEMBERS: usize = 60;

/// `at` moved back to the nearest character edge of `text`, and kept inside it.
fn edge(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

impl GuiApp {
    // ---- the message box's cursor and text ----

    /// The cursor of the message box moved (or its text changed): the lists follow it.
    pub fn draft_cursor(&mut self, n: Network, bytes: usize) -> Out {
        self.box_cursor = bytes;
        self.refresh_popup(n)
    }

    /// The box takes `text` from the app, with the cursor at `cursor` bytes.
    pub(super) fn draft_set(&mut self, n: Network, text: String, cursor: usize) {
        let ns = self.ns_mut(n);
        let Some(chat_id) = ns.open.clone() else {
            return;
        };
        if text.is_empty() {
            ns.drafts.remove(&chat_id);
        } else {
            ns.drafts.insert(chat_id, text);
        }
        self.box_cursor = cursor;
        self.draft_epoch += 1;
        self.cursor_epoch += 1;
    }

    /// Puts `text` in the open chat's box, the cursor at its end (the screenshot walk).
    pub fn fill_draft(&mut self, n: Network, text: &str) -> Out {
        self.draft_set(n, text.to_string(), text.len());
        self.popup_closed = false;
        self.refresh_popup(n)
    }

    /// The emoji picker was opened from the message box and an emoji was chosen: it goes in at
    /// the cursor.
    pub(super) fn insert_emoji(&mut self, n: Network, emoji: &str) {
        let text = self.ns(n).draft().to_string();
        let at = edge(&text, self.box_cursor);
        let mut out = String::with_capacity(text.len() + emoji.len());
        out.push_str(&text[..at]);
        out.push_str(emoji);
        out.push_str(&text[at..]);
        self.draft_set(n, out, at + emoji.len());
        self.remember_emoji(emoji);
    }

    // ---- the @name and :shortcode lists ----

    /// Opens, updates or closes the list from the text before the cursor. `:shortcode` is tried
    /// first, then `@name`. Asks for the group's members the first time an `@` is typed in it.
    pub(super) fn refresh_popup(&mut self, n: Network) -> Out {
        if self.popup_closed
            || n != self.active
            || self.settings_open
            || self.find.is_some()
            || self.ns(n).data.panel()
            || self.ns(n).open.is_none()
        {
            self.popup = None;
            return Vec::new();
        }
        let text = self.ns(n).draft().to_string();
        let before = &text[..edge(&text, self.box_cursor)];
        // One character after the colon asks for stickers (`:L`), two also for emoji.
        if let Some(query) = emoji::colon_query(before, 1) {
            let query = query.to_string();
            if self.same_popup(Kind::Emoji, &query) {
                return Vec::new();
            }
            // An edit waiting in the box takes no sticker: emoji only.
            let stickers: Vec<_> = if self.editing_open(n) {
                Vec::new()
            } else {
                self.refresh_library();
                self.library
                    .matching(&query, crate::stickers::SUGGESTIONS)
                    .into_iter()
                    .cloned()
                    .collect()
            };
            self.queue_sticker_thumbs(&stickers);
            // Sticker rows first, then the emoji.
            let mut items: Vec<_> = stickers.iter().map(compose::sticker_item).collect();
            if query.chars().count() >= 2 {
                items.extend(compose::emoji_items(&query));
            }
            if !items.is_empty() {
                self.popup = Some(Popup {
                    kind: Kind::Emoji,
                    items,
                    sel: 0,
                    // The colon plus what was typed after it: all ASCII.
                    replace: 1 + query.len(),
                    query,
                });
                return Vec::new();
            }
            // Nothing for a single character: the `@name` rule below still applies.
            if query.chars().count() >= 2 {
                self.popup = None;
                return Vec::new();
            }
        }
        self.refresh_mention(n, before)
    }

    fn same_popup(&self, kind: Kind, query: &str) -> bool {
        self.popup
            .as_ref()
            .is_some_and(|p| p.kind == kind && p.query == query)
    }

    fn refresh_mention(&mut self, n: Network, before: &str) -> Out {
        let Some(query) = compose::mention_query(before).map(str::to_string) else {
            self.popup = None;
            return Vec::new();
        };
        if !self.ns(n).open_is_group() {
            self.popup = None;
            return Vec::new();
        }
        let out = self.ask_members(n);
        // Only the `@`: nothing to match yet.
        if query.is_empty() {
            self.popup = None;
            return out;
        }
        if self.same_popup(Kind::Mention, &query) {
            return out;
        }
        let ns = self.ns(n);
        let members = ns
            .open
            .as_ref()
            .and_then(|c| ns.data.members.get(c))
            .map_or(&[][..], Vec::as_slice);
        let items = compose::suggest_members(members, &query, compose::MENTION_ITEMS);
        self.popup = (!items.is_empty()).then(|| Popup {
            kind: Kind::Mention,
            items,
            sel: 0,
            replace: 1 + query.len(),
            query,
        });
        out
    }

    /// Up or Down in the list, wrapping.
    pub fn popup_step(&mut self, delta: isize) {
        if let Some(p) = self.popup.as_mut() {
            p.step(delta);
        }
    }

    /// Esc: the list closes and stays closed until the text is edited.
    pub fn popup_close(&mut self) {
        if self.popup.take().is_some() {
            self.popup_closed = true;
        }
    }

    #[cfg(test)]
    pub fn popup(&self) -> Option<&Popup> {
        self.popup.as_ref()
    }

    /// Enter or Tab, or a click: the chosen line replaces what was typed. A mention remembers
    /// who it stands for, so the send can make it a real one.
    pub fn popup_accept(&mut self) -> Out {
        let n = self.active;
        let Some(p) = self.popup.take() else {
            return Vec::new();
        };
        let (Some(item), Some(chat_id)) = (p.items.get(p.sel).cloned(), self.ns(n).open.clone())
        else {
            return Vec::new();
        };
        let text = self.ns(n).draft().to_string();
        let (new, cursor) =
            compose::replace_before(&text, self.box_cursor, p.replace, &item.insert);
        // A sticker goes at once, and the typed `:name` leaves the box.
        if let Some(sticker) = &item.sticker {
            if self.editing_open(n) {
                return Vec::new();
            }
            self.draft_set(n, new, cursor);
            self.focus_epoch += 1;
            return self.send_sticker(n, sticker);
        }
        match item.person {
            Some(person) => self
                .ns_mut(n)
                .mentions
                .entry(chat_id)
                .or_default()
                .push(person),
            None => self.remember_emoji(&item.insert),
        }
        self.draft_set(n, new, cursor);
        self.focus_epoch += 1;
        Vec::new()
    }

    /// Backspace in the message box: a picked `@Name ` right before the cursor, or around it, goes
    /// whole, as in Discord, so a half name is never left in the text. True when it did that and
    /// the box must not delete a letter as well.
    pub fn mention_backspace(&mut self) -> bool {
        let n = self.active;
        let ns = self.ns(n);
        let Some(chat_id) = ns.open.clone() else {
            return false;
        };
        let text = ns.draft().to_string();
        let Some((from, to)) = ns
            .mentions
            .get(&chat_id)
            .and_then(|chosen| compose::mention_span_at(&text, self.box_cursor, chosen))
        else {
            return false;
        };
        let new = format!("{}{}", &text[..from], &text[to..]);
        self.draft_set(n, new.clone(), from);
        self.popup_closed = false;
        self.refresh_popup(n);
        true
    }

    /// A click on line `index`.
    pub fn popup_pick(&mut self, index: usize) -> Out {
        if let Some(p) = self.popup.as_mut() {
            p.sel = index.min(p.items.len().saturating_sub(1));
        }
        self.popup_accept()
    }

    pub fn popup_view(&self) -> Option<PopupView> {
        let p = self.popup.as_ref()?;
        let with_stickers = p.items.iter().any(|i| i.sticker.is_some());
        Some(PopupView {
            title: if with_stickers {
                "Stickers and emoji"
            } else {
                p.kind.title()
            },
            rows: p
                .items
                .iter()
                .enumerate()
                .map(|(i, item)| PopupLine {
                    label: item.label.clone(),
                    detail: item.detail.clone(),
                    index: i as i32,
                    selected: i == p.sel,
                    sticker: item.sticker.as_ref().map(|s| s.key.clone()),
                    has_thumb: item
                        .sticker
                        .as_ref()
                        .is_some_and(|s| self.library.thumb(&s.key).is_some()),
                })
                .collect(),
        })
    }

    // ---- members ----

    /// The open group's members are asked of the backend once per session (a Graph call per
    /// ask), after the store's copy is shown at once.
    pub(super) fn ask_members(&mut self, n: Network) -> Out {
        let store = self.store.clone();
        let ns = self.ns_mut(n);
        let Some(chat_id) = ns.open.clone().filter(|_| ns.open_is_group()) else {
            return Vec::new();
        };
        if !ns.data.first_members_ask(&chat_id) {
            return Vec::new();
        }
        let cached = store
            .and_then(|s| s.members(n, &chat_id, MEMBERS_MAX as u32).ok())
            .filter(|rows| !rows.is_empty());
        if let Some(rows) = cached {
            ns.data.seed_members(&chat_id, rows);
        }
        vec![(n, Command::LoadMembers { chat_id })]
    }

    /// `Event::Members`. A failure is kept for the panel, and shown as a notice unless the
    /// panel shows this chat's members (an `@` asked with the panel closed or on another tab);
    /// the `@name` list fills in as members arrive.
    pub(super) fn members_arrived(
        &mut self,
        n: Network,
        chat_id: String,
        members: Vec<PersonRef>,
        error: Option<String>,
    ) -> Out {
        let shown = n == self.active
            && self.ns(n).open.as_deref() == Some(chat_id.as_str())
            && self.members_view(n).is_some();
        let ns = self.ns_mut(n);
        match error {
            Some(e) => {
                ns.members_error.insert(chat_id, e.clone());
                if !shown {
                    self.push_notice(n, &e, true);
                }
                return Vec::new();
            }
            None => {
                ns.members_error.remove(&chat_id);
                ns.data.apply_members(chat_id.clone(), members);
            }
        }
        let current = n == self.active && self.ns(n).open.as_deref() == Some(chat_id.as_str());
        if current && !self.popup_closed {
            self.refresh_popup(n)
        } else {
            Vec::new()
        }
    }

    /// The panel as it is drawn: you first, then the others by name. A member is you when they
    /// sent one of the messages held that is yours (the network ids agree).
    pub fn members_view(&self, n: Network) -> Option<MembersView> {
        let ns = self.ns(n);
        let chat_id = ns.open.as_ref().filter(|_| {
            self.panel_open()
                && ns.open_is_group()
                && self.panel_tab(n) == super::panel::Tab::Members
        })?;
        let held = ns.data.members.get(chat_id);
        let error = ns.members_error.get(chat_id);
        let me: Vec<&str> = ns
            .data
            .messages
            .get(chat_id)
            .into_iter()
            .flatten()
            .filter(|m| m.from_me && !m.sender_id.is_empty())
            .map(|m| m.sender_id.as_str())
            .collect();
        let mut rows: Vec<MemberItem> = held
            .into_iter()
            .flatten()
            .map(|p| self.member_item(n, p, me.contains(&p.id.as_str())))
            .collect();
        rows.sort_by_key(|r| (!r.you, r.name.to_lowercase()));
        let (state, note) = match (rows.is_empty(), held.is_some(), error) {
            (false, _, _) => ("ready", String::new()),
            (true, _, Some(e)) => ("error", format!("MEMBERS FAILED - {e}")),
            (true, true, None) => ("empty", "No members listed.".to_string()),
            (true, false, None) => ("loading", "Loading members...".to_string()),
        };
        Some(MembersView {
            state,
            note,
            count: rows.len(),
            rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chatcli_core::model::{
        Capabilities, ChatKind, ChatMessage, ChatSummary, Event, Network, Status,
    };
    use chatcli_core::runtime::NoNotifier;
    use chatcli_core::settings::Settings;
    use chatcli_core::store::Store;

    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const N: Network = Network::WhatsApp;

    fn person(id: &str, name: &str) -> PersonRef {
        PersonRef {
            id: id.into(),
            name: name.into(),
        }
    }

    fn members() -> Vec<PersonRef> {
        vec![
            person("p1", "Sam Sample"),
            person("p2", "Alex Example"),
            person("p3", "Riley Sample"),
        ]
    }

    /// An online WhatsApp tab with a group `g` and a direct chat `d`, `g` open, a store behind.
    fn app_with(store: Store) -> GuiApp {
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
        let chat = |id: &str, kind| ChatSummary {
            id: id.into(),
            title: format!("Chat {id}"),
            kind,
            last_ts: Some(T0),
            ..ChatSummary::blank(N)
        };
        a.handle_event(Event::Chats(
            N,
            vec![chat("g", ChatKind::Group), chat("d", ChatKind::Direct)],
        ));
        a.set_focus(true);
        a.open_chat(N, "g");
        a
    }

    fn app() -> GuiApp {
        app_with(Store::open_in_memory().expect("a store"))
    }

    /// Types `text` at the end of the box the way the window reports it: the text, then the
    /// cursor.
    fn type_at_end(a: &mut GuiApp, text: &str) -> Out {
        let mut out = a.draft_edited(N, text);
        out.extend(a.draft_cursor(N, text.len()));
        out
    }

    fn load_members(a: &mut GuiApp) {
        a.handle_event(Event::Members {
            network: N,
            chat_id: "g".into(),
            members: members(),
            error: None,
        });
    }

    fn load_cmds(out: &Out) -> usize {
        out.iter()
            .filter(|(_, c)| matches!(c, Command::LoadMembers { .. }))
            .count()
    }

    #[test]
    fn the_first_at_in_a_group_asks_for_members_once_and_shows_the_cached_ones_at_once() {
        let store = Store::open_in_memory().expect("a store");
        store
            .replace_members(N, "g", &members())
            .expect("cached members");
        let mut a = app_with(store);
        // Opening the chat already showed the cached copy.
        assert_eq!(a.ns(N).data.members["g"].len(), 3);
        let out = type_at_end(&mut a, "hi @");
        assert_eq!(load_cmds(&out), 1);
        assert!(a.popup().is_none(), "only the @: nothing to match yet");
        let out = type_at_end(&mut a, "hi @sa");
        assert_eq!(load_cmds(&out), 0, "once per chat per session");
        let p = a.popup().expect("a list");
        assert_eq!(p.kind, Kind::Mention);
        assert_eq!(p.items.len(), 2, "Sam and Riley (their surname)");
        assert_eq!(p.items[0].label, "Sam Sample");
    }

    #[test]
    fn a_direct_chat_never_opens_a_mention_list_or_asks() {
        let mut a = app();
        a.open_chat(N, "d");
        let out = type_at_end(&mut a, "@sa");
        assert!(a.popup().is_none() && load_cmds(&out) == 0);
        assert!(a.panel_toggle(N).is_empty() && a.members_view(N).is_none());
    }

    #[test]
    fn members_arriving_fill_a_list_that_was_empty_but_not_one_closed_with_esc() {
        let mut a = app();
        type_at_end(&mut a, "@al");
        assert!(a.popup().is_none(), "no members yet");
        load_members(&mut a);
        assert_eq!(
            a.popup().map(|p| p.items[0].label.as_str()),
            Some("Alex Example")
        );
        a.popup_close();
        a.draft_cursor(N, 3);
        assert!(
            a.popup().is_none(),
            "Esc keeps it closed until the text is edited"
        );
        load_members(&mut a);
        assert!(a.popup().is_none(), "even when members arrive again");
        a.draft_edited(N, "@ale");
        a.draft_cursor(N, 4);
        assert!(a.popup().is_some());
    }

    #[test]
    fn a_pick_inserts_the_name_with_a_space_and_the_send_carries_the_mention() {
        let mut a = app();
        load_members(&mut a);
        type_at_end(&mut a, "hi @al");
        a.popup_step(1);
        a.popup_step(-1);
        a.popup_accept();
        assert_eq!(a.ns(N).draft(), "hi @Alex Example ");
        assert_eq!(a.box_cursor, "hi @Alex Example ".len());
        assert!(
            a.popup().is_none(),
            "the list does not open again on the space"
        );
        a.draft_edited(N, "hi @Alex Example there");
        let out = a.send(N, "hi @Alex Example there");
        let Some((_, Command::Send { mentions, text, .. })) = out.first().cloned() else {
            panic!("a send: {out:?}");
        };
        assert_eq!(text, "hi @Alex Example there");
        assert_eq!(mentions, vec![person("p2", "Alex Example")]);
        let held = &a.ns(N).data.messages["g"];
        assert_eq!(held.last().map(|m| m.mentions.len()), Some(1));
        // The chosen people were used up: the next message carries none.
        let again = a.send(N, "@Alex Example again");
        assert!(matches!(&again[0].1, Command::Send { mentions, .. } if mentions.is_empty()));
    }

    #[test]
    fn backspace_after_a_picked_name_takes_it_whole_and_a_typed_at_is_an_ordinary_backspace() {
        let mut a = app();
        load_members(&mut a);
        type_at_end(&mut a, "hi @al");
        a.popup_accept();
        assert_eq!(a.ns(N).draft(), "hi @Alex Example ");
        // The cursor is right after the picked name and its space.
        assert!(a.mention_backspace());
        assert_eq!(a.ns(N).draft(), "hi ");
        assert_eq!(a.box_cursor, 3);
        assert!(
            !a.mention_backspace(),
            "plain text: the box deletes a letter itself"
        );

        // In the middle of the name, with text after it.
        type_at_end(&mut a, "x @al");
        a.popup_accept();
        a.draft_edited(N, "hi x @Alex Example there");
        a.box_cursor = "hi x @Alex Ex".len();
        assert!(a.mention_backspace());
        assert_eq!(a.ns(N).draft(), "hi x there");
        assert_eq!(a.box_cursor, "hi x ".len());

        // The same words typed by hand, never picked, are deleted a letter at a time.
        let mut b = app();
        load_members(&mut b);
        b.draft_edited(N, "hi @Alex Example ");
        b.box_cursor = "hi @Alex Example ".len();
        assert!(!b.mention_backspace());
        assert_eq!(b.ns(N).draft(), "hi @Alex Example ");
    }

    #[test]
    fn a_name_edited_after_the_pick_is_no_longer_a_mention() {
        let mut a = app();
        load_members(&mut a);
        type_at_end(&mut a, "@sa");
        a.popup_accept();
        // The name is cut short afterwards.
        let out = a.send(N, "@Sam Sampl hello");
        assert!(matches!(&out[0].1, Command::Send { mentions, .. } if mentions.is_empty()));
        // Picking two people sends both, in the order chosen.
        type_at_end(&mut a, "@al");
        a.popup_accept();
        type_at_end(&mut a, "@Alex Example @ri");
        a.popup_accept();
        let out = a.send(N, "@Alex Example @Riley Sample ok");
        let Command::Send { mentions, .. } = &out[0].1 else {
            panic!("a send");
        };
        assert_eq!(
            mentions.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["p2", "p3"]
        );
    }

    #[test]
    fn the_colon_list_replaces_the_word_and_remembers_the_emoji_and_a_time_opens_nothing() {
        let mut a = app();
        type_at_end(&mut a, "ok at 10:30");
        assert!(a.popup().is_none());
        type_at_end(&mut a, "nice :sm");
        let p = a.popup().expect("an emoji list");
        assert_eq!(p.kind, Kind::Emoji);
        let first = p.items[0].insert.clone();
        a.popup_step(1);
        a.popup_step(-1);
        a.popup_accept();
        assert_eq!(a.ns(N).draft(), format!("nice {first}"));
        assert_eq!(a.recents[0], first, "the choice is remembered");
        // In the middle of the text, only the word before the cursor is replaced.
        a.draft_set(N, "x :sm and more".into(), 5);
        a.popup_closed = false;
        a.draft_edited(N, "x :sm and more");
        a.draft_cursor(N, 5);
        assert!(a.popup().is_some());
        a.popup_accept();
        assert!(a.ns(N).draft().ends_with(" and more"));
        assert!(a.ns(N).draft().starts_with("x "));
    }

    #[test]
    fn a_click_picks_that_line_and_up_wraps_to_the_last() {
        let mut a = app();
        type_at_end(&mut a, ":sm");
        let len = a.popup().map_or(0, |p| p.items.len());
        a.popup_step(-1);
        assert_eq!(a.popup().map(|p| p.sel), Some(len - 1));
        let want = a
            .popup()
            .map(|p| p.items[1].insert.clone())
            .expect("a list");
        a.popup_pick(1);
        assert_eq!(a.ns(N).draft(), want);
        assert!(a.popup_view().is_none());
    }

    #[test]
    fn the_view_has_a_title_and_marks_the_choice() {
        let mut a = app();
        type_at_end(&mut a, ":sm");
        a.popup_step(1);
        let v = a.popup_view().expect("a view");
        assert_eq!(v.title, "Emoji");
        assert!(v.rows[1].selected && !v.rows[0].selected);
        assert!(v.rows[0].detail.starts_with(':'));
    }

    #[test]
    fn the_emoji_button_inserts_at_the_cursor_and_remembers_it() {
        let mut a = app();
        a.draft_edited(N, "hello world");
        a.draft_cursor(N, 5);
        a.compose_emoji(N);
        assert!(a.picker_open());
        a.picker_query("tada");
        let epoch = a.cursor_epoch;
        a.picker_accept();
        assert_eq!(a.ns(N).draft(), "hello\u{1F389} world");
        assert_eq!(a.box_cursor, "hello\u{1F389}".len());
        assert!(
            a.cursor_epoch > epoch,
            "the box is told where the cursor goes"
        );
        assert_eq!(a.recents[0], "\u{1F389}");
        assert!(!a.picker_open());
    }

    #[test]
    fn opening_the_panel_asks_once_and_the_choice_stays_when_the_chat_changes() {
        let mut a = app();
        let out = a.panel_toggle(N);
        assert!(a.panel_open() && load_cmds(&out) == 1);
        assert_eq!(a.members_view(N).map(|v| v.state), Some("loading"));
        load_members(&mut a);
        let v = a.members_view(N).expect("the panel");
        assert_eq!((v.state, v.count), ("ready", 3));
        assert_eq!(v.rows[0].name, "Alex Example", "by name");
        // Closed and opened again: not asked again.
        a.panel_toggle(N);
        assert!(a.members_view(N).is_none());
        assert_eq!(load_cmds(&a.panel_toggle(N)), 0);
        // A direct chat has no panel, a second group is asked for as it opens.
        a.open_chat(N, "d");
        assert!(a.panel_open() && a.members_view(N).is_none());
        a.handle_event(Event::Chats(
            N,
            vec![
                ChatSummary {
                    id: "g".into(),
                    kind: ChatKind::Group,
                    ..ChatSummary::blank(N)
                },
                ChatSummary {
                    id: "g2".into(),
                    kind: ChatKind::Group,
                    ..ChatSummary::blank(N)
                },
            ],
        ));
        let out = a.open_chat(N, "g2");
        assert_eq!(load_cmds(&out), 1);
        let out = a.open_chat(N, "g");
        assert_eq!(load_cmds(&out), 0, "g was asked already");
    }

    #[test]
    fn a_failed_ask_shows_in_the_panel_and_opening_it_again_asks_again() {
        let mut a = app();
        a.panel_toggle(N);
        a.handle_event(Event::Members {
            network: N,
            chat_id: "g".into(),
            members: Vec::new(),
            error: Some("not allowed".into()),
        });
        let v = a.members_view(N).expect("the panel");
        assert_eq!(
            (v.state, v.note.as_str()),
            ("error", "MEMBERS FAILED - not allowed")
        );
        assert!(
            a.notice().is_none(),
            "the panel says it, not the notice line"
        );
        a.panel_toggle(N);
        let out = a.panel_toggle(N);
        assert_eq!(load_cmds(&out), 1);
        assert_eq!(a.members_view(N).map(|v| v.state), Some("loading"));
        // With the panel closed a failure is a notice, as in the terminal.
        let mut b = app();
        b.handle_event(Event::Members {
            network: N,
            chat_id: "g".into(),
            members: Vec::new(),
            error: Some("not allowed".into()),
        });
        assert!(b.notice().is_some_and(|n| n.is_error));
        // With the panel on another tab the list cannot say it: a notice does.
        let mut d = app();
        d.panel_toggle(N);
        d.panel_tab_picked(N, "media");
        d.handle_event(Event::Members {
            network: N,
            chat_id: "g".into(),
            members: Vec::new(),
            error: Some("not allowed".into()),
        });
        assert!(d.notice().is_some_and(|n| n.is_error));
        // A group with nobody listed says so.
        let mut c = app();
        c.panel_toggle(N);
        c.handle_event(Event::Members {
            network: N,
            chat_id: "g".into(),
            members: Vec::new(),
            error: None,
        });
        assert_eq!(c.members_view(N).map(|v| v.state), Some("empty"));
    }

    #[test]
    fn you_come_first_when_the_network_ids_say_which_member_you_are() {
        let mut a = app();
        a.panel_toggle(N);
        load_members(&mut a);
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "g".into(),
            messages: vec![ChatMessage {
                id: "m1".into(),
                chat_id: "g".into(),
                from_me: true,
                sender_id: "p3".into(),
                ts: T0,
                ..ChatMessage::blank(N)
            }],
        });
        let v = a.members_view(N).expect("the panel");
        assert_eq!(v.rows[0].name, "Riley Sample");
        assert!(v.rows[0].you && !v.rows[1].you);
    }
}
