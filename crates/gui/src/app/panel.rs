//! The right side panel of the open chat: its people (Members) and what was shared in it
//! (Media, Docs, Links). One panel at a time, kept open from chat to chat, with the tab last
//! used.
//!
//! The three lists of what was shared come from the store, by chat and attachment kind, a page
//! at a time (`chat_files`, `chat_link_messages`): nothing is held for a chat that is not open,
//! and nothing is downloaded by opening the panel. A picture gets a small square only when its
//! file is in the media cache already; any other shows a type icon and downloads when it is
//! clicked.

use chatcli_core::media::safe_extension;
use chatcli_core::model::{Attachment, Command, MediaKind, MessageState, Network, Status};
use chatcli_core::store::{FileCursor, Store, StoredFile};

use super::{GuiApp, Out};
use crate::app::media::{Decode, DecodeJob};
use crate::markup;
use crate::pics::{Fetch, MediaKey};
use crate::prefs;
use crate::view::{DocItem, LinkItem, MediaCellItem, MediaLine, MemberItem, PanelView};

/// Rows one page of a list holds.
pub const PAGE: u32 = 50;
/// What the Media and the Docs tab list. Audio and anything unknown is a file too.
const MEDIA_KINDS: [MediaKind; 2] = [MediaKind::Image, MediaKind::Video];
const DOC_KINDS: [MediaKind; 3] = [MediaKind::Document, MediaKind::Audio, MediaKind::Other];
/// Squares in a row of the Media tab.
pub const COLUMNS: usize = 4;
/// Most pages one read takes while it looks for links (a page of messages may hold none).
const PAGES_PER_READ: usize = 20;
/// Most people one About ask names.
const ABOUT_MAX: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Members,
    Media,
    Docs,
    Links,
}

impl Tab {
    pub fn key(self) -> &'static str {
        match self {
            Tab::Members => "members",
            Tab::Media => "media",
            Tab::Docs => "docs",
            Tab::Links => "links",
        }
    }

    pub fn from_key(key: &str) -> Option<Tab> {
        [Tab::Members, Tab::Media, Tab::Docs, Tab::Links]
            .into_iter()
            .find(|t| t.key() == key)
    }
}

/// One web link found in a message's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Link {
    pub url: String,
    pub message_id: String,
    pub ts: i64,
    pub sender: String,
}

/// One list of the panel, read a page at a time from the newest.
pub(super) struct Listing<T> {
    pub rows: Vec<T>,
    cursor: Option<FileCursor>,
    /// The store has nothing older.
    pub done: bool,
    /// The first page was asked for.
    pub loaded: bool,
    /// How many rows the list should hold: a page at first, a page more each time its end is
    /// reached, and after a reload as many as it held, so a list scrolled far down keeps its place.
    want: usize,
    pub error: Option<String>,
}

impl<T> Default for Listing<T> {
    fn default() -> Self {
        Listing {
            rows: Vec::new(),
            cursor: None,
            done: false,
            loaded: false,
            want: PAGE as usize,
            error: None,
        }
    }
}

impl<T> Listing<T> {
    /// Forgets the rows but remembers how many there were.
    fn reset(&mut self) {
        *self = Listing {
            want: self.rows.len().max(PAGE as usize),
            ..Listing::default()
        };
    }

    /// How many rows the next read should hold, if one is due: the first page, one page more
    /// when the list was scrolled to its end (`more`), or the rest of a read cut short.
    fn due(&mut self, more: bool) -> Option<usize> {
        if more && self.loaded {
            self.want = self.want.max(self.rows.len() + PAGE as usize);
        }
        (!self.loaded || self.short()).then_some(self.want)
    }

    /// A read stopped at `PAGES_PER_READ` before the list held what it should (a chat whose
    /// messages name few web links): the next read goes on from there.
    fn short(&self) -> bool {
        self.loaded && !self.done && self.rows.len() < self.want
    }

    /// Reads pages until `until` rows are held, the store has no more, or `PAGES_PER_READ`
    /// pages were read. `page` gives the rows after a cursor, the cursor of its last row, and
    /// whether it was the last page.
    fn fill(
        &mut self,
        until: usize,
        mut page: impl FnMut(Option<&FileCursor>) -> Result<(Vec<T>, Option<FileCursor>, bool), String>,
    ) {
        self.loaded = true;
        for _ in 0..PAGES_PER_READ {
            if self.done || self.rows.len() >= until {
                return;
            }
            match page(self.cursor.as_ref()) {
                Ok((mut rows, cursor, last)) => {
                    self.rows.append(&mut rows);
                    self.cursor = cursor;
                    self.done = last || self.cursor.is_none();
                }
                Err(e) => {
                    self.error = Some(e);
                    self.done = true;
                    return;
                }
            }
        }
    }
}

/// What the panel holds for the open chat.
#[derive(Default)]
pub(super) struct Panel {
    chat: Option<(Network, String)>,
    pub media: Listing<StoredFile>,
    pub docs: Listing<StoredFile>,
    pub links: Listing<Link>,
    /// Attachments of each kind in the chat, for the tab names.
    counts: Option<(u64, u64)>,
    /// What the lists were read from has changed (a message came, changed or went).
    stale: bool,
    /// The tab whose list was scrolled to its end and wants its next page.
    more: Option<Tab>,
    /// How many of the media rows were looked at for a picture already in the cache.
    scanned: usize,
}

impl GuiApp {
    /// The side panel is shown (kept in `settings.toml`, so it comes back after a restart).
    pub fn panel_open(&self) -> bool {
        self.settings.gui.side_panel_open
    }

    /// The id of the chat open on `n`.
    pub fn open_chat_id(&self, n: Network) -> Option<String> {
        self.ns(n).open.clone()
    }

    /// The tab shown: the last one picked, but a chat that is not a group has no Members.
    pub fn panel_tab(&self, n: Network) -> Tab {
        match self.side_tab {
            Tab::Members if !self.ns(n).open_is_group() => Tab::Media,
            t => t,
        }
    }

    pub(super) fn set_panel_open(&mut self, open: bool) {
        let (new, edits) = prefs::change_side_panel_open(&self.settings, open);
        if new != *self.settings {
            self.apply_settings(new);
            self.save_edits(&edits);
        }
    }

    /// The header's panel button (or Ctrl+K): shows or hides the panel. Opening it after a
    /// failed members ask asks again.
    pub fn panel_toggle(&mut self, n: Network) -> Out {
        let open = !self.panel_open();
        self.set_panel_open(open);
        // The rows depend on it: photos for the people shown are asked for.
        self.ns_mut(n).msgs_rev += 1;
        if !open {
            return Vec::new();
        }
        let ns = self.ns_mut(n);
        if let Some(chat_id) = ns.open.clone() {
            if ns.members_error.remove(&chat_id).is_some() {
                ns.data.members_asked.remove(&chat_id);
            }
        }
        self.ask_members(n)
    }

    /// Hides the panel, whatever chat is open.
    pub fn panel_close(&mut self) {
        self.set_panel_open(false);
    }

    /// A tab was clicked.
    pub fn panel_tab_picked(&mut self, n: Network, key: &str) -> Out {
        let Some(tab) = Tab::from_key(key) else {
            return Vec::new();
        };
        self.side_tab = tab;
        self.ns_mut(n).msgs_rev += 1;
        if tab == Tab::Members {
            return self.ask_members(n);
        }
        Vec::new()
    }

    /// The panel's left edge was dragged (or double-clicked) to `px` wide at zoom 100.
    pub fn set_side_panel_width(&mut self, px: u16) {
        let (new, edits) = prefs::change_side_panel_width(&self.settings, px);
        if new != *self.settings {
            self.apply_settings(new);
            self.save_edits(&edits);
        }
    }

    /// The list of `tab` was scrolled to its end: its next page is read on the next look.
    pub fn panel_more(&mut self, key: &str) {
        self.panel.more = Tab::from_key(key);
    }

    /// Something stored for the open chat may have changed.
    pub(super) fn panel_stale(&mut self) {
        self.panel.stale = true;
    }

    /// A click on entry `index` of the Media or the Docs list: opens the file with its app,
    /// downloading it first when it is not in the cache.
    pub fn panel_pick(&mut self, n: Network, tab: &str, index: usize) -> Out {
        let Some((chat, file)) = self.panel_file(n, tab, index) else {
            return Vec::new();
        };
        let key = MediaKey {
            chat,
            msg: file.message_id.clone(),
            idx: file.index,
        };
        self.open_media(n, key, &file.attachment)
    }

    /// "Show in chat" on entry `index` of a list: the message is selected and brought into
    /// view, read from the store first when the chat does not hold it.
    pub fn panel_show(&mut self, n: Network, tab: &str, index: usize) {
        let found = match Tab::from_key(tab) {
            Some(Tab::Links) => self
                .panel
                .links
                .rows
                .get(index)
                .map(|l| (l.message_id.clone(), l.ts)),
            _ => self
                .panel_file(n, tab, index)
                .map(|(_, f)| (f.message_id, f.ts)),
        };
        if let Some((id, ts)) = found {
            self.select_message_at(n, &id, ts);
        }
    }

    fn panel_file(&self, n: Network, tab: &str, index: usize) -> Option<(String, StoredFile)> {
        let chat = self.ns(n).open.clone()?;
        let list = match Tab::from_key(tab)? {
            Tab::Media => &self.panel.media,
            Tab::Docs => &self.panel.docs,
            _ => return None,
        };
        Some((chat, list.rows.get(index)?.clone()))
    }

    /// What the panel asks of the store, the backend and the picture worker: the first page of
    /// the tab shown (and the next one when its end was reached), small squares for pictures
    /// that are in the cache, and the About lines of a group's people, once per group per run.
    /// Cheap when nothing changed.
    pub(super) fn panel_followups(&mut self) -> Out {
        let n = self.active;
        let mut out = Vec::new();
        let Some(chat_id) = self.ns(n).open.clone() else {
            return out;
        };
        if !self.panel_open() || self.settings_open {
            return out;
        }
        let tab = self.panel_tab(n);
        if self.panel.chat != Some((n, chat_id.clone())) {
            self.panel = Panel {
                chat: Some((n, chat_id.clone())),
                ..Panel::default()
            };
        }
        if std::mem::take(&mut self.panel.stale) {
            self.panel.media.reset();
            self.panel.docs.reset();
            self.panel.links.reset();
            self.panel.counts = None;
            self.panel.scanned = 0;
        }
        let more = self.panel.more.take();
        if let Some(store) = self.store.clone() {
            if self.panel.counts.is_none() {
                let count =
                    |kinds: &[MediaKind]| store.count_files(n, &chat_id, kinds).unwrap_or(0);
                self.panel.counts = Some((count(&MEDIA_KINDS), count(&DOC_KINDS)));
            }
            let more = more == Some(tab);
            match tab {
                Tab::Media => {
                    let l = &mut self.panel.media;
                    if let Some(until) = l.due(more) {
                        l.fill(until, |c| files_page(&store, n, &chat_id, &MEDIA_KINDS, c));
                        self.queue_cells(n);
                    }
                }
                Tab::Docs => {
                    let l = &mut self.panel.docs;
                    if let Some(until) = l.due(more) {
                        l.fill(until, |c| files_page(&store, n, &chat_id, &DOC_KINDS, c));
                    }
                }
                Tab::Links => {
                    let l = &mut self.panel.links;
                    if let Some(until) = l.due(more) {
                        l.fill(until, |c| links_page(&store, n, &chat_id, c));
                    }
                }
                Tab::Members => {}
            }
        }
        if tab == Tab::Members {
            out.extend(self.ask_about(n, &chat_id));
        }
        out
    }

    /// The list shown was cut short and the store holds more: the clock's next tick reads on,
    /// so a list with too few rows to scroll does not wait for a scroll.
    pub(super) fn panel_reading(&self) -> bool {
        let n = self.active;
        let Some(chat) = self.ns(n).open.clone() else {
            return false;
        };
        if !self.panel_open() || self.settings_open || self.panel.chat != Some((n, chat)) {
            return false;
        }
        match self.panel_tab(n) {
            Tab::Media => self.panel.media.short(),
            Tab::Docs => self.panel.docs.short(),
            Tab::Links => self.panel.links.short(),
            Tab::Members => false,
        }
    }

    /// The people of the group shown, asked once per group per session, and only for a network
    /// that has About lines and is online (an ask while signed out would use up the session's).
    fn ask_about(&mut self, n: Network, chat_id: &str) -> Out {
        let ns = self.ns(n);
        let online = matches!(ns.data.status, Status::Online { .. });
        if !online || !ns.data.caps.about || !ns.open_is_group() {
            return Vec::new();
        }
        let people: Vec<String> = ns
            .data
            .members
            .get(chat_id)
            .into_iter()
            .flatten()
            .take(ABOUT_MAX)
            .map(|p| p.id.clone())
            .collect();
        if people.is_empty() || !self.about_asked.insert((n, chat_id.to_string())) {
            return Vec::new();
        }
        vec![(n, Command::LoadAbout { people })]
    }

    /// `Event::About`.
    pub(super) fn about_arrived(&mut self, n: Network, people: Vec<(String, String)>) {
        let ns = self.ns_mut(n);
        for (id, text) in people {
            let text = chatcli_client::text::clean_line(&text);
            if !text.is_empty() {
                ns.about.insert(id, text);
            }
        }
    }

    /// Looks at the media rows not looked at yet: a picture whose file is in the cache is
    /// decoded to a small square. Nothing else is read or downloaded.
    fn queue_cells(&mut self, n: Network) {
        let Some(chat) = self.panel.chat.as_ref().map(|c| c.1.clone()) else {
            return;
        };
        let from = self.panel.scanned.min(self.panel.media.rows.len());
        self.panel.scanned = self.panel.media.rows.len();
        let wanted: Vec<(MediaKey, Option<std::path::PathBuf>)> = self.panel.media.rows[from..]
            .iter()
            .filter(|f| f.attachment.kind == MediaKind::Image)
            .map(|f| {
                let key = MediaKey {
                    chat: chat.clone(),
                    msg: f.message_id.clone(),
                    idx: f.index,
                };
                let known = match self.ns(n).media.get(&key).map(|i| &i.fetch) {
                    Some(Fetch::Ready(p)) if p.is_file() => Some(p.clone()),
                    _ => None,
                };
                let path = known.or_else(|| self.cached_path(n, &f.attachment));
                (key, path)
            })
            .collect();
        for (key, path) in wanted {
            if let Some(path) = path {
                self.queue_cell(n, key, path);
            }
        }
    }

    fn cached_path(&self, n: Network, a: &Attachment) -> Option<std::path::PathBuf> {
        let ext = safe_extension(a.name.as_deref(), a.mime.as_deref());
        self.media_cache.as_ref()?.lookup(n, &a.fetch_ref, &ext)
    }

    fn queue_cell(&mut self, n: Network, key: MediaKey, path: std::path::PathBuf) {
        if !self.ns_mut(n).media.cells_tried.insert(key.clone()) {
            return;
        }
        let max_bytes = self.max_file_bytes();
        self.decodes.push(DecodeJob {
            network: n,
            what: Decode::Cell(key),
            path,
            max_bytes,
        });
    }

    /// A download finished: when it is a picture of the panel's Media list, it gets its square.
    pub(super) fn panel_media_ready(&mut self, n: Network, key: &MediaKey, path: &std::path::Path) {
        let listed = self.panel.chat == Some((n, key.chat.clone()))
            && self.panel.media.rows.iter().any(|f| {
                f.message_id == key.msg
                    && f.index == key.idx
                    && f.attachment.kind == MediaKind::Image
            });
        if listed {
            self.queue_cell(n, key.clone(), path.to_path_buf());
        }
    }

    /// The panel as it is drawn, for the tab shown.
    pub fn panel_view(&self, n: Network) -> Option<PanelView> {
        let ns = self.ns(n);
        let chat_id = ns.open.as_ref().filter(|_| self.panel_open())?;
        let tab = self.panel_tab(n);
        let group = ns.open_is_group();
        let mine = self.panel.chat == Some((n, chat_id.clone()));
        let (clock, fmt) = (self.clock(), self.fmt());
        let mut view = PanelView {
            tab: tab.key(),
            group,
            state: "loading",
            note: String::new(),
            summary: String::new(),
            members: 0,
            media: 0,
            docs: 0,
            media_rows: Vec::new(),
            doc_rows: Vec::new(),
            link_rows: Vec::new(),
        };
        if let Some((media, docs)) = self.panel.counts.filter(|_| mine) {
            view.media = media;
            view.docs = docs;
        }
        if tab == Tab::Members {
            let m = self.members_view(n)?;
            view.members = m.count as u64;
            view.summary = count_words(view.members, "person", "people");
            view.state = m.state;
            view.note = m.note;
            return Some(view);
        }
        if group {
            view.members = ns.data.members.get(chat_id).map_or(0, |m| m.len() as u64);
        }
        if !mine {
            return Some(view);
        }
        let who = |sender: &str, ts: i64| format!("{sender}  {}", clock.list_time(ts, fmt));
        let (error, done, empty_note) = match tab {
            Tab::Media => (
                &self.panel.media.error,
                self.panel.media.done,
                "No pictures or videos.",
            ),
            Tab::Docs => (&self.panel.docs.error, self.panel.docs.done, "No files."),
            _ => (&self.panel.links.error, self.panel.links.done, "No links."),
        };
        match tab {
            Tab::Media => {
                let rows = &self.panel.media.rows;
                let mut month = String::new();
                for (i, f) in rows.iter().enumerate() {
                    let label = clock.month_label(f.ts);
                    let video = f.attachment.kind == MediaKind::Video;
                    let key = MediaKey {
                        chat: chat_id.clone(),
                        msg: f.message_id.clone(),
                        idx: f.index,
                    };
                    let cell = MediaCellItem {
                        index: i as i32,
                        msg: f.message_id.clone(),
                        idx: f.index,
                        thumb: ns.media.cells.get(&key).is_some(),
                        video,
                        label: format!(
                            "{}, {}",
                            if video { "Video" } else { "Picture" },
                            who(&f.sender, f.ts)
                        ),
                    };
                    let line = |heading: String| MediaLine {
                        heading,
                        cells: Vec::new(),
                    };
                    if label != month {
                        month = label.clone();
                        view.media_rows.push(line(label));
                        view.media_rows.push(line(String::new()));
                    } else if view
                        .media_rows
                        .last()
                        .is_some_and(|l| l.cells.len() >= COLUMNS)
                    {
                        view.media_rows.push(line(String::new()));
                    }
                    if let Some(l) = view.media_rows.last_mut() {
                        l.cells.push(cell);
                    }
                }
            }
            Tab::Docs => {
                view.doc_rows = self
                    .panel
                    .docs
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(i, f)| DocItem {
                        index: i as i32,
                        name: markup::file_name(&f.attachment),
                        meta: markup::file_meta(&f.attachment),
                        who: who(&f.sender, f.ts),
                    })
                    .collect();
            }
            _ => {
                view.link_rows = self
                    .panel
                    .links
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(i, l)| LinkItem {
                        index: i as i32,
                        url: l.url.clone(),
                        who: who(&l.sender, l.ts),
                    })
                    .collect();
            }
        }
        view.summary = match tab {
            Tab::Media => count_words(view.media, "picture or video", "pictures and videos"),
            Tab::Docs => count_words(view.docs, "file", "files"),
            _ => String::new(),
        };
        let empty =
            view.media_rows.is_empty() && view.doc_rows.is_empty() && view.link_rows.is_empty();
        if let Some(e) = error {
            view.state = "error";
            view.note = format!("LIST FAILED - {e}");
        } else if !empty {
            view.state = "ready";
        } else if done {
            view.state = "empty";
            view.note = empty_note.to_string();
        }
        Some(view)
    }
}

/// `1 file`, `21 files`.
fn count_words(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// One page of attachments after `cursor`.
fn files_page(
    store: &Store,
    n: Network,
    chat: &str,
    kinds: &[MediaKind],
    cursor: Option<&FileCursor>,
) -> Result<(Vec<StoredFile>, Option<FileCursor>, bool), String> {
    let rows = store.chat_files(n, chat, kinds, cursor, PAGE)?;
    let next = rows.last().map(|f| (f.ts, f.message_id.clone(), f.index));
    let last = rows.len() < PAGE as usize;
    Ok((rows, next, last))
}

/// One page of messages that may hold links, after `cursor`, as one row per link found.
fn links_page(
    store: &Store,
    n: Network,
    chat: &str,
    cursor: Option<&FileCursor>,
) -> Result<(Vec<Link>, Option<FileCursor>, bool), String> {
    let before = cursor.map(|(ts, id, _)| (*ts, id.as_str()));
    let msgs = store.chat_link_messages(n, chat, before, PAGE)?;
    let next = msgs.last().map(|m| (m.ts, m.id.clone(), 0));
    let last = msgs.len() < PAGE as usize;
    let rows = msgs
        .iter()
        .filter(|m| m.state == MessageState::Sent)
        .flat_map(|m| {
            markup::urls(&m.text).into_iter().map(|url| Link {
                url,
                message_id: m.id.clone(),
                ts: m.ts,
                sender: m.sender.clone(),
            })
        })
        .collect();
    Ok((rows, next, last))
}

impl GuiApp {
    /// A member's row for the Members tab.
    pub(super) fn member_item(
        &self,
        n: Network,
        p: &chatcli_core::model::PersonRef,
        you: bool,
    ) -> MemberItem {
        let ns = self.ns(n);
        MemberItem {
            id: p.id.clone(),
            name: p.name.clone(),
            initials: crate::view::initials(&p.name),
            tint: crate::view::tint(&p.id),
            photo: self.settings.layout.photos && ns.media.photos.get(&p.id).is_some(),
            about: ns.about.get(&p.id).cloned().unwrap_or_default(),
            you,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chatcli_core::media::MediaCache;
    use chatcli_core::model::{
        Capabilities, ChatKind, ChatMessage, ChatSummary, Event, FetchRef, PersonRef, Status,
    };
    use chatcli_core::runtime::NoNotifier;
    use chatcli_core::settings::Settings;

    use super::*;
    use crate::pics::Picture;

    const T0: i64 = 1_800_000_000_000;
    const N: Network = Network::Teams;
    const STORED: usize = 300;
    const HELD: usize = 50;

    fn id(i: usize) -> String {
        format!("m{i:03}")
    }

    fn file(kind: MediaKind, name: &str) -> Attachment {
        Attachment {
            kind,
            name: Some(name.into()),
            mime: None,
            size: Some(1_000),
            fetch_ref: FetchRef::new(format!("ref:{name}")),
            open_url: None,
        }
    }

    /// 300 messages in chat `a`: every tenth has a picture (30), `i % 25 == 3` a PDF (12) and
    /// `i % 50 == 7` a link (6).
    fn msg(i: usize) -> ChatMessage {
        let mut m = ChatMessage {
            chat_id: "a".into(),
            id: id(i),
            ts: T0 - 10_000_000 + i as i64 * 1_000,
            sender: "Alex Example".into(),
            text: format!("line {i}"),
            state: MessageState::Sent,
            ..ChatMessage::blank(N)
        };
        if i.is_multiple_of(10) {
            m.attachments = vec![file(MediaKind::Image, &format!("p{i:03}.png"))];
        }
        if i % 25 == 3 {
            m.attachments = vec![file(MediaKind::Document, &format!("d{i:03}.pdf"))];
        }
        if i % 50 == 7 {
            m.text = format!("see https://example.com/{i} and https://example.org/{i}");
        }
        m
    }

    fn people() -> Vec<PersonRef> {
        ["Sam Sample", "Alex Example", "Riley Sample"]
            .iter()
            .enumerate()
            .map(|(i, n)| PersonRef {
                id: format!("u{i}"),
                name: (*n).into(),
            })
            .collect()
    }

    /// Teams online with a group `a` (300 stored, the newest 50 held) and a direct chat `b`;
    /// `a` is open.
    fn app() -> GuiApp {
        let store = Store::open_in_memory().expect("a store");
        let kinds = [
            ("a", ChatKind::Group),
            ("b", ChatKind::Direct),
            ("c", ChatKind::Group),
        ];
        let chats: Vec<ChatSummary> = kinds
            .iter()
            .map(|(c, kind)| ChatSummary {
                id: (*c).into(),
                title: format!("Chat {c}"),
                kind: *kind,
                last_ts: Some(T0),
                ..ChatSummary::blank(N)
            })
            .collect();
        store.upsert_chats(&chats).expect("chats");
        let all: Vec<ChatMessage> = (0..STORED).map(msg).collect();
        store.upsert_messages(&all).expect("messages");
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
        a.handle_event(Event::Messages {
            network: N,
            chat_id: "a".into(),
            messages: all[STORED - HELD..].to_vec(),
        });
        a
    }

    /// The panel opened on `tab`, looked at once.
    fn shown(a: &mut GuiApp, tab: &str) -> (PanelView, Out) {
        if !a.panel_open() {
            a.panel_toggle(N);
        }
        a.panel_tab_picked(N, tab);
        let out = a.media_followups();
        (a.panel_view(N).expect("the panel"), out)
    }

    fn fetches(out: &Out) -> usize {
        out.iter()
            .filter(|(_, c)| matches!(c, Command::FetchMedia { .. }))
            .count()
    }

    fn cells(v: &PanelView) -> Vec<&MediaCellItem> {
        v.media_rows.iter().flat_map(|l| &l.cells).collect()
    }

    #[test]
    fn the_tabs_list_what_the_store_holds_count_it_and_download_nothing() {
        let mut a = app();
        let out = a.panel_toggle(N);
        assert_eq!(fetches(&out), 0);
        let (v, out) = shown(&mut a, "media");
        assert_eq!((v.media, v.docs), (30, 12), "counts match the messages");
        assert_eq!(cells(&v).len(), 30);
        assert_eq!(v.state, "ready");
        assert_eq!(v.summary, "30 pictures and videos");
        assert_eq!(fetches(&out), 0, "opening the panel downloads nothing");
        assert!(
            a.take_decodes().is_empty(),
            "no file in the cache, no picture read"
        );
        assert!(a.take_open_files().is_empty());
        let (v, out) = shown(&mut a, "docs");
        assert_eq!(v.doc_rows.len(), 12);
        assert_eq!(v.doc_rows[0].name, "d278.pdf", "newest first");
        assert_eq!(v.doc_rows[0].meta, "PDF  1000 B");
        assert_eq!(fetches(&out), 0);
        let (v, _) = shown(&mut a, "links");
        let urls: Vec<&str> = v.link_rows.iter().map(|l| l.url.as_str()).collect();
        assert_eq!(v.link_rows.len(), 12, "two links in each of six messages");
        assert_eq!(urls[0], "https://example.com/257");
        assert_eq!(urls[1], "https://example.org/257");
        assert_eq!(v.summary, "");
    }

    #[test]
    fn a_direct_chat_has_no_members_tab_and_the_tab_stays_across_chats() {
        let mut a = app();
        a.panel_toggle(N);
        assert_eq!(a.panel_tab(N), Tab::Members, "a group starts on its people");
        a.open_chat(N, "b");
        assert_eq!(
            a.panel_tab(N),
            Tab::Media,
            "a direct chat has no people tab"
        );
        assert!(a.panel_open(), "it stays open from chat to chat");
        a.panel_tab_picked(N, "docs");
        a.open_chat(N, "c");
        assert_eq!(a.panel_tab(N), Tab::Docs, "and keeps its tab");
        let v = a.panel_view(N).expect("the panel");
        assert!(v.group);
    }

    #[test]
    fn a_list_reads_its_next_page_only_when_its_end_is_reached() {
        let mut a = app();
        // 120 pictures: more than two pages.
        let store = a.store.clone().expect("a store");
        let more: Vec<ChatMessage> = (0..120)
            .map(|i| ChatMessage {
                id: format!("x{i:03}"),
                ts: T0 + 1_000 + i as i64,
                attachments: vec![file(MediaKind::Image, &format!("x{i}.png"))],
                ..msg(1)
            })
            .collect();
        store.upsert_messages(&more).expect("messages");
        let (v, _) = shown(&mut a, "media");
        assert_eq!(cells(&v).len(), 50, "the first page");
        assert_eq!(v.media, 150);
        a.media_followups();
        assert_eq!(
            cells(&a.panel_view(N).unwrap()).len(),
            50,
            "nothing more by itself"
        );
        a.panel_more("media");
        a.media_followups();
        assert_eq!(cells(&a.panel_view(N).unwrap()).len(), 100);
        a.panel_more("media");
        a.media_followups();
        a.panel_more("media");
        a.media_followups();
        assert_eq!(
            cells(&a.panel_view(N).unwrap()).len(),
            150,
            "all of them, once each"
        );
    }

    #[test]
    fn a_links_list_cut_short_reads_on_by_itself() {
        let mut a = app();
        // More newer messages naming no web link than one read looks at.
        let store = a.store.clone().expect("a store");
        let plain: Vec<ChatMessage> = (0..PAGES_PER_READ * PAGE as usize + 100)
            .map(|i| ChatMessage {
                id: format!("f{i:04}"),
                ts: T0 + 1_000 + i as i64,
                text: format!("ftp://files.example.com/{i}"),
                ..msg(1)
            })
            .collect();
        store.upsert_messages(&plain).expect("messages");
        let (v, _) = shown(&mut a, "links");
        assert!(v.link_rows.is_empty());
        assert_eq!(
            v.state, "loading",
            "not \"No links.\" while older messages are unread"
        );
        assert!(a.tick(T0), "the next tick reads on");
        a.media_followups();
        let v = a.panel_view(N).expect("the panel");
        assert_eq!(v.link_rows.len(), 12, "the older links");
        assert!(!a.tick(T0), "and then stops");
    }

    #[test]
    fn pictures_are_grouped_by_month_in_rows_of_four() {
        let mut a = app();
        let store = a.store.clone().expect("a store");
        // The 15th at noon UTC is the same month in every zone.
        let day = |y: i32, m: u32| {
            chrono::NaiveDate::from_ymd_opt(y, m, 15)
                .and_then(|d| d.and_hms_opt(12, 0, 0))
                .map_or(0, |t| t.and_utc().timestamp_millis())
        };
        let mut rows = Vec::new();
        for (i, (y, m)) in [(2027, 3); 6].into_iter().chain([(2027, 2)]).enumerate() {
            rows.push(ChatMessage {
                chat_id: "b".into(),
                id: format!("g{i}"),
                ts: day(y, m) + i as i64,
                attachments: vec![file(MediaKind::Image, &format!("g{i}.png"))],
                ..msg(1)
            });
        }
        store.upsert_messages(&rows).expect("messages");
        a.open_chat(N, "b");
        let (v, _) = shown(&mut a, "media");
        let shape: Vec<(String, usize)> = v
            .media_rows
            .iter()
            .map(|l| (l.heading.clone(), l.cells.len()))
            .collect();
        let want = [
            ("March 2027", 0),
            ("", 4),
            ("", 2),
            ("February 2027", 0),
            ("", 1),
        ];
        let want: Vec<(String, usize)> = want.iter().map(|(h, n)| (h.to_string(), *n)).collect();
        assert_eq!(shape, want);
    }

    fn temp_cache(tag: &str) -> (std::path::PathBuf, MediaCache) {
        let dir =
            std::env::temp_dir().join(format!("chatcli-gui-panel-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = MediaCache::open(&dir, &Settings::default().media).expect("a cache");
        (dir, cache)
    }

    #[test]
    fn only_a_picture_in_the_cache_gets_a_square_and_a_click_downloads_the_rest() {
        let (dir, cache) = temp_cache("cells");
        // The picture of m010 was downloaded before.
        let mut part = cache
            .begin(N, &FetchRef::new("ref:p010.png"), "png")
            .expect("a part file");
        std::io::Write::write_all(&mut part, b"not really a picture").expect("written");
        let path = cache.commit(part).expect("committed");
        let mut a = app();
        a.media_cache = Some(cache);
        let (v, out) = shown(&mut a, "media");
        assert_eq!(fetches(&out), 0);
        let jobs = a.take_decodes();
        assert_eq!(jobs.len(), 1, "one file is cached: {jobs:?}");
        let key = MediaKey {
            chat: "a".into(),
            msg: "m010".into(),
            idx: 0,
        };
        assert_eq!(jobs[0].what, Decode::Cell(key.clone()));
        assert_eq!(jobs[0].path, path);
        assert!(cells(&v).iter().all(|c| !c.thumb), "not decoded yet");
        let pic = Picture {
            w: 1,
            h: 1,
            px: slint::SharedPixelBuffer::new(1, 1),
        };
        a.cell_ready(N, key, Ok(pic));
        let v = a.panel_view(N).expect("the panel");
        let thumbs: Vec<&str> = cells(&v)
            .iter()
            .filter(|c| c.thumb)
            .map(|c| c.msg.as_str())
            .collect();
        assert_eq!(thumbs, ["m010"]);
        // A picture that cannot be read keeps its icon and says nothing.
        let other = MediaKey {
            chat: "a".into(),
            msg: "m020".into(),
            idx: 0,
        };
        a.cell_ready(N, other, Err("PREVIEW FAILED".into()));
        assert!(a.notice().is_none());
        // A click on one that is not cached downloads it, and its square follows.
        let at = cells(&v)
            .iter()
            .position(|c| c.msg == "m020")
            .expect("listed");
        let out = a.panel_pick(N, "media", cells(&v)[at].index as usize);
        assert_eq!(fetches(&out), 1, "a click is the only thing that downloads");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn show_in_chat_selects_a_held_message_and_reads_an_older_one_from_the_store() {
        let mut a = app();
        let (v, _) = shown(&mut a, "media");
        let index = |v: &PanelView, msg: &str| {
            cells(v)
                .iter()
                .find(|c| c.msg == msg)
                .map(|c| c.index as usize)
                .expect("listed")
        };
        // m290 is held: selected where it is.
        a.panel_show(N, "media", index(&v, "m290"));
        assert_eq!(a.selected(N), Some("m290"));
        assert_eq!(a.ns(N).data.messages["a"].len(), HELD);
        // m000 is far above what is held: its page is read from the store first.
        a.panel_show(N, "media", index(&v, "m000"));
        assert_eq!(a.selected(N), Some("m000"));
        assert_eq!(a.select_dir(N), 3, "the window scrolls to it");
        assert!(a.ns(N).data.messages["a"].iter().any(|m| m.id == "m000"));
        assert!(
            a.ns(N).data.messages["a"].len() <= HELD + 2 * 50 + 1,
            "a bounded window"
        );
        // A link and a file jump the same way.
        let (v, _) = shown(&mut a, "links");
        let last = v.link_rows.last().expect("links").index as usize;
        a.panel_show(N, "links", last);
        assert_eq!(a.selected(N), Some("m007"));
        shown(&mut a, "docs");
        a.panel_show(N, "docs", 0);
        assert_eq!(a.selected(N), Some("m278"));
    }

    #[test]
    fn show_in_chat_for_a_message_that_is_gone_says_so() {
        let mut a = app();
        let (v, _) = shown(&mut a, "media");
        let oldest = cells(&v).last().expect("pictures").index as usize;
        // The row came from before the sender deleted it; the panel has not looked again.
        let store = a.store.clone().expect("a store");
        let mut gone = msg(0);
        gone.state = MessageState::Deleted;
        gone.text = String::new();
        store.upsert_messages(&[gone]).expect("deleted");
        a.panel_show(N, "media", oldest);
        assert_ne!(a.selected(N), Some("m000"));
        assert!(a
            .notice()
            .is_some_and(|n| n.text.contains("cannot be selected")));
    }

    #[test]
    fn a_message_deleted_by_its_sender_leaves_the_panel() {
        let mut a = app();
        let (v, _) = shown(&mut a, "media");
        assert!(cells(&v).iter().any(|c| c.msg == "m290"));
        let store = a.store.clone().expect("a store");
        let mut gone = msg(290);
        gone.state = MessageState::Deleted;
        gone.text = String::new();
        store.upsert_messages(&[gone.clone()]).expect("deleted");
        a.handle_event(Event::MessageChanged(gone));
        a.media_followups();
        let v = a.panel_view(N).expect("the panel");
        assert_eq!(v.media, 29);
        assert!(cells(&v).iter().all(|c| c.msg != "m290"));
        // The same for a link.
        shown(&mut a, "links");
        let mut gone = msg(257);
        gone.state = MessageState::Deleted;
        gone.text = String::new();
        store.upsert_messages(&[gone.clone()]).expect("deleted");
        a.handle_event(Event::MessageChanged(gone));
        a.media_followups();
        let v = a.panel_view(N).expect("the panel");
        assert_eq!(v.link_rows.len(), 10);
        assert!(v.link_rows.iter().all(|l| !l.url.ends_with("/257")));
    }

    #[test]
    fn a_new_picture_shows_in_the_list_when_it_arrives() {
        let mut a = app();
        let (v, _) = shown(&mut a, "media");
        assert_eq!(cells(&v).len(), 30);
        let store = a.store.clone().expect("a store");
        let new = ChatMessage {
            id: "new".into(),
            ts: T0 + 5_000,
            attachments: vec![file(MediaKind::Image, "new.png")],
            ..msg(1)
        };
        store
            .upsert_messages(std::slice::from_ref(&new))
            .expect("stored");
        a.handle_event(Event::Message(new));
        a.media_followups();
        let v = a.panel_view(N).expect("the panel");
        assert_eq!((v.media, cells(&v).len()), (31, 31));
        assert_eq!(cells(&v)[0].msg, "new");
    }

    fn about_asks(out: &Out) -> Vec<Vec<String>> {
        out.iter()
            .filter_map(|(_, c)| match c {
                Command::LoadAbout { people } => Some(people.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn about_lines_are_asked_once_per_group_and_only_with_the_members_tab_shown() {
        let mut a = app();
        let members = |a: &mut GuiApp, chat: &str| {
            a.handle_event(Event::Members {
                network: N,
                chat_id: chat.into(),
                members: people(),
                error: None,
            });
        };
        let with_about = Capabilities {
            about: true,
            ..Capabilities::default()
        };
        // A network with no About lines is never asked.
        a.panel_toggle(N);
        members(&mut a, "a");
        assert!(about_asks(&a.media_followups()).is_empty());
        a.handle_event(Event::Capabilities {
            network: N,
            caps: with_about,
        });
        // Another tab shown: not asked.
        a.panel_tab_picked(N, "media");
        assert!(about_asks(&a.media_followups()).is_empty());
        // The Members tab: asked, once.
        a.panel_tab_picked(N, "members");
        let asks = about_asks(&a.media_followups());
        assert_eq!(asks, [["u0", "u1", "u2"]]);
        assert!(
            about_asks(&a.media_followups()).is_empty(),
            "once per group"
        );
        // Closed, opened again, another chat and back: still once.
        a.panel_toggle(N);
        a.panel_toggle(N);
        a.open_chat(N, "c");
        members(&mut a, "c");
        let asks = about_asks(&a.media_followups());
        assert_eq!(asks.len(), 1, "the second group is asked for itself");
        a.open_chat(N, "a");
        assert!(about_asks(&a.media_followups()).is_empty());
        // The answer shows with the person, and never changes the screen reader label.
        a.handle_event(Event::About {
            network: N,
            people: vec![
                ("u1".into(), "At the office".into()),
                ("u2".into(), String::new()),
            ],
        });
        let v = a.members_view(N).expect("members");
        let about: Vec<(&str, &str)> = v
            .rows
            .iter()
            .map(|r| (r.name.as_str(), r.about.as_str()))
            .collect();
        assert_eq!(
            about,
            [
                ("Alex Example", "At the office"),
                ("Riley Sample", ""),
                ("Sam Sample", "")
            ]
        );
        // Signed out: the next sign-in may be another account, so the lines go, nothing is
        // asked while signed out, and the group is asked again once online.
        a.handle_event(Event::Status(N, Status::NeedsLogin { reason: None }));
        let v = a.members_view(N).expect("members");
        assert!(v.rows.iter().all(|r| r.about.is_empty()));
        assert!(about_asks(&a.media_followups()).is_empty());
        a.handle_event(Event::Status(
            N,
            Status::Online {
                live: true,
                detail: None,
            },
        ));
        assert_eq!(about_asks(&a.media_followups()).len(), 1);
    }

    #[test]
    fn the_switcher_offers_the_panel_and_runs_it() {
        let mut a = app();
        a.switcher_show();
        a.switcher_query("side");
        assert_eq!(a.switcher_entries().len(), 1, "{:?}", a.switcher_entries());
        a.switcher_accept();
        assert!(a.panel_open());
        a.switcher_show();
        a.switcher_query("hide side");
        a.switcher_accept();
        assert!(!a.panel_open());
        // No chat open: nothing to show.
        a.close_chat(N);
        a.switcher_show();
        a.switcher_query("side panel");
        assert!(a.switcher_entries().is_empty());
    }

    #[test]
    fn the_panel_width_and_open_state_are_kept_in_the_settings_file() {
        let dir =
            std::env::temp_dir().join(format!("chatcli-gui-panel-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("settings.toml");
        std::fs::write(&path, "[gui]\nradius = 4\n").expect("a file");
        let mut a = app().with_files(
            crate::app::Files {
                settings: Some(path.clone()),
                config: None,
            },
            None,
        );
        a.panel_toggle(N);
        a.set_side_panel_width(380);
        a.set_side_panel_width(9000);
        let loaded = chatcli_core::settings::load_from(&path);
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        assert_eq!(
            loaded.settings.gui.side_panel_width, 560,
            "kept within range"
        );
        assert!(loaded.settings.gui.side_panel_open);
        assert_eq!(loaded.settings.gui.radius, 4, "the other keys stay");
        let _ = std::fs::remove_dir_all(dir);
    }
}
