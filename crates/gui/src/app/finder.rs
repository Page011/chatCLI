//! Ctrl+F: search every stored message of both networks and jump to one. The terminal app's
//! rules (`crates/tui/src/app/everyday.rs`, `jump.rs`) in plain state: the query runs off the
//! window thread, a hit opens its chat on its network and is selected, and a hit that is not
//! held is read from the store with the messages around it, the newer messages held staying
//! apart behind a gap (`NetData::gaps`) that is read page by page.

use chatcli_client::history::{clean_message, first_after, key};
use chatcli_client::older::{merge_older, unconfirmed, Older};
use chatcli_core::model::{ChatMessage, Network};
use chatcli_core::store::SearchHit;

use super::message::selectable;
use super::{GuiApp, Out};
use crate::find::{self, Find, Found};
use crate::view::{FindItem, FindView};

/// Messages read per store read: around a hit, and per step into a gap.
pub(super) const PAGE: u32 = 50;

/// What `load_window` found for the message to select.
enum Window {
    Loaded,
    /// Not in the store (moved or deleted since the search).
    Missing,
    /// In the store but not a message selection can stop on (a failed or pending send).
    Unselectable,
}

impl GuiApp {
    // ---- the search panel ----

    pub fn find_open(&mut self) {
        if self.store.is_none() {
            let n = self.active;
            self.push_notice(n, "Search needs the local store: restart chatcli.", true);
            return;
        }
        if self.find.is_some() {
            return;
        }
        self.find_boxes += 1;
        self.menu = None;
        self.picker = None;
        self.switcher = None;
        self.popup = None;
        let n = self.active;
        let ns = self.ns(n);
        let chat = ns.open.clone().map(|id| {
            let title = ns
                .data
                .chats
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.title.clone())
                .unwrap_or_default();
            (id, title)
        });
        let (title, chat) = match chat {
            Some((id, title)) => (title, Some((n, id))),
            None => (String::new(), None),
        };
        self.find = Some(Find {
            id: self.find_boxes,
            in_chat: chat.is_some() && self.find_in_chat,
            chat,
            title,
            ..Find::default()
        });
    }

    /// The "This chat | All chats" switch: the same text is searched again in the other scope.
    /// With no chat open there is only All and this does nothing. The choice is kept for the
    /// session, not saved.
    pub fn find_scope(&mut self, in_chat: bool) {
        let Some(f) = self.find.as_mut().filter(|f| f.chat.is_some()) else {
            return;
        };
        if f.in_chat == in_chat {
            return;
        }
        f.in_chat = in_chat;
        // The hits shown belong to the other scope: they go now, so none of them can be shown
        // or opened while the worker searches again.
        f.hits.clear();
        f.fixes.clear();
        self.find_in_chat = in_chat;
        let text = f.query.clone();
        self.find_query(&text);
    }

    #[cfg(test)]
    pub fn find_is_open(&self) -> bool {
        self.find.is_some()
    }

    /// Esc: back to the message box.
    pub fn find_close(&mut self) {
        if self.find.take().is_some() {
            self.focus_epoch += 1;
        }
    }

    /// The query box's text changed: run the query again. With the worker it is queued and the
    /// answer comes to `find_done`; without (the tests) it runs here. A text with no letter or
    /// digit clears the hits at once.
    pub fn find_query(&mut self, text: &str) {
        let (Some(f), Some(store)) = (self.find.as_mut(), self.store.as_ref()) else {
            return;
        };
        f.query = text.to_string();
        if f.blank() || !self.find_worker {
            f.run(store);
            return self.find_shown();
        }
        f.edited();
        f.pending = true;
    }

    /// After an answer: a failure is also a notice line.
    fn find_shown(&mut self) {
        let n = self.active;
        if let Some(e) = self.find.as_ref().and_then(|f| f.error.clone()) {
            self.push_notice(n, &e, true);
        }
    }

    /// Queries run on a worker thread from now on (`take_find`). It reads with a connection of
    /// its own; without one (an in-memory store) it shares the window's.
    pub fn use_find_worker(&mut self) {
        self.find_worker = true;
        self.find_reader = self.store.as_ref().and_then(|s| match s.reader() {
            Ok(r) => Some(r),
            Err(e) => {
                chatcli_core::log::error("gui", &format!("search reader: {e}"));
                None
            }
        });
    }

    /// The query the worker should run next: the panel's current text when it waits and no
    /// other query is running. One at a time, so fast typing never piles up reads on the store;
    /// a text typed meanwhile is asked for when the running one answers.
    pub fn take_find(&mut self) -> Option<find::Job> {
        if self.find_running {
            return None;
        }
        let f = self.find.as_ref().filter(|f| f.pending)?;
        let store = self.find_reader.clone().or_else(|| self.store.clone())?;
        self.find_running = true;
        Some(f.job(store))
    }

    /// The worker's answer for query `seq` of panel `id`. An answer for a text that has changed
    /// since, or for a panel that closed, is dropped.
    pub fn find_done(&mut self, id: u64, seq: u64, result: Result<Found, String>) {
        self.find_running = false;
        let Some(f) = self.find.as_mut().filter(|f| f.id == id && f.seq == seq) else {
            return;
        };
        f.apply(result);
        self.find_shown();
    }

    pub fn find_step(&mut self, delta: isize) {
        if let Some(f) = self.find.as_mut() {
            f.step(delta);
        }
    }

    /// A click on hit `index`.
    pub fn find_pick(&mut self, index: usize) -> Out {
        if let Some(f) = self.find.as_mut().filter(|f| index < f.hits.len()) {
            f.sel = index;
            return self.find_accept();
        }
        Vec::new()
    }

    /// Enter on the chosen hit: its chat opens (on its network) with the message selected.
    pub fn find_accept(&mut self) -> Out {
        let Some(hit) = self.find.as_ref().and_then(|f| f.chosen().cloned()) else {
            return Vec::new();
        };
        self.find = None;
        self.focus_epoch += 1;
        self.open_hit(&hit)
    }

    /// What the panel shows: the state in a word, the count, the rows newest first.
    pub fn find_view(&self) -> Option<FindView> {
        let f = self.find.as_ref()?;
        let (clock, fmt) = (self.clock(), self.fmt());
        let rows: Vec<FindItem> = f
            .hits
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let snippet: Vec<(String, bool)> =
                    h.snippet.iter().map(|p| (p.text.clone(), p.hit)).collect();
                FindItem {
                    index: i as i32,
                    chat: h.chat_title.clone(),
                    network: h.network.label(),
                    sender: h.sender.clone(),
                    time: clock.list_time(h.ts, fmt),
                    plain: snippet.iter().map(|(t, _)| t.as_str()).collect(),
                    snippet,
                    selected: i == f.sel,
                }
            })
            .collect();
        let (state, note) = if let Some(e) = &f.error {
            ("error", format!("SEARCH FAILED - {e}"))
        } else if f.blank() {
            let what = if f.in_chat {
                "this chat"
            } else {
                "every saved message"
            };
            ("empty", format!("Type to search {what}."))
        } else if rows.is_empty() && f.pending {
            ("searching", "Searching...".to_string())
        } else if rows.is_empty() {
            ("none", "No message matches.".to_string())
        } else {
            let fixed = if f.fixes.is_empty() {
                String::new()
            } else {
                format!(", for \"{}\"", f.shown)
            };
            let count = if rows.len() >= find::LIMIT as usize {
                format!("{} newest results{fixed}", rows.len())
            } else if rows.len() == 1 {
                format!("1 result{fixed}")
            } else {
                format!("{} results{fixed}", rows.len())
            };
            ("results", count)
        };
        let title = if f.title.is_empty() {
            "this chat"
        } else {
            &f.title
        };
        Some(FindView {
            state,
            note,
            rows,
            chat_title: if f.chat.is_some() {
                title.to_string()
            } else {
                String::new()
            },
            in_chat: f.in_chat,
            placeholder: if f.in_chat {
                format!("Search {title}")
            } else {
                "Search every saved message".to_string()
            },
        })
    }

    // ---- jumping to a message ----

    /// Opens the chat of `hit` on its network and selects the message.
    fn open_hit(&mut self, hit: &SearchHit) -> Out {
        let n = hit.network;
        self.set_active(n);
        if self.ns(n).data.panel() {
            self.push_notice(n, "Sign in to open that chat.", false);
            return Vec::new();
        }
        let Some(hidden) = self
            .ns(n)
            .data
            .chats
            .iter()
            .find(|c| c.id == hit.chat_id)
            .map(|c| c.flags.hidden)
        else {
            self.push_notice(n, "That chat is no longer in your list.", false);
            return Vec::new();
        };
        // A hidden chat has to be on the list to be shown.
        self.show_hidden |= hidden;
        let out = self.open_chat(n, &hit.chat_id);
        self.select_message_at(n, &hit.message_id, hit.ts);
        out
    }

    /// Selects message `id` (sent at `ts`) of the open chat, reading it and the messages around
    /// it from the store when it is not held. False, with a notice, when the store does not
    /// have it or selection cannot stop on it.
    pub(super) fn select_message_at(&mut self, n: Network, id: &str, ts: i64) -> bool {
        let Some(chat_id) = self.ns(n).open.clone() else {
            return false;
        };
        if !self.ns(n).data.holds(&chat_id, id) {
            let refused = match self.load_window(n, &chat_id, id, ts) {
                Err(e) => Some((e, true)),
                Ok(Window::Missing) => Some((
                    "That message is no longer stored on this PC.".to_string(),
                    false,
                )),
                Ok(Window::Unselectable) => {
                    Some(("That message cannot be selected.".to_string(), false))
                }
                Ok(Window::Loaded) => None,
            };
            if let Some((text, is_error)) = refused {
                self.push_notice(n, &text, is_error);
                return false;
            }
            self.ns_mut(n).msgs_rev += 1;
        }
        if !self.message(n, id).is_some_and(selectable) {
            self.push_notice(n, "That message cannot be selected.", false);
            return false;
        }
        // The window finds the row and scrolls to it (direction 3: a jump).
        self.set_selected(n, Some(id.to_string()), 3);
        true
    }

    /// Puts the window around `(ts, id)` in the held messages: `PAGE` messages before it, the
    /// message and up to `PAGE` after it. What is held after the gap (or everything, with no
    /// gap) stays; a window from an earlier jump goes. Nothing changes when the store does not
    /// have the message, or has it but selection cannot stop on it.
    fn load_window(
        &mut self,
        n: Network,
        chat_id: &str,
        id: &str,
        ts: i64,
    ) -> Result<Window, String> {
        let Some(store) = self.store.clone() else {
            return Err("Jumping to a message needs the local store: restart chatcli.".into());
        };
        let ns = self.ns(n);
        let old_gap = ns.data.gaps.get(chat_id).cloned();
        let kept = |m: &ChatMessage| match &old_gap {
            Some((gts, gid)) => unconfirmed(m) || key(m) > (*gts, gid.as_str()),
            None => true,
        };
        // The window runs from the hit to the first kept message after it (or the newest), so a
        // hit inside what is kept, but missing from it, still reads.
        let upper = first_after(
            ns.data
                .messages
                .get(chat_id)
                .into_iter()
                .flatten()
                .filter(|m| kept(m)),
            (ts, id),
        );
        let upper = upper.as_ref().map(|(t, i)| (*t, i.as_str()));
        // The hit (included) and after it: one more than a page says whether a gap is left.
        let mut after = store.messages_range(n, chat_id, (ts, id), upper, PAGE + 1)?;
        match after.first() {
            Some(m) if m.id == id && selectable(m) => {}
            Some(m) if m.id == id => return Ok(Window::Unselectable),
            _ => return Ok(Window::Missing),
        }
        let gap = (after.len() > PAGE as usize).then(|| {
            after.truncate(PAGE as usize);
            after.last().map(|m| (m.ts, m.id.clone()))
        });
        let mut window = store.messages_before(n, chat_id, ts, id, PAGE)?;
        window.append(&mut after);
        window.iter_mut().for_each(clean_message);
        let ns = self.ns_mut(n);
        let mut held = ns.data.messages.remove(chat_id).unwrap_or_default();
        held.retain(kept);
        ns.data
            .messages
            .insert(chat_id.to_string(), merge_older(held, window).0);
        match gap.flatten() {
            Some(g) => ns.data.gaps.insert(chat_id.to_string(), g),
            None => ns.data.gaps.remove(chat_id),
        };
        // The oldest message held changed: what lies above it can be asked for again.
        let o = ns.data.older.entry(chat_id.to_string()).or_default();
        if *o != Older::Loading {
            *o = Older::Idle;
        }
        Ok(Window::Loaded)
    }

    /// The gap row of the open chat came into view (or was clicked): the next page of the gap
    /// is read from the store, so the conversation reads on without a break. A failed read
    /// leaves the gap marked, with a notice, and the next ask tries again.
    pub fn fill_gap(&mut self, n: Network) {
        let Some(chat_id) = self.ns(n).open.clone() else {
            return;
        };
        let Some((gts, gid)) = self.ns(n).data.gaps.get(&chat_id).cloned() else {
            return;
        };
        let Some(store) = self.store.clone() else {
            // Nothing to read the gap from: it can never be filled.
            self.ns_mut(n).data.gaps.remove(&chat_id);
            return;
        };
        // The first confirmed message held after the gap: where it ends (None: it runs to the
        // newest stored message).
        let upper = first_after(
            self.ns(n).data.messages.get(&chat_id).into_iter().flatten(),
            (gts, gid.as_str()),
        );
        // From the message before the gap (included, so the read never comes back empty while
        // the store still has it).
        let page = store.messages_range(
            n,
            &chat_id,
            (gts, &gid),
            upper.as_ref().map(|(t, i)| (*t, i.as_str())),
            PAGE + 2,
        );
        let mut fresh: Vec<ChatMessage> = match page {
            Ok(p) => p
                .into_iter()
                .filter(|m| key(m) > (gts, gid.as_str()))
                .collect(),
            Err(e) => {
                self.push_notice(n, &e, true);
                return;
            }
        };
        // More than a page between the two sides: a gap is left, starting after this page.
        let mut gap = None;
        if fresh.len() > PAGE as usize {
            fresh.truncate(PAGE as usize);
            gap = fresh.last().map(|m| (m.ts, m.id.clone()));
        }
        fresh.iter_mut().for_each(clean_message);
        let ns = self.ns_mut(n);
        let held = ns.data.messages.remove(&chat_id).unwrap_or_default();
        ns.data
            .messages
            .insert(chat_id.clone(), merge_older(held, fresh).0);
        match gap {
            Some(g) => ns.data.gaps.insert(chat_id, g),
            None => ns.data.gaps.remove(&chat_id),
        };
        ns.msgs_rev += 1;
    }

    /// The open chat has a gap: the row that loads it follows the message it starts after.
    #[cfg(test)]
    pub fn gap_after(&self, n: Network) -> Option<&str> {
        let ns = self.ns(n);
        ns.data
            .gaps
            .get(ns.open.as_deref()?)
            .map(|(_, id)| id.as_str())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chatcli_core::model::{ChatKind, ChatSummary, Command, Event, MessageState, Status};
    use chatcli_core::runtime::NoNotifier;
    use chatcli_core::settings::Settings;
    use chatcli_core::store::Store;

    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const N: Network = Network::Teams;
    /// Messages in chat `a`, `m000` oldest; the window holds the newest `HELD`.
    const STORED: usize = 300;
    const HELD: usize = 50;

    fn id(i: usize) -> String {
        format!("m{i:03}")
    }

    fn msg(i: usize) -> ChatMessage {
        ChatMessage {
            chat_id: "a".into(),
            id: id(i),
            ts: T0 - 10_000_000 + i as i64 * 1_000,
            sender: "Alex Example".into(),
            text: match i {
                10 => "the needle is here".into(),
                150 => "a haystack word".into(),
                _ if i % 100 == 5 => format!("marker {i}"),
                _ => format!("line {i}"),
            },
            state: MessageState::Sent,
            ..ChatMessage::blank(N)
        }
    }

    fn all() -> Vec<ChatMessage> {
        (0..STORED).map(msg).collect()
    }

    /// Teams online with chats `a` (300 stored) and `b`; `held` delivered for `a`.
    fn app_with(all: &[ChatMessage], held: Vec<ChatMessage>) -> GuiApp {
        let store = Store::open_in_memory().expect("a store");
        let chats: Vec<ChatSummary> = ["a", "b"]
            .iter()
            .map(|c| ChatSummary {
                id: (*c).into(),
                title: format!("Chat {c}"),
                kind: ChatKind::Direct,
                last_ts: Some(T0),
                ..ChatSummary::blank(N)
            })
            .collect();
        store.upsert_chats(&chats).expect("chats");
        store.upsert_messages(all).expect("messages");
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
        a.handle_event(Event::Chats(N, chats));
        a.set_focus(true);
        a.open_chat(N, "a");
        if !held.is_empty() {
            a.handle_event(Event::Messages {
                network: N,
                chat_id: "a".into(),
                messages: held,
            });
        }
        a
    }

    fn app() -> GuiApp {
        let all = all();
        let held = all[STORED - HELD..].to_vec();
        app_with(&all, held)
    }

    fn held(a: &GuiApp) -> Vec<String> {
        a.ns(N).data.messages["a"]
            .iter()
            .map(|m| m.id.clone())
            .collect()
    }

    fn gap(a: &GuiApp) -> Option<String> {
        a.gap_after(N).map(str::to_string)
    }

    /// Ctrl+F, the words, Enter.
    fn search(a: &mut GuiApp, words: &str) -> Out {
        a.find_open();
        a.find_query(words);
        a.find_accept()
    }

    #[test]
    fn a_held_hit_is_selected_without_reading_the_store() {
        let mut a = app();
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: all(),
        });
        let out = search(&mut a, "needle");
        assert!(out.is_empty(), "the chat is open already: {out:?}");
        assert_eq!(a.selected(N), Some("m010"));
        assert_eq!(a.select_dir(N), 3, "the window is told to scroll to it");
        assert_eq!(held(&a).len(), STORED);
        assert_eq!(gap(&a), None);
        assert!(!a.find_is_open());
    }

    #[test]
    fn a_far_hit_loads_a_window_and_keeps_a_gap_before_the_newer_messages() {
        let mut a = app();
        search(&mut a, "needle");
        assert_eq!(a.selected(N), Some("m010"));
        // m000..m009 above the hit, the hit and 49 after it, then the 50 held before.
        let want: Vec<String> = (0..60).chain(STORED - HELD..STORED).map(id).collect();
        assert_eq!(held(&a), want);
        assert_eq!(gap(&a).as_deref(), Some("m059"));
        assert_eq!(a.ns(N).data.older.get("a"), Some(&Older::Idle));
        assert_eq!(a.gap_after(N), Some("m059"));
    }

    #[test]
    fn the_gap_is_read_page_by_page_until_it_closes_and_nothing_is_skipped() {
        let mut a = app();
        search(&mut a, "needle");
        let mut reads = 0;
        while gap(&a).is_some() {
            a.fill_gap(N);
            reads += 1;
            assert!(reads < 20, "the gap never closed");
        }
        assert_eq!(held(&a), (0..STORED).map(id).collect::<Vec<_>>());
        assert_eq!(reads, 4, "190 missing messages are four pages of 50");
        a.fill_gap(N);
        assert_eq!(held(&a).len(), STORED, "no gap, nothing to read");
    }

    #[test]
    fn a_history_batch_that_reaches_the_gap_closes_it() {
        let mut a = app();
        search(&mut a, "needle");
        // A batch from after the gap leaves it.
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: (100..STORED).map(msg).collect(),
        });
        assert_eq!(gap(&a).as_deref(), Some("m059"));
        assert_eq!(a.selected(N), Some("m010"), "the selection stays");
        // One from before it fills it.
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: (40..STORED).map(msg).collect(),
        });
        assert_eq!(gap(&a), None);
        assert_eq!(held(&a), (0..STORED).map(id).collect::<Vec<_>>());
    }

    #[test]
    fn a_live_message_timed_inside_the_gap_waits_for_it() {
        let mut a = app();
        search(&mut a, "needle");
        a.handle_event(Event::Message(msg(150)));
        assert!(!held(&a).contains(&id(150)));
        while gap(&a).is_some() {
            a.fill_gap(N);
        }
        assert_eq!(held(&a), (0..STORED).map(id).collect::<Vec<_>>());
    }

    #[test]
    fn a_hit_in_another_chat_opens_it_and_a_hit_on_the_other_network_switches_tabs() {
        let all = all();
        let mut b_msg = msg(150);
        b_msg.chat_id = "b".into();
        b_msg.id = "b1".into();
        b_msg.text = "elsewhere haystack".into();
        let mut every = all.clone();
        every.push(b_msg);
        let mut a = app_with(&every, all[STORED - HELD..].to_vec());
        a.set_active(Network::WhatsApp);
        assert_eq!(a.active(), Network::WhatsApp);
        a.find_open();
        a.find_query("elsewhere");
        let out = a.find_accept();
        assert_eq!(a.active(), N, "the hit's network comes forward");
        assert_eq!(a.ns(N).open.as_deref(), Some("b"));
        assert_eq!(a.selected(N), Some("b1"));
        assert!(
            out.iter()
                .any(|(_, c)| matches!(c, Command::OpenChat { chat_id } if chat_id == "b")),
            "the chat is asked for: {out:?}"
        );
        // Not held before the jump, held after it, read from the store.
        assert!(a.ns(N).data.holds("b", "b1"));
    }

    #[test]
    fn a_hit_the_store_lost_says_so_and_changes_nothing() {
        let mut a = app();
        a.find_open();
        a.find_query("needle");
        a.store
            .as_ref()
            .expect("a store")
            .rename_chat(N, "a", "elsewhere")
            .expect("renamed");
        a.find_accept();
        assert!(a
            .notice()
            .is_some_and(|n| n.text == "That message is no longer stored on this PC."));
        assert_eq!(held(&a).len(), HELD);
        assert_eq!(a.selected(N), None);
        assert_eq!(gap(&a), None);
    }

    #[test]
    fn a_hit_selection_cannot_stop_on_changes_nothing() {
        let mut every = all();
        let mut failed = msg(10);
        failed.id = "f10".into();
        failed.from_me = true;
        failed.state = MessageState::Failed("offline".into());
        every.push(failed.clone());
        let mut a = app_with(&every, every[STORED - HELD..STORED].to_vec());
        assert!(!a.select_message_at(N, "f10", failed.ts));
        assert!(a
            .notice()
            .is_some_and(|n| n.text == "That message cannot be selected."));
        assert_eq!(held(&a).len(), HELD, "the window stayed");
        assert_eq!(gap(&a), None);
    }

    #[test]
    fn a_hit_missing_from_the_held_messages_is_read_into_place() {
        let every = all();
        let held_but_one: Vec<ChatMessage> = every[STORED - HELD..]
            .iter()
            .filter(|m| m.id != "m280")
            .cloned()
            .collect();
        let mut a = app_with(&every, held_but_one);
        assert!(a.select_message_at(N, "m280", msg(280).ts));
        assert_eq!(a.selected(N), Some("m280"));
        assert_eq!(gap(&a), None);
        assert_eq!(held(&a), (230..STORED).map(id).collect::<Vec<_>>());
    }

    #[test]
    fn a_hidden_chat_is_shown_on_the_list_to_open_it_and_a_signed_out_network_says_so() {
        let mut a = app();
        let mut hidden = ChatSummary {
            id: "b".into(),
            title: "Chat b".into(),
            ..ChatSummary::blank(N)
        };
        hidden.flags.hidden = true;
        a.handle_event(Event::ChatUpdated(hidden));
        assert!(!a.show_hidden());
        let hit = SearchHit {
            network: N,
            chat_id: "b".into(),
            chat_title: "Chat b".into(),
            message_id: "x".into(),
            ts: T0,
            sender: "S".into(),
            snippet: Vec::new(),
        };
        a.open_hit(&hit);
        assert!(a.show_hidden());
        assert_eq!(a.ns(N).open.as_deref(), Some("b"));
        // A chat that left the list.
        let gone = SearchHit {
            chat_id: "zzz".into(),
            ..hit.clone()
        };
        a.open_hit(&gone);
        assert!(a
            .notice()
            .is_some_and(|n| n.text == "That chat is no longer in your list."));
        a.handle_event(Event::Status(N, Status::NeedsLogin { reason: None }));
        a.open_hit(&hit);
        assert!(a
            .notice()
            .is_some_and(|n| n.text == "Sign in to open that chat."));
    }

    #[test]
    fn the_panel_states_are_drawn_empty_searching_none_results_and_error() {
        let mut a = app();
        assert!(a.find_view().is_none());
        a.find_open();
        let v = a.find_view().expect("the panel");
        assert_eq!(v.state, "empty");
        a.find_query("zzzzqqqq");
        assert_eq!(a.find_view().map(|v| v.state), Some("none"));
        a.find_query("marker");
        let v = a.find_view().expect("the panel");
        assert_eq!((v.state, v.note.as_str()), ("results", "3 results"));
        assert_eq!(v.rows.len(), 3);
        assert_eq!(v.rows[0].chat, "Chat a");
        assert_eq!(v.rows[0].network, "Teams");
        assert!(v.rows[0].selected && !v.rows[1].selected);
        assert!(v.rows[0]
            .snippet
            .iter()
            .any(|(t, hit)| *hit && t.to_lowercase().contains("marker")));
        assert!(v.rows[0].plain.contains("marker"));
        // Newest first.
        assert!(v.rows[0].plain.contains("205") && v.rows[2].plain.contains('5'));
        a.find_step(1);
        assert_eq!(a.find_view().map(|v| v.rows[1].selected), Some(true));
        a.find_query("   ");
        assert_eq!(a.find_view().map(|v| v.state), Some("empty"));
        // A failed search is drawn as one, in words, and is also a notice.
        if let Some(f) = a.find.as_mut() {
            f.apply(Err(
                "Search could not read that query: try plain words.".into()
            ));
        }
        let v = a.find_view().expect("the panel");
        assert_eq!(v.state, "error");
        assert!(v.note.starts_with("SEARCH FAILED - "));
        a.find_close();
        assert!(!a.find_is_open());
    }

    #[test]
    fn typing_never_waits_the_worker_runs_one_query_and_an_old_answer_is_dropped() {
        let mut a = app();
        a.use_find_worker();
        a.find_open();
        a.find_query("need");
        let v = a.find_view().expect("the panel");
        assert_eq!(
            v.state, "searching",
            "nothing shown until the worker answers"
        );
        let job = a.take_find().expect("a query waits");
        assert!(a.take_find().is_none(), "one at a time");
        // The text changes while it runs.
        a.find_query("needle");
        let (id, seq) = (job.id, job.seq);
        let first = job.run();
        a.find_done(id, seq, first);
        assert!(
            a.find_view().is_some_and(|v| v.rows.is_empty()),
            "the answer for the old text is dropped"
        );
        let job = a.take_find().expect("the new text is asked for next");
        let answer = job.run();
        a.find_done(job.id, job.seq, answer);
        assert_eq!(a.find_view().map(|v| v.rows.len()), Some(1));
        // A panel that closed never shows a late answer.
        a.find_query("marker");
        let job = a.take_find().expect("a query");
        a.find_close();
        a.find_done(job.id, job.seq, job.run());
        assert!(a.find_view().is_none());
    }

    #[test]
    fn without_a_store_the_panel_says_so_and_does_not_open() {
        let mut a = GuiApp::new(
            Arc::new(Settings::default()),
            None,
            Arc::new(NoNotifier),
            T0,
        );
        a.find_open();
        assert!(!a.find_is_open());
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text.contains("local store")));
    }

    /// `app()` with one more message in chat `b` that the search words also match.
    fn app_with_other_chat() -> GuiApp {
        let all = all();
        let mut b_msg = msg(150);
        b_msg.chat_id = "b".into();
        b_msg.id = "b1".into();
        b_msg.text = "another needle in b".into();
        let mut every = all.clone();
        every.push(b_msg);
        app_with(&every, all[STORED - HELD..].to_vec())
    }

    fn chats_of(a: &GuiApp) -> Vec<String> {
        a.find_view()
            .expect("the panel")
            .rows
            .into_iter()
            .map(|r| r.chat)
            .collect()
    }

    #[test]
    fn with_a_chat_open_the_panel_searches_that_chat_and_the_switch_widens_it() {
        let mut a = app_with_other_chat();
        a.find_open();
        let v = a.find_view().expect("the panel");
        assert_eq!(
            (v.in_chat, v.chat_title.as_str(), v.placeholder.as_str()),
            (true, "Chat a", "Search Chat a")
        );
        assert_eq!(v.note, "Type to search this chat.");
        a.find_query("needle");
        assert_eq!(chats_of(&a), ["Chat a"]);
        // All chats: the same text, asked again, finds the other chat's message too.
        a.find_scope(false);
        let v = a.find_view().expect("the panel");
        assert!(!v.in_chat);
        assert_eq!(v.placeholder, "Search every saved message");
        assert_eq!(a.find.as_ref().map(|f| f.query.as_str()), Some("needle"));
        assert_eq!(chats_of(&a), ["Chat b", "Chat a"]);
        a.find_scope(true);
        assert_eq!(chats_of(&a), ["Chat a"]);
        assert!(a.find_view().is_some_and(|v| v.in_chat));
    }

    #[test]
    fn switching_scope_drops_the_other_scopes_hits_while_the_worker_searches() {
        let mut a = app_with_other_chat();
        a.use_find_worker();
        a.find_open();
        a.find_scope(false);
        a.find_query("needle");
        let job = a.take_find().expect("a query waits");
        a.find_done(job.id, job.seq, job.run());
        assert_eq!(chats_of(&a), ["Chat b", "Chat a"]);
        a.find_scope(true);
        let v = a.find_view().expect("the panel");
        assert!(v.rows.is_empty(), "no hit from every chat stays");
        assert_eq!(v.state, "searching");
        assert!(a.find_accept().is_empty(), "nothing to open yet");
        assert!(a.find_is_open());
        let job = a.take_find().expect("the scoped query");
        a.find_done(job.id, job.seq, job.run());
        assert_eq!(chats_of(&a), ["Chat a"]);
    }

    #[test]
    fn the_scope_choice_is_kept_for_the_session_not_the_chat() {
        let mut a = app_with_other_chat();
        a.find_open();
        a.find_scope(false);
        a.find_close();
        a.find_open();
        assert!(a.find_view().is_some_and(|v| !v.in_chat));
        a.find_scope(true);
        a.find_close();
        a.find_open();
        assert!(a.find_view().is_some_and(|v| v.in_chat));
    }

    #[test]
    fn with_no_chat_open_only_all_is_offered() {
        let mut a = app_with_other_chat();
        a.set_active(Network::WhatsApp);
        a.find_open();
        let v = a.find_view().expect("the panel");
        assert!(v.chat_title.is_empty() && !v.in_chat);
        assert_eq!(v.placeholder, "Search every saved message");
        a.find_query("needle");
        a.find_scope(true);
        assert!(a.find_view().is_some_and(|v| !v.in_chat));
        assert_eq!(chats_of(&a).len(), 2);
        // A scope picked here does not change what the next panel of a chat opens in.
        a.find_close();
        a.set_active(N);
        a.find_open();
        assert!(a.find_view().is_some_and(|v| v.in_chat));
    }

    #[test]
    fn typo_correction_and_bold_words_work_in_both_scopes() {
        let mut a = app_with_other_chat();
        a.find_open();
        for in_chat in [true, false] {
            a.find_scope(in_chat);
            a.find_query("needel");
            let f = a.find.as_ref().expect("the panel");
            assert_eq!(f.shown, "needle", "in_chat {in_chat}");
            assert!(!f.fixes.is_empty(), "in_chat {in_chat}");
            let v = a.find_view().expect("the panel");
            assert_eq!(v.rows.len(), if in_chat { 1 } else { 2 });
            assert!(v.note.contains("for \"needle\""), "{}", v.note);
            assert!(v.rows.iter().all(|r| r
                .snippet
                .iter()
                .any(|(t, hit)| *hit && t.to_lowercase().contains("needle"))));
        }
    }

    #[test]
    fn a_scoped_hit_older_than_what_is_held_lands_on_it() {
        let mut a = app_with_other_chat();
        a.find_open();
        assert!(a.find_view().is_some_and(|v| v.in_chat));
        a.find_query("needle");
        let out = a.find_accept();
        assert!(out.is_empty(), "the chat is open already: {out:?}");
        assert_eq!(a.selected(N), Some("m010"));
        assert_eq!(gap(&a).as_deref(), Some("m059"));
        assert!(a.ns(N).data.holds("a", "m010"));
    }
}
