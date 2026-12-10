//! What one network holds for a front end: its status, chats, messages and the bookkeeping
//! around them. Every `apply_*` method is the data change one backend event causes; scrolling,
//! selection, popups and drawing stay with the front end, which calls these and then does its
//! own view work.

use std::collections::{HashMap, HashSet};

use chatcli_core::model::{
    Capabilities, ChatMessage, ChatSummary, Command, MessageState, Network, PersonRef, Status,
};
use chatcli_core::store::Store;

use crate::chats;
use crate::history::{clean_chat, clean_message, first_after, key, merge_history, upsert_message};
use crate::older::{self, unconfirmed, Older};
use crate::text::clean_line;
use crate::typing::Typers;

/// Most members kept per chat (the store caps its cache the same way).
pub const MEMBERS_MAX: usize = 1024;

/// What `Event::Receipts` last said about one chat: the `ts` of your newest message everyone
/// else has read, and has received. None = unknown (no tick, no crosses).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Receipts {
    pub read: Option<i64>,
    pub delivered: Option<i64>,
    /// Your messages at or before this carry no state (sent before delivery was tracked).
    pub since: Option<i64>,
}

/// Names cleaned like every network text, the empty ones dropped, at most `MEMBERS_MAX`.
pub fn clean_members(mut members: Vec<PersonRef>) -> Vec<PersonRef> {
    for p in &mut members {
        p.name = clean_line(&p.name);
    }
    members.retain(|p| !p.name.is_empty());
    members.truncate(MEMBERS_MAX);
    members
}

pub struct NetData {
    pub network: Network,
    pub status: Status,
    /// Newest first.
    pub chats: Vec<ChatSummary>,
    /// Per chat id, oldest first.
    pub messages: HashMap<String, Vec<ChatMessage>>,
    /// Per chat id: the held message after which newer messages are left out, because a jump far
    /// back (a search hit) loaded only a window around its message. Moving down to it reads the
    /// next page from the store.
    pub gaps: HashMap<String, (i64, String)>,
    /// What the backend can do now. All false until its first `Capabilities` event.
    pub caps: Capabilities,
    /// Group members per chat id, for `@` completion.
    pub members: HashMap<String, Vec<PersonRef>>,
    /// Chats whose members were asked for this session (once each: a Graph call per ask).
    pub members_asked: HashSet<String>,
    /// Profile photos by person id: present = asked this session, None = pending or no photo.
    pub avatars: HashMap<String, Option<std::path::PathBuf>>,
    /// Upload progress (done, total bytes) per client id of a send in flight.
    pub progress: HashMap<String, (u64, u64)>,
    /// Loading older history, per chat id (absent = idle).
    pub older: HashMap<String, Older>,
    /// Where the last older-history request started, per chat id: the oldest message held when it
    /// was asked. An answer for another start (a jump replaced the window meanwhile) is stale.
    pub older_from: HashMap<String, (i64, String)>,
    /// Who is typing now, per chat id (WhatsApp only).
    pub typing: HashMap<String, Typers>,
    /// How far everyone else has read and received your messages, per chat id (the last
    /// `Event::Receipts`; WhatsApp only). The message pane ticks your newest read message and
    /// crosses every sent message past `delivered`.
    pub receipts: HashMap<String, Receipts>,
    /// The clock as of the last `tick`: mutes that ended stop counting.
    pub now_ms: i64,
}

impl NetData {
    pub fn new(network: Network, now_ms: i64) -> NetData {
        NetData {
            network,
            status: Status::Starting,
            chats: Vec::new(),
            messages: HashMap::new(),
            gaps: HashMap::new(),
            caps: Capabilities::default(),
            members: HashMap::new(),
            members_asked: HashSet::new(),
            avatars: HashMap::new(),
            progress: HashMap::new(),
            older: HashMap::new(),
            older_from: HashMap::new(),
            typing: HashMap::new(),
            receipts: HashMap::new(),
            now_ms,
        }
    }

    /// The tab's unread total: muted and hidden chats are left out.
    pub fn unread(&self) -> u32 {
        self.chats
            .iter()
            .filter(|c| chats::counts_toward_total(c, self.now_ms))
            .map(|c| c.unread)
            .sum()
    }

    /// True when a mute ran out as the clock moved from `from_ms` to `now_ms`: the chat counts
    /// again, so the list and the totals must be drawn anew.
    pub fn mute_ended(&self, from_ms: i64, now_ms: i64) -> bool {
        self.chats.iter().any(|c| {
            c.flags
                .muted_until
                .is_some_and(|u| u > from_ms && u <= now_ms)
        })
    }

    /// The sign-in panel replaces the chat view while the network is not signed in.
    pub fn panel(&self) -> bool {
        matches!(
            self.status,
            Status::NeedsLogin { .. } | Status::LoggingIn | Status::Qr { .. }
        )
    }

    /// The chat has unread messages.
    pub fn has_unread(&self, chat_id: &str) -> bool {
        self.chats.iter().any(|c| c.id == chat_id && c.unread > 0)
    }

    /// Zeroes the badge, and the mention mark with it (mentions are unread messages). The caller
    /// sends the returned command to the backend.
    #[must_use]
    pub fn mark_read(&mut self, chat_id: &str) -> Command {
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            c.unread = 0;
            c.mentions = 0;
        }
        Command::MarkRead {
            chat_id: chat_id.to_string(),
        }
    }

    /// Message `id` of `chat_id` is held.
    pub fn holds(&self, chat_id: &str, id: &str) -> bool {
        self.messages
            .get(chat_id)
            .is_some_and(|l| l.iter().any(|m| m.id == id))
    }

    /// Whether a live event (`Event::Message`, or `Event::MessageChanged` for a message that is
    /// not held) may put `m` into its chat's held messages. Not when it is older than the oldest
    /// held message (older history loads through its own path, which would take it for its
    /// edge), nor when it falls inside a jump's gap (the gap reads it in its turn; held on its own
    /// it would end the gap early). The backends store it first, so it is not lost either way.
    pub fn takes_live(&self, m: &ChatMessage, store: Option<&Store>) -> bool {
        if unconfirmed(m) {
            return true;
        }
        let Some(held) = self.messages.get(&m.chat_id) else {
            return true;
        };
        if older::request_point(held).is_some_and(|(ts, id)| key(m) < (ts, id.as_str())) {
            return false;
        }
        let Some((gts, gid)) = self.gaps.get(&m.chat_id) else {
            return true;
        };
        if key(m) <= (*gts, gid.as_str()) {
            return true;
        }
        match first_after(held.iter(), (*gts, gid.as_str())) {
            Some((uts, uid)) => key(m) > (uts, uid.as_str()),
            // Nothing held after the gap: it runs to the newest stored message, so only a message
            // newer than every stored one is outside it. A failed read cannot tell: it waits in
            // the store (the gap reads it in its turn), since held it could end the gap early.
            None => store.is_none_or(|s| {
                s.messages_range(self.network, &m.chat_id, key(m), None, 2)
                    .is_ok_and(|r| r.iter().all(|x| key(x) <= key(m)))
            }),
        }
    }

    /// An older page (`Event::OlderMessages`) as it fits the held messages now (while a gap is
    /// open, only what is older than the oldest held message). `None` when it no longer fits there at all: the store
    /// has messages between the two, because a jump swapped the window while the request was out
    /// (merging it would leave an unmarked hole). Both backends read the store first, so a page
    /// that answers the current request always fits.
    pub fn older_page_fit(
        &self,
        chat_id: &str,
        mut batch: Vec<ChatMessage>,
        store: Option<&Store>,
    ) -> Option<Vec<ChatMessage>> {
        let Some(held) = self.messages.get(chat_id) else {
            return Some(batch);
        };
        let Some((ots, oid)) = older::request_point(held) else {
            return Some(batch);
        };
        let oldest = (ots, oid.as_str());
        // With a gap, what is not older than the oldest held would land in it or the window.
        if self.gaps.contains_key(chat_id) {
            batch.retain(|m| unconfirmed(m) || key(m) < oldest);
        }
        let Some(newest) = batch
            .iter()
            .filter(|m| !unconfirmed(m) && key(m) < oldest)
            .map(key)
            .max()
        else {
            return Some(batch);
        };
        let Some(store) = store else {
            return Some(batch);
        };
        // A failed read cannot tell either: the page is dropped, and the next scroll asks again.
        let adjacent = store
            .messages_range(self.network, chat_id, newest, Some((ots, &oid)), 2)
            .is_ok_and(|r| r.iter().all(|m| key(m) <= newest));
        adjacent.then_some(batch)
    }

    /// Upload progress: shown in the footer and on the pending message. A late event for a send
    /// that is already over (or never was ours) is dropped, or the footer would show it for ever.
    pub fn send_progress(&mut self, chat_id: &str, client_id: String, done: u64, total: u64) {
        let pending = self.messages.get(chat_id).is_some_and(|l| {
            l.iter()
                .any(|m| m.id == client_id && matches!(m.state, MessageState::Pending))
        });
        if pending {
            self.progress.insert(client_id, (done, total));
        }
    }

    /// A send is over, confirmed or failed: its progress goes.
    pub fn send_over(&mut self, client_id: &str) {
        self.progress.remove(client_id);
    }

    // ---- backend events ----

    /// `Event::Status`. True when the network is online now (first connect or after a drop): the
    /// reader then forgets its last request (`Reader::on_online`).
    pub fn apply_status(&mut self, mut status: Status) -> bool {
        match &mut status {
            Status::NeedsLogin { reason: Some(r) } => *r = clean_line(r),
            Status::Online {
                detail: Some(d), ..
            } => *d = clean_line(d),
            Status::Error { message } => *message = clean_line(message),
            _ => {}
        }
        let online = matches!(status, Status::Online { .. });
        if online {
            // A request sent before the drop may never be answered: allow a new scroll
            // to ask again.
            self.older.retain(|_, o| *o != Older::Loading);
        }
        // Signed out: the next sign-in may be another account, so photos are asked afresh
        // and no receipt state carries over (the backend sends it again per chat).
        if matches!(status, Status::NeedsLogin { .. }) {
            self.avatars.clear();
            self.receipts.clear();
        }
        self.status = status;
        online
    }

    /// `Event::Chats`: the whole list, cleaned and in order.
    pub fn apply_chats(&mut self, mut chats: Vec<ChatSummary>) {
        chats.iter_mut().for_each(clean_chat);
        chats::sort_chats(&mut chats);
        self.chats = chats;
    }

    /// `Event::ChatUpdated`: one chat replaced (or added), the list in order again.
    pub fn apply_chat_updated(&mut self, mut chat: ChatSummary) {
        clean_chat(&mut chat);
        match self.chats.iter_mut().find(|c| c.id == chat.id) {
            Some(slot) => *slot = chat,
            None => self.chats.push(chat),
        }
        chats::sort_chats(&mut self.chats);
    }

    /// `Event::Messages`: a history batch merged over what is held. A batch that starts at or
    /// before a gap fills it: the gap is gone.
    pub fn apply_messages(&mut self, chat_id: &str, mut messages: Vec<ChatMessage>) {
        messages.iter_mut().for_each(clean_message);
        older::sort_messages(&mut messages);
        let covered = messages.first().is_some_and(|first| {
            self.gaps
                .get(chat_id)
                .is_some_and(|(ts, id)| (first.ts, first.id.as_str()) <= (*ts, id.as_str()))
        });
        if covered {
            self.gaps.remove(chat_id);
        }
        let held = self.messages.entry(chat_id.to_string()).or_default();
        *held = merge_history(std::mem::take(held), messages);
    }

    /// `Event::Message`: a live message goes in when it fits (`holds` or `takes_live`). A message
    /// timed before what is held, or inside a jump's gap (an offline redelivery), stays in the
    /// store until its stretch loads. `m` is already cleaned (`history::clean_message`): the
    /// caller needs the cleaned text for its notification first. True when it went in.
    pub fn apply_message(&mut self, m: ChatMessage, store: Option<&Store>) -> bool {
        if !(self.holds(&m.chat_id, &m.id) || self.takes_live(&m, store)) {
            return false;
        }
        upsert_message(self.messages.entry(m.chat_id.clone()).or_default(), m);
        true
    }

    /// `Event::MessageConfirmed`: the pending copy is replaced by the network's.
    pub fn apply_confirmed(&mut self, client_id: &str, mut message: ChatMessage) {
        clean_message(&mut message);
        self.send_over(client_id);
        let list = self.messages.entry(message.chat_id.clone()).or_default();
        list.retain(|m| m.id != client_id);
        upsert_message(list, message);
    }

    /// `Event::MessageFailed`: the pending copy shows why it was not sent.
    pub fn apply_failed(&mut self, chat_id: &str, client_id: &str, error: &str) {
        let reason = clean_line(error);
        self.send_over(client_id);
        let found = self
            .messages
            .get_mut(chat_id)
            .and_then(|l| l.iter_mut().find(|m| m.id == client_id));
        if let Some(m) = found {
            m.state = MessageState::Failed(reason);
        }
    }

    /// `Event::MessageChanged`: an edit, a delete or a reaction replaces the held copy by id. One
    /// not held goes in when it fits (a redelivery of a stored message newer than what is held),
    /// not above what is loaded or in a jump's gap, where the gap and older history would take
    /// it for an edge (`takes_live`): it shows when its stretch loads. A chat that was never
    /// loaded is skipped. True when the message went in.
    pub fn apply_changed(&mut self, mut m: ChatMessage, store: Option<&Store>) -> bool {
        clean_message(&mut m);
        let chat_id = m.chat_id.clone();
        let fits = self.holds(&chat_id, &m.id) || self.takes_live(&m, store);
        match self.messages.get_mut(&chat_id).filter(|_| fits) {
            Some(list) => {
                upsert_message(list, m);
                true
            }
            None => false,
        }
    }

    /// `Event::Capabilities`.
    pub fn apply_capabilities(&mut self, caps: Capabilities) {
        self.caps = caps;
    }

    /// `Event::Avatar`: only an answer to a pending ask counts; a late one after sign-out is
    /// dropped.
    pub fn apply_avatar(&mut self, person_id: &str, path: Option<std::path::PathBuf>) {
        if let Some(slot) = self.avatars.get_mut(person_id) {
            *slot = path;
        }
    }

    /// The people of `people` not asked for yet this session, each marked as asked (a None
    /// answer stops the asking too).
    pub fn ask_avatars(&mut self, people: &[String]) -> Vec<String> {
        let asked: Vec<String> = people
            .iter()
            .filter(|p| !self.avatars.contains_key(*p))
            .cloned()
            .collect();
        for p in &asked {
            self.avatars.insert(p.clone(), None);
        }
        asked
    }

    /// `Event::Members`, without an error: the group's members, cleaned.
    pub fn apply_members(&mut self, chat_id: String, members: Vec<PersonRef>) {
        self.members.insert(chat_id, clean_members(members));
    }

    /// True the first time it is called for `chat_id` this session: the members are then asked
    /// of the backend (once per chat, a Graph call per ask).
    pub fn first_members_ask(&mut self, chat_id: &str) -> bool {
        self.members_asked.insert(chat_id.to_string())
    }

    /// Members read from the store, kept unless the backend's own list is already here.
    pub fn seed_members(&mut self, chat_id: &str, rows: Vec<PersonRef>) {
        self.members
            .entry(chat_id.to_string())
            .or_insert_with(|| clean_members(rows));
    }

    /// The user scrolled past the top of `chat_id`: the request for the page before the oldest
    /// message held. None while one is out, after the start of the conversation was reached, or
    /// with nothing held to ask from.
    pub fn begin_older(&mut self, chat_id: &str) -> Option<Command> {
        if !self
            .older
            .get(chat_id)
            .copied()
            .unwrap_or_default()
            .may_ask()
        {
            return None;
        }
        let (before_ts, before_id) = self
            .messages
            .get(chat_id)
            .and_then(|l| older::request_point(l))?;
        self.older.insert(chat_id.to_string(), Older::Loading);
        self.older_from
            .insert(chat_id.to_string(), (before_ts, before_id.clone()));
        Some(Command::LoadOlder {
            chat_id: chat_id.to_string(),
            before_ts,
            before_id,
        })
    }

    /// `Event::OlderMessages`. The answer belongs to the request only while the held messages
    /// still start where it was asked from. Otherwise (a jump replaced the window meanwhile) it
    /// is stale, empty or not: an "at the start" would be about the old window. The next scroll
    /// asks again. True when the page was merged into held messages. A chat that was never
    /// loaded is skipped: opening it brings the whole history.
    pub fn apply_older(
        &mut self,
        chat_id: &str,
        mut messages: Vec<ChatMessage>,
        at_start: bool,
        store: Option<&Store>,
    ) -> bool {
        messages.iter_mut().for_each(clean_message);
        let asked = self.older_from.remove(chat_id);
        let now = self
            .messages
            .get(chat_id)
            .and_then(|l| older::request_point(l));
        let stale = asked.is_some() && now.is_some() && asked != now;
        let fits = if stale {
            None
        } else {
            self.older_page_fit(chat_id, messages, store)
        };
        let Some(messages) = fits else {
            self.older.insert(chat_id.to_string(), Older::Idle);
            return false;
        };
        self.older.insert(
            chat_id.to_string(),
            if at_start {
                Older::AtStart
            } else {
                Older::Idle
            },
        );
        match self.messages.get_mut(chat_id) {
            Some(held) => {
                let (merged, _) = older::merge_older(std::mem::take(held), messages);
                *held = merged;
                true
            }
            None => false,
        }
    }

    /// `Event::OlderFailed`: asking again is allowed.
    pub fn apply_older_failed(&mut self, chat_id: String) {
        self.older.insert(chat_id, Older::Idle);
    }

    /// `Event::Typing`. Teams has no typing indicator; the contract never sends one.
    pub fn apply_typing(&mut self, chat_id: String, sender: &str, active: bool, now_ms: i64) {
        if self.network != Network::WhatsApp {
            return;
        }
        let sender = clean_line(sender);
        let t = self.typing.entry(chat_id.clone()).or_default();
        if active {
            t.start(&sender, now_ms);
        } else {
            t.stop(&sender);
        }
        if t.is_empty() {
            self.typing.remove(&chat_id);
        }
    }

    /// A message from `sender` ends their typing indicator.
    pub fn typing_stops(&mut self, chat_id: &str, sender: &str) {
        if let Some(t) = self.typing.get_mut(chat_id) {
            t.stop(sender);
            if t.is_empty() {
                self.typing.remove(chat_id);
            }
        }
    }

    /// Drops typing indicators that ran out. True when one did: the screen needs a redraw.
    pub fn prune_typing(&mut self, now_ms: i64) -> bool {
        let mut changed = false;
        self.typing.retain(|_, t| {
            changed |= t.prune(now_ms);
            !t.is_empty()
        });
        changed
    }

    /// `Event::Receipts`.
    pub fn apply_receipts(
        &mut self,
        chat_id: String,
        read: Option<i64>,
        delivered: Option<i64>,
        since: Option<i64>,
    ) {
        self.receipts.insert(
            chat_id,
            Receipts {
                read,
                delivered,
                since,
            },
        );
    }
}
