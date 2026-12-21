//! What the window shows, worked out from the chat data. Pure functions from `NetData` to plain
//! rows: the order, the unread marks, the runs of messages and the status words are decided here,
//! and `bind.rs` only copies the result into the window's models.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use chatcli_client::chats;
use chatcli_client::older::Older;
use chatcli_client::state::{NetData, Receipts};
use chatcli_core::media::is_blocked;
use chatcli_core::model::{
    Attachment, Capabilities, ChatKind, ChatMessage, ChatSummary, MediaKind, MessageState, Network,
    Status,
};
use slint::StyledText;

use crate::attach;
use crate::audio;
use crate::clock::{Clock, Fmt};
use crate::markup;
use crate::pics::{Fetch, MediaKey, NetMedia, NowState, View};

/// An sRGB colour.
pub type Rgb = (u8, u8, u8);

/// Messages from one sender this close together share one name row.
const RUN_MS: i64 = 5 * 60_000;

/// Backgrounds for the initials squares, each at least 4.5:1 against white text. None is red:
/// red means an error and nothing else.
pub const TINTS: [Rgb; 8] = [
    (0x5b, 0x5f, 0xc7),
    (0x1a, 0x7f, 0x4b),
    (0x8a, 0x4f, 0xa8),
    (0x0f, 0x7b, 0x8a),
    (0x3a, 0x6f, 0xb0),
    (0x7a, 0x5c, 0x1e),
    (0x6e, 0x7a, 0x14),
    (0xa1, 0x4a, 0x7a),
];

/// One person or chat always gets the same colour.
pub fn tint(key: &str) -> Rgb {
    // FNV-1a: stable across runs, unlike the standard hasher.
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    TINTS[(hash % TINTS.len() as u64) as usize]
}

/// Up to two capital letters: the first letters of the first and last word of a name.
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    let first = words.next().and_then(|w| w.chars().next());
    let last = words.last().and_then(|w| w.chars().next());
    [first, last]
        .into_iter()
        .flatten()
        .flat_map(char::to_uppercase)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Warn,
    Danger,
    Neutral,
}

impl Tone {
    pub fn word(self) -> &'static str {
        match self {
            Tone::Ok => "ok",
            Tone::Warn => "warn",
            Tone::Danger => "danger",
            Tone::Neutral => "neutral",
        }
    }
}

/// The status word and its tone. A network that was online and is connecting again reads
/// RECONNECTING, so a drop is told apart from the first connect.
pub fn status_chip(status: &Status, reconnecting: bool) -> (&'static str, Tone) {
    match status {
        Status::Starting | Status::Connecting if reconnecting => ("RECONNECTING", Tone::Warn),
        Status::Starting | Status::Connecting => ("CONNECTING", Tone::Neutral),
        Status::NeedsLogin { .. } => ("SIGN-IN NEEDED", Tone::Warn),
        Status::LoggingIn => ("SIGNING IN", Tone::Neutral),
        Status::Qr { .. } => ("SCAN QR", Tone::Neutral),
        Status::Online { live: true, .. } => ("LIVE", Tone::Ok),
        Status::Online { live: false, .. } => ("NOT LIVE", Tone::Warn),
        Status::Error { .. } => ("ERROR", Tone::Danger),
    }
}

/// The Teams settings page names the account, not the connection: LIVE is the sidebar's word
/// for the connection, so there a live account reads SIGNED IN.
pub fn account_word(status: &'static str) -> &'static str {
    if status == "LIVE" {
        "SIGNED IN"
    } else {
        status
    }
}

/// The one line above the conversation while a network is in trouble; empty when it is not.
pub fn banner(status: &Status, reconnecting: bool) -> String {
    match status {
        Status::Error { message } => format!("ERROR: {message}"),
        Status::Online {
            live: false,
            detail: Some(d),
        } => format!("NOT LIVE: {d}"),
        Status::Starting | Status::Connecting if reconnecting => "Reconnecting...".to_string(),
        _ => String::new(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabView {
    pub key: &'static str,
    pub label: &'static str,
    pub initials: String,
    pub tint: Rgb,
    pub unread: u32,
    pub mention: bool,
    pub status: &'static str,
    pub tone: Tone,
}

/// The rail button of one network.
pub fn tab(data: &NetData, reconnecting: bool) -> TabView {
    let n = data.network;
    let counted = |c: &&ChatSummary| chats::counts_toward_total(c, data.now_ms);
    let (status, tone) = status_chip(&data.status, reconnecting);
    TabView {
        key: n.key(),
        label: n.label(),
        initials: initials(n.label()).chars().take(1).collect(),
        tint: match n {
            Network::Teams => TINTS[0],
            Network::WhatsApp => TINTS[1],
        },
        unread: data.unread(),
        mention: data.chats.iter().filter(counted).any(|c| c.mentions > 0),
        status,
        tone,
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatItem {
    pub id: String,
    pub title: String,
    pub preview: String,
    pub time: String,
    pub initials: String,
    pub tint: Rgb,
    pub unread: u32,
    pub mention: bool,
    pub muted: bool,
    /// What the mute icon says: "Muted until Tue 14:00", or "Muted"; empty when not muted.
    pub muted_note: String,
    pub pinned: bool,
    pub group: bool,
    /// Hidden from the list unless "show hidden chats" is on.
    pub hidden: bool,
    /// A heading row when not empty; every other field is then empty, except on a section's
    /// heading (`foldable`), which carries its count and unread number.
    pub section: &'static str,
    /// The section's name as `folded_sections` spells it; empty on every other row.
    pub section_key: &'static str,
    /// A heading of the sections: a click folds it. The plain list's headings are not.
    pub foldable: bool,
    pub folded: bool,
    /// How many chats the section holds (a folded one shows none of them).
    pub count: usize,
    /// The keys are on this heading: Enter folds or opens it.
    pub cursor: bool,
    /// Whose profile photo the row can show: a one-to-one WhatsApp chat is its person's id.
    pub person: String,
    /// The photo is loaded: it covers the initials.
    pub photo: bool,
}

/// The person a one-to-one chat is with, as far as it is known: the chat's own id on WhatsApp,
/// the sender of the newest message from the other side on Teams (its chat ids are not people).
/// Empty for a group, or when nothing says yet.
pub fn direct_person(c: &ChatSummary, data: &NetData) -> String {
    if c.kind != ChatKind::Direct {
        return String::new();
    }
    if data.network == Network::WhatsApp {
        return c.id.clone();
    }
    data.messages
        .get(&c.id)
        .and_then(|ms| {
            ms.iter()
                .rev()
                .find(|m| !m.from_me && !m.sender_id.is_empty())
        })
        .map(|m| m.sender_id.clone())
        .unwrap_or_default()
}

/// A chat's last message line. In a one-to-one chat the other person's name in front of it
/// repeats the title above, so it goes; "You: " stays, and a group keeps every name.
pub fn preview_line(c: &ChatSummary) -> String {
    let own = format!("{}: ", c.title);
    match c.last_preview.strip_prefix(&own) {
        Some(rest) if c.kind == ChatKind::Direct && !rest.is_empty() => rest.to_string(),
        _ => c.last_preview.clone(),
    }
}

fn chat_item(
    c: &ChatSummary,
    clock: &Clock,
    fmt: Fmt,
    media: &NetMedia,
    data: &NetData,
) -> ChatItem {
    let person = direct_person(c, data);
    ChatItem {
        photo: !person.is_empty() && media.photos.get(&person).is_some(),
        person,
        id: c.id.clone(),
        title: c.title.clone(),
        preview: preview_line(c),
        time: c
            .last_ts
            .map_or_else(String::new, |t| clock.list_time(t, fmt)),
        initials: initials(&c.title),
        tint: tint(&c.id),
        unread: c.unread,
        mention: c.mentions > 0,
        muted: chats::is_muted(c, clock.now_ms),
        muted_note: match c.flags.muted_until {
            Some(until) if chats::is_muted(c, clock.now_ms) => clock.mute_note(until, fmt),
            _ => String::new(),
        },
        pinned: c.flags.pinned,
        group: c.kind == ChatKind::Group,
        hidden: c.flags.hidden,
        ..ChatItem::default()
    }
}

/// The groups of the chat list when `chat_sections` is on. A chat is in the first that fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Pinned,
    Unread,
    Groups,
    Direct,
}

impl Section {
    pub const ALL: [Section; 4] = [
        Section::Pinned,
        Section::Unread,
        Section::Groups,
        Section::Direct,
    ];

    /// The name `folded_sections` spells it with.
    pub fn key(self) -> &'static str {
        match self {
            Section::Pinned => "pinned",
            Section::Unread => "unread",
            Section::Groups => "groups",
            Section::Direct => "direct",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Section::Pinned => "Pinned",
            Section::Unread => "Unread",
            Section::Groups => "Groups",
            Section::Direct => "Direct",
        }
    }

    pub fn from_key(key: &str) -> Option<Section> {
        Section::ALL.into_iter().find(|s| s.key() == key)
    }

    pub fn of(c: &ChatSummary) -> Section {
        if c.flags.pinned {
            Section::Pinned
        } else if is_unread(c) {
            Section::Unread
        } else if c.kind == ChatKind::Group {
            Section::Groups
        } else {
            Section::Direct
        }
    }
}

/// The section a chat is drawn under: its own, or for the chat on screen (`stay`) the one it had
/// when it was shown, unless it has been pinned since.
fn section_in(c: &ChatSummary, stay: Option<(&str, Section)>) -> Section {
    let own = Section::of(c);
    match stay {
        Some((id, s)) if c.id == id && own != Section::Pinned => s,
        _ => own,
    }
}

/// The chats in their sections, in the order the sections are drawn; a section with none is left
/// out. The order inside a section is the list's own.
pub fn sectioned<'a>(
    shown: &[&'a ChatSummary],
    sections: &Sections,
) -> Vec<(Section, Vec<&'a ChatSummary>)> {
    let stay = sections.stay();
    Section::ALL
        .into_iter()
        .map(|s| {
            (
                s,
                shown
                    .iter()
                    .copied()
                    .filter(|c| section_in(c, stay) == s)
                    .collect(),
            )
        })
        .filter(|(_, v): &(Section, Vec<&ChatSummary>)| !v.is_empty())
        .collect()
}

/// How the list is grouped: the folded sections and the heading the keys are on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sections {
    pub folded: Vec<Section>,
    pub cursor: Option<Section>,
    /// The chat on screen and the section it had when it was shown: it stays there while it is
    /// read, so its row does not jump to another section under the reader.
    pub stay: Option<(String, Section)>,
}

impl Sections {
    /// The sections the settings fold (a name that is no section is ignored).
    pub fn of(folded_names: &[String], cursor: Option<Section>) -> Sections {
        Sections {
            folded: folded_names
                .iter()
                .filter_map(|n| Section::from_key(n))
                .collect(),
            cursor,
            stay: None,
        }
    }

    fn stay(&self) -> Option<(&str, Section)> {
        self.stay.as_ref().map(|(id, s)| (id.as_str(), *s))
    }
}

/// Which chats the list shows, besides the hidden ones the setting leaves out. Kept for the
/// session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ListFilter {
    #[default]
    All,
    Unread,
    Groups,
}

impl ListFilter {
    pub fn key(self) -> &'static str {
        match self {
            ListFilter::All => "all",
            ListFilter::Unread => "unread",
            ListFilter::Groups => "groups",
        }
    }

    pub fn from_key(key: &str) -> Option<ListFilter> {
        [ListFilter::All, ListFilter::Unread, ListFilter::Groups]
            .into_iter()
            .find(|f| f.key() == key)
    }

    /// What the list says when the filter leaves nothing.
    pub fn empty_text(self) -> &'static str {
        match self {
            ListFilter::All => "",
            ListFilter::Unread => "No unread chats",
            ListFilter::Groups => "No group chats",
        }
    }

    /// Whether the list keeps `c`. The open chat stays under Unread, so reading a chat does not
    /// make it vanish from under you.
    pub fn keeps(self, c: &ChatSummary, open: Option<&str>) -> bool {
        match self {
            ListFilter::All => true,
            ListFilter::Unread => is_unread(c) || open == Some(c.id.as_str()),
            ListFilter::Groups => c.kind == ChatKind::Group,
        }
    }
}

/// A chat with unread messages. A mention is one of them (`mentions` is a subset of `unread`),
/// and marking the chat read zeroes the count, so the count alone decides.
pub fn is_unread(c: &ChatSummary) -> bool {
    c.unread > 0
}

/// The chats the list can show before a filter: hidden ones only when `show_hidden`.
pub fn listed(data: &NetData, show_hidden: bool) -> impl Iterator<Item = &ChatSummary> {
    data.chats
        .iter()
        .filter(move |c| show_hidden || !c.flags.hidden)
}

/// How many chats of the list are unread: the number on the Unread chip.
pub fn unread_chats(data: &NetData, show_hidden: bool) -> usize {
    listed(data, show_hidden).filter(|c| is_unread(c)).count()
}

/// The chat list with nothing filtered.
#[cfg(test)]
pub fn chat_items(
    data: &NetData,
    clock: &Clock,
    fmt: Fmt,
    show_hidden: bool,
    media: &NetMedia,
) -> Vec<ChatItem> {
    chat_items_in(data, clock, fmt, show_hidden, ListQuery::default(), media)
}

/// What narrows and groups the chat list: the chip chosen, the chat that stays (`open`), and the
/// sections when `chat_sections` is on.
#[derive(Clone, Copy, Default)]
pub struct ListQuery<'a> {
    pub filter: ListFilter,
    pub open: Option<&'a str>,
    pub sections: Option<&'a Sections>,
}

/// The chat list: pinned chats under their own heading when there are any, hidden chats left
/// out unless `show_hidden`, then the filter applied (`open` is the chat that stays). The data
/// is already in order (`chats::sort_chats`). A heading with no rows under it is not drawn.
pub fn chat_items_in(
    data: &NetData,
    clock: &Clock,
    fmt: Fmt,
    show_hidden: bool,
    query: ListQuery,
    media: &NetMedia,
) -> Vec<ChatItem> {
    let ListQuery {
        filter,
        open,
        sections,
    } = query;
    let shown: Vec<&ChatSummary> = listed(data, show_hidden)
        .filter(|c| filter.keeps(c, open))
        .collect();
    if let Some(sections) = sections {
        let mut out = Vec::with_capacity(shown.len() + 4);
        for (section, chats) in sectioned(&shown, sections) {
            let folded = sections.folded.contains(&section);
            let counted = |c: &&&ChatSummary| chats::counts_toward_total(c, clock.now_ms);
            out.push(ChatItem {
                section: section.label(),
                section_key: section.key(),
                foldable: true,
                folded,
                count: chats.len(),
                cursor: sections.cursor == Some(section),
                unread: chats.iter().filter(counted).map(|c| c.unread).sum(),
                mention: chats.iter().filter(counted).any(|c| c.mentions > 0),
                ..ChatItem::default()
            });
            if !folded {
                out.extend(chats.iter().map(|c| chat_item(c, clock, fmt, media, data)));
            }
        }
        return out;
    }
    let pinned = shown.iter().filter(|c| c.flags.pinned).count();
    let heading = |section| ChatItem {
        section,
        ..ChatItem::default()
    };
    let mut out = Vec::with_capacity(shown.len() + 2);
    for (i, c) in shown.iter().enumerate() {
        if pinned > 0 && i == 0 {
            out.push(heading("Pinned"));
        }
        if pinned > 0 && i == pinned {
            out.push(heading("Chats"));
        }
        out.push(chat_item(c, clock, fmt, media, data));
    }
    out
}

/// One row of the quick switcher: a heading, a chat or a command.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchItem {
    /// "heading", "chat" or "command".
    pub kind: &'static str,
    /// The entry a click picks; -1 on a heading.
    pub index: i32,
    pub title: String,
    /// The byte range of `title` the typed letters matched (shown in bold).
    pub bold: Option<(usize, usize)>,
    pub detail: String,
    pub time: String,
    pub initials: String,
    pub tint: Rgb,
    /// The key that does a command, as it is named in hints ("F2"); empty when it has none.
    pub keys: &'static str,
    /// A chat's network and the person it is with, for their profile photo.
    pub net: Option<Network>,
    pub person: String,
    /// The photo is loaded: it covers the initials.
    pub photo: bool,
    pub selected: bool,
}

/// One cell of the reaction picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmojiItem {
    pub emoji: String,
    pub name: String,
    pub index: i32,
    pub selected: bool,
}

/// One cell of the picker's Stickers tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickerCell {
    pub name: String,
    /// What the small picture is kept under.
    pub key: String,
    pub index: i32,
    pub selected: bool,
    /// The small picture is loaded.
    pub has_thumb: bool,
}

/// The reaction picker as drawn: the recents, then the rest (the common set or the matches).
/// Opened from the message box it has two tabs, and the Stickers tab lists the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerView {
    pub recent: Vec<EmojiItem>,
    pub rest: Vec<EmojiItem>,
    pub heading: &'static str,
    /// The name of the chosen emoji or sticker.
    pub name: String,
    /// "emoji" or "stickers".
    pub tab: &'static str,
    /// The Emoji and Stickers tabs show (the picker is for the message box, not a reaction).
    pub tabs: bool,
    pub stickers: Vec<StickerCell>,
    /// What Enter does: "react", "insert" or "send".
    pub hint: &'static str,
    /// The words for an empty Stickers tab.
    pub empty: String,
}

/// One line of the `@name` or `:shortcode` list above the message box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupLine {
    pub label: String,
    pub detail: String,
    pub index: i32,
    pub selected: bool,
    /// A sticker: the key its small picture is kept under.
    pub sticker: Option<String>,
    pub has_thumb: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupView {
    pub title: &'static str,
    pub rows: Vec<PopupLine>,
}

/// One person of the members panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberItem {
    pub id: String,
    pub name: String,
    pub initials: String,
    pub tint: Rgb,
    /// Their profile photo is loaded.
    pub photo: bool,
    /// Their About line, when the network gave one.
    pub about: String,
    pub you: bool,
}

/// The members panel: "loading", "error", "empty" or "ready", the words for the first three,
/// and the people.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembersView {
    pub state: &'static str,
    pub note: String,
    pub count: usize,
    pub rows: Vec<MemberItem>,
}

/// One picture or video square of the side panel's Media tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaCellItem {
    /// Its place in the list, which a click gives back.
    pub index: i32,
    /// The message it is in and its place there (what its small picture is kept under).
    pub msg: String,
    pub idx: u32,
    /// A small picture of it is loaded.
    pub thumb: bool,
    pub video: bool,
    /// For a screen reader: the kind, the sender and the time.
    pub label: String,
}

/// A row of the Media tab: a month's heading (no cells) or up to four squares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaLine {
    pub heading: String,
    pub cells: Vec<MediaCellItem>,
}

/// One file of the Docs tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocItem {
    pub index: i32,
    pub name: String,
    /// The type and the size, `PDF  184 KB`.
    pub meta: String,
    /// The sender and the time.
    pub who: String,
}

/// One link of the Links tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkItem {
    pub index: i32,
    pub url: String,
    pub who: String,
}

/// The side panel: the tab shown, how many there are of each (what the tab names say), the
/// state of the list shown ("loading", "error", "empty" or "ready", with the words for the first
/// three) and the rows of the tab shown. The Members tab's rows are `MembersView`'s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelView {
    pub tab: &'static str,
    /// The chat is a group: it has a Members tab.
    pub group: bool,
    pub state: &'static str,
    pub note: String,
    /// The count line under the tabs: "21 pictures and videos". Empty for Links.
    pub summary: String,
    pub members: u64,
    pub media: u64,
    pub docs: u64,
    pub media_rows: Vec<MediaLine>,
    pub doc_rows: Vec<DocItem>,
    pub link_rows: Vec<LinkItem>,
}

/// One hit of the search panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindItem {
    pub index: i32,
    pub chat: String,
    pub network: &'static str,
    pub sender: String,
    pub time: String,
    /// The snippet in pieces: the text and whether it is a matched word (drawn bold).
    pub snippet: Vec<(String, bool)>,
    /// The snippet as plain text, for a screen reader.
    pub plain: String,
    pub selected: bool,
}

/// The search panel: "empty", "searching", "none", "error" or "results", the words for the
/// state (the count, for results), and the hits newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindView {
    pub state: &'static str,
    pub note: String,
    pub rows: Vec<FindItem>,
    /// The open chat's title; empty when no chat is open (only All is offered then).
    pub chat_title: String,
    pub in_chat: bool,
    pub placeholder: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Msg,
    Day,
    New,
    Older,
    Loading,
    Start,
    /// Messages between the ones above and below are not loaded yet.
    Gap,
    /// A little room under the newest message, so it is not flush with the message box. The
    /// shell adds it after the rows are built.
    Pad,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Msg => "msg",
            Kind::Day => "day",
            Kind::New => "new",
            Kind::Older => "older",
            Kind::Loading => "loading",
            Kind::Start => "start",
            Kind::Gap => "gap",
            Kind::Pad => "pad",
        }
    }
}

/// One file or picture under a message.
#[derive(Debug, Clone, PartialEq)]
pub struct FileView {
    pub name: String,
    pub meta: String,
    /// A picture drawn in the message (a placeholder until it is loaded), not a plain file card.
    pub picture: bool,
    /// "idle", "downloading", "loading", "failed", "browser", "blocked", "ready" or "thumb".
    pub state: &'static str,
    /// The words under the name for that state.
    pub note: String,
    /// The loaded thumbnail and the size it is drawn at.
    pub thumb: Option<(MediaKey, u32, u32)>,
    /// A web address stands in for the download: "Open in browser" is offered.
    pub browser: bool,
    /// An audio file or voice note: the card has a play button and a seek bar.
    pub audio: Option<AudioView>,
    /// A sticker: drawn small, with no frame.
    pub sticker: bool,
}

/// The player part of an audio card.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioView {
    /// A voice note: the speed button shows.
    pub voice: bool,
    /// "idle", "loading", "playing", "paused" or "failed".
    pub play: &'static str,
    /// How far along, 0 to 1.
    pub progress: f32,
    /// "0:12 / 0:31"; before it plays, the size.
    pub clock: String,
    /// "1x", "1.5x" or "2x".
    pub speed: &'static str,
}

/// What the message rows are drawn against besides the messages: the clock and layout, and the
/// downloads, pictures and photos held for the network.
pub struct Look<'a> {
    pub clock: &'a Clock,
    pub fmt: Fmt,
    pub media: &'a NetMedia,
    /// `[media] inline_images`: off draws every picture as a plain file card.
    pub inline: bool,
    /// `[media] max_file_mb` in bytes: a file over it is not downloaded, and its card says so.
    pub max_bytes: u64,
}

/// What the card of a file that is never opened here says: its kind, by the ending of its name.
fn blocked_note(name: Option<&str>) -> String {
    match name.and_then(|n| n.rsplit_once('.')).map(|(_, e)| e) {
        Some(ext)
            if !ext.is_empty() && ext.len() <= 5 && ext.chars().all(char::is_alphanumeric) =>
        {
            format!("BLOCKED - .{} not opened", ext.to_ascii_lowercase())
        }
        _ => "BLOCKED - executable not opened".to_string(),
    }
}

/// The card or picture for attachment `idx` of message `msg`.
fn file_view(a: &Attachment, chat: &str, msg: &str, idx: usize, look: &Look) -> FileView {
    let key = MediaKey {
        chat: chat.to_string(),
        msg: msg.to_string(),
        idx: u32::try_from(idx).unwrap_or(u32::MAX),
    };
    let item = look.media.get(&key);
    let picture = a.kind.is_picture() && look.inline;
    let downloadable = !a.fetch_ref.is_empty() || a.open_url.is_some();
    let thumb = look
        .media
        .thumbs
        .get(&key)
        .filter(|_| look.inline && item.is_some_and(|i| i.view == View::Shown))
        .map(|p| (key.clone(), p.w, p.h));
    let (state, note, browser) = match item {
        Some(i) => match (&i.fetch, &i.view) {
            (Fetch::Downloading(_), _) => ("downloading", "Downloading...".to_string(), false),
            (Fetch::Failed { reason, fallback }, _) if fallback.is_some() => {
                ("browser", reason.clone(), true)
            }
            (Fetch::Failed { reason, .. }, _) => ("failed", format!("FAILED - {reason}"), false),
            (_, View::Failed(reason)) => ("failed", reason.clone(), false),
            (_, View::Decoding) => ("loading", "Loading preview...".to_string(), false),
            (_, View::Shown) if thumb.is_some() => ("thumb", String::new(), false),
            (Fetch::Ready(_), _) if i.opened => ("ready", "Opened".to_string(), false),
            (Fetch::Ready(_), _) => ("ready", "Downloaded".to_string(), false),
            _ => ("idle", String::new(), false),
        },
        None => ("idle", String::new(), false),
    };
    let too_big = downloadable && a.size.is_some_and(|s| s > look.max_bytes);
    let (state, note) = if state == "idle" && is_blocked(a.name.as_deref(), a.mime.as_deref()) {
        ("blocked", blocked_note(a.name.as_deref()))
    } else if state == "idle" && too_big {
        // A click would only say so in a notice: the card says it before anyone tries.
        (
            "failed",
            format!("TOO BIG - over {} MB", look.max_bytes / (1024 * 1024)),
        )
    } else if state == "idle" && picture && downloadable {
        ("idle", "Click to load".to_string())
    } else {
        (state, note)
    };
    // The backend's own words for a file that only has a web address repeat the button beside
    // them. The card says what the file is and where it lives instead.
    let note = if state == "browser" && note == "FILE: open in browser" {
        format!("{}  -  OneDrive", markup::file_meta(a))
    } else {
        note
    };
    let (state, note) = match item {
        Some(i) if i.cannot_play && a.kind == MediaKind::Audio => {
            ("failed", "FAILED - cannot play".to_string())
        }
        _ => (state, note),
    };
    let audio = audio_view(a, &key, item, state, look);
    // A voice note arrives with no name of its own.
    let name = match a.name.as_deref().filter(|n| !n.trim().is_empty()) {
        None if audio::is_voice(a) => "Voice message".to_string(),
        _ => markup::file_name(a),
    };
    FileView {
        name,
        // A sticker has no type to name: only its size.
        meta: if a.kind == MediaKind::Sticker {
            a.size.map(markup::human_size).unwrap_or_default()
        } else {
            markup::file_meta(a)
        },
        picture,
        state,
        note,
        thumb,
        browser,
        audio,
        sticker: a.kind == MediaKind::Sticker,
    }
}

/// The player card of an audio attachment, in the states where a card can be played: not for a
/// file that is blocked, too big or has only a web address, which keep the plain card.
fn audio_view(
    a: &Attachment,
    key: &MediaKey,
    item: Option<&crate::pics::Item>,
    state: &str,
    look: &Look,
) -> Option<AudioView> {
    if a.kind != MediaKind::Audio {
        return None;
    }
    let bad = item.is_some_and(|i| i.cannot_play);
    if !bad && !matches!(state, "idle" | "downloading" | "loading" | "ready") {
        return None;
    }
    let now = look.media.now.as_ref().filter(|n| n.key == *key);
    let play = match (bad, now.map(|n| n.state)) {
        (true, _) => "failed",
        (_, Some(NowState::Playing)) => "playing",
        (_, Some(NowState::Paused)) => "paused",
        (_, Some(NowState::Fetching)) => "loading",
        _ if state == "downloading" => "loading",
        _ => "idle",
    };
    let clock = match now {
        Some(n) if n.len_ms > 0 => {
            format!("{} / {}", audio::clock(n.pos_ms), audio::clock(n.len_ms))
        }
        Some(n) if n.state == NowState::Fetching => "Downloading...".to_string(),
        Some(n) => audio::clock(n.pos_ms),
        None if state == "downloading" => "Downloading...".to_string(),
        None => a.size.map(markup::human_size).unwrap_or_default(),
    };
    let progress = now
        .filter(|n| n.len_ms > 0)
        .map_or(0.0, |n| (n.pos_ms as f32 / n.len_ms as f32).clamp(0.0, 1.0));
    Some(AudioView {
        // The player's word for the note playing (it reads the file), the file's type otherwise:
        // a Teams voice note can come with no type at all.
        voice: now.map_or_else(|| audio::is_voice(a), |n| n.voice),
        play,
        progress,
        clock,
        speed: audio::speed_word(look.media.speed),
    })
}

/// One row of the conversation: a message, or a day line, the NEW line, or the top-of-list row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MsgItem {
    pub kind: Kind,
    /// The network's message id; empty on the other kinds of row.
    pub id: String,
    /// The message the keyboard is on.
    pub selected: bool,
    /// What the network lets you do to this message, and what you may: each button and key of
    /// the message exists only when it is true.
    pub can_reply: bool,
    pub can_react: bool,
    pub can_edit: bool,
    pub can_delete: bool,
    pub label: String,
    pub head: bool,
    /// The last message of its run: the next row is not a message of the same run.
    pub run_end: bool,
    pub sender: String,
    pub initials: String,
    pub tint: Rgb,
    pub time: String,
    /// None when the message has no text of its own (only files).
    pub body: Option<StyledText>,
    pub mine: bool,
    /// The quoted message's id, for a click on the quote.
    pub reply_id: String,
    pub reply_sender: String,
    pub reply_text: String,
    pub reactions: Vec<(String, u32, bool)>,
    pub edited: bool,
    /// "", "pending", "failed", "sent", "delivered" or "read".
    pub state: &'static str,
    pub fail_reason: String,
    /// "Uploading 45%" while one of your files is on its way.
    pub progress: String,
    pub files: Vec<FileView>,
    /// Whose profile photo the avatar can show, and whether it is loaded.
    pub person: String,
    pub photo: bool,
    /// Arrived a moment ago (live, or sent by you): the row fades in. Set by the shell.
    pub fresh: bool,
    /// A sticker on its own: drawn with no bubble and its time under it.
    pub sticker: bool,
}

fn row(kind: Kind, label: &str) -> MsgItem {
    MsgItem {
        kind,
        label: label.to_string(),
        ..MsgItem::default()
    }
}

/// Who sent a message, for runs and colours: their network id when known. `:me` cannot clash
/// with a real id (Teams ids are GUIDs, WhatsApp ids have an `@`).
fn person_key(m: &ChatMessage) -> &str {
    if m.from_me {
        ":me"
    } else if m.sender_id.is_empty() {
        &m.sender
    } else {
        &m.sender_id
    }
}

/// Yours and confirmed by the network.
fn sent_by_me(m: &ChatMessage) -> bool {
    m.from_me && m.state == MessageState::Sent
}

/// What one of your messages shows beside its time. `read_mark` is the id of your newest message
/// everyone has read: it reads `read`, and each later one `delivered` once it reached everyone
/// or `sent` while it has not. Older history, and messages from before tracking started, show
/// nothing. Receipts are WhatsApp only, so on Teams only the sending state appears.
fn state_of(m: &ChatMessage, r: Receipts, read_mark: Option<&str>) -> &'static str {
    match &m.state {
        MessageState::Pending if m.from_me => return "pending",
        MessageState::Failed(_) => return "failed",
        _ => {}
    }
    if !sent_by_me(m) {
        return "";
    }
    if read_mark == Some(m.id.as_str()) {
        return "read";
    }
    let in_progress = !r.read.is_some_and(|read| m.ts <= read) && r.since.is_some_and(|s| m.ts > s);
    match r.delivered {
        Some(d) if in_progress && m.ts <= d => "delivered",
        Some(_) if in_progress => "sent",
        _ => "",
    }
}

/// Rendered message bodies by message id. Turning text into marked-up text is the dearest part of
/// a refresh, and a refresh happens on every key press, so a body is made once and kept until
/// the message's text, mentions, attachments or deleted mark change. Whatever a pass did not ask
/// for is dropped, so the cache never outgrows the chat it serves.
#[derive(Default)]
pub struct BodyCache {
    kept: HashMap<String, (u64, Option<StyledText>)>,
    next: HashMap<String, (u64, Option<StyledText>)>,
    /// Bodies actually rendered (not found in the cache), for the tests.
    pub renders: usize,
}

impl BodyCache {
    /// Starts a pass: what it asks for is kept, the rest goes at `end_pass`.
    fn begin_pass(&mut self) {
        self.next.clear();
    }

    fn end_pass(&mut self) {
        std::mem::swap(&mut self.kept, &mut self.next);
        self.next.clear();
    }

    /// Forgets everything (another chat is open).
    pub fn clear(&mut self) {
        self.kept.clear();
        self.next.clear();
    }

    fn body(&mut self, m: &ChatMessage, deleted: bool, text: &str) -> Option<StyledText> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (text, deleted, m.attachments.len(), m.mentions.len()).hash(&mut h);
        for p in &m.mentions {
            p.name.hash(&mut h);
        }
        let fp = h.finish();
        let hit = self.kept.remove(&m.id).filter(|(old, _)| *old == fp);
        let rendered = match hit {
            Some((_, body)) => body,
            None => {
                self.renders += 1;
                (!text.trim().is_empty())
                    .then(|| markup::body(text, if deleted { &[] } else { &m.mentions }))
            }
        };
        self.next.insert(m.id.clone(), (fp, rendered.clone()));
        rendered
    }
}

fn message_item(
    m: &ChatMessage,
    head: bool,
    state: &'static str,
    caps: Capabilities,
    selected: bool,
    cache: &mut BodyCache,
    look: &Look,
) -> MsgItem {
    let deleted = matches!(m.state, MessageState::Deleted);
    let text = if deleted {
        "[message deleted]".to_string()
    } else if m.attachments.is_empty() {
        m.text.clone()
    } else {
        markup::strip_markers(&m.text, m.attachments.len())
    };
    // Only a message the network has confirmed has an id it can act on.
    let actionable = matches!(m.state, MessageState::Sent);
    let label = if m.from_me { "You" } else { m.sender.as_str() };
    let (reply_id, reply_sender, reply_text) = match &m.reply_to {
        Some(q) => (
            q.id.clone(),
            if q.sender.is_empty() {
                "message"
            } else {
                &q.sender
            }
            .to_string(),
            if q.preview.is_empty() {
                "[original message not available]"
            } else {
                &q.preview
            }
            .to_string(),
        ),
        None => Default::default(),
    };
    MsgItem {
        kind: Kind::Msg,
        id: m.id.clone(),
        selected,
        can_reply: actionable && caps.reply,
        can_react: actionable && caps.react,
        can_edit: actionable && m.from_me && caps.edit,
        can_delete: actionable && m.from_me && caps.delete,
        label: String::new(),
        head,
        run_end: false,
        sender: label.to_string(),
        initials: initials(label),
        tint: tint(person_key(m)),
        time: String::new(),
        body: cache.body(m, deleted, &text),
        mine: m.from_me,
        reply_id,
        reply_sender,
        reply_text,
        reactions: m
            .reactions
            .iter()
            .map(|r| (r.emoji.clone(), r.count, r.mine))
            .collect(),
        edited: m.edited && !deleted,
        state,
        fail_reason: match &m.state {
            MessageState::Failed(reason) => reason.clone(),
            _ => String::new(),
        },
        progress: String::new(),
        files: if deleted {
            Vec::new()
        } else {
            m.attachments
                .iter()
                .enumerate()
                .map(|(i, a)| file_view(a, &m.chat_id, &m.id, i, look))
                .collect()
        },
        person: m.sender_id.clone(),
        photo: !m.sender_id.is_empty() && look.media.photos.get(&m.sender_id).is_some(),
        fresh: false,
        // Only a sticker with nothing around it loses its bubble: a quote or a caption keeps it.
        sticker: !deleted
            && m.reply_to.is_none()
            && text.trim().is_empty()
            && matches!(m.attachments.as_slice(), [a] if a.kind == MediaKind::Sticker),
    }
}

/// The conversation of `chat_id`: the top-of-list row, then the messages with a day line where
/// the day changes, the NEW line before message `new_from`, one name row per run, and the
/// message `selected` marked.
pub fn message_items(
    data: &NetData,
    chat_id: &str,
    new_from: Option<&str>,
    selected: Option<&str>,
    cache: &mut BodyCache,
    look: &Look,
) -> Vec<MsgItem> {
    let (clock, fmt) = (look.clock, look.fmt);
    let Some(msgs) = data.messages.get(chat_id) else {
        return Vec::new();
    };
    cache.begin_pass();
    // In a one-to-one chat the other person wears the colour the chat list gives the chat, so
    // one person never has two looks.
    let direct = data
        .chats
        .iter()
        .any(|c| c.id == chat_id && c.kind == ChatKind::Direct);
    let mut out = Vec::with_capacity(msgs.len() + 8);
    if !msgs.is_empty() {
        out.push(match data.older.get(chat_id).copied().unwrap_or_default() {
            Older::Idle => row(Kind::Older, "Load older messages"),
            Older::Loading => row(Kind::Loading, "Loading older messages..."),
            Older::AtStart => row(Kind::Start, "Start of conversation"),
        });
    }
    let gap = data.gaps.get(chat_id).map(|(_, id)| id.as_str());
    let receipts = data.receipts.get(chat_id).copied().unwrap_or_default();
    let read_mark = receipts
        .read
        .and_then(|up_to| msgs.iter().rev().find(|m| sent_by_me(m) && m.ts <= up_to))
        .map(|m| m.id.as_str());
    let mut last_day = None;
    let mut prev: Option<&ChatMessage> = None;
    for m in msgs {
        let day = clock.day(m.ts);
        let new_day = day != last_day || prev.is_none();
        if new_day {
            last_day = day;
            out.push(row(Kind::Day, &clock.day_label(m.ts, fmt)));
        }
        let marked = new_from == Some(m.id.as_str());
        if marked {
            out.push(row(Kind::New, "NEW"));
        }
        let head = new_day
            || marked
            || m.reply_to.is_some()
            || prev.is_none_or(|p| person_key(p) != person_key(m) || m.ts - p.ts > RUN_MS);
        let mut item = message_item(
            m,
            head,
            state_of(m, receipts, read_mark),
            data.caps,
            selected == Some(m.id.as_str()),
            cache,
            look,
        );
        if direct && !m.from_me {
            item.tint = tint(chat_id);
        }
        item.time = clock.hm(m.ts, fmt);
        // How far one of your files is on its way.
        if item.state == "pending" {
            if let Some(&(done, total)) = data.progress.get(&m.id) {
                item.progress = attach::progress_text(done, total);
            }
        }
        out.push(item);
        // A jump left the messages after this one out: the row loads them.
        if gap == Some(m.id.as_str()) {
            out.push(row(Kind::Gap, "Load newer messages"));
        }
        prev = Some(m);
    }
    cache.end_pass();
    // A run ends where the next row is not a message that continues it.
    for i in 0..out.len() {
        let next_continues = out
            .get(i + 1)
            .is_some_and(|n| n.kind == Kind::Msg && !n.head);
        out[i].run_end = !next_continues;
    }
    out
}

/// The id of the message the NEW line goes before: the oldest of the `unread` newest messages
/// from other people. None when nothing is unread, or when more is unread than is held (the
/// start of the unread run is not loaded).
pub fn first_unread(data: &NetData, chat_id: &str, unread: u32) -> Option<String> {
    if unread == 0 {
        return None;
    }
    let incoming: Vec<&ChatMessage> = data
        .messages
        .get(chat_id)?
        .iter()
        .filter(|m| !m.from_me)
        .collect();
    let count = usize::try_from(unread).ok()?;
    let at = incoming.len().checked_sub(count)?;
    incoming.get(at).map(|m| m.id.clone())
}

/// `Alex is typing...` for the open chat, or nothing.
pub fn typing_line(data: &NetData, chat_id: &str) -> String {
    data.typing
        .get(chat_id)
        .and_then(|t| t.text())
        .unwrap_or_default()
}

/// `12 members` once the group's members are known.
pub fn subtitle(data: &NetData, chat_id: &str) -> String {
    match data.members.get(chat_id).map(Vec::len) {
        Some(0) | None => String::new(),
        Some(1) => "1 member".to_string(),
        Some(n) => format!("{n} members"),
    }
}

#[cfg(test)]
mod tests {
    use chatcli_core::model::{ChatFlags, ChatKind, PersonRef, QuotedRef, MUTE_FOREVER};
    use chrono::FixedOffset;

    use super::*;

    const T0: i64 = 1_800_000_000_000;

    fn clock() -> Clock {
        Clock {
            now_ms: T0,
            tz: FixedOffset::east_opt(0),
        }
    }

    fn data() -> NetData {
        NetData::new(Network::WhatsApp, T0)
    }

    fn chat(id: &str, ts: i64) -> ChatSummary {
        ChatSummary {
            id: id.into(),
            title: format!("Chat {id}"),
            last_ts: Some(ts),
            ..ChatSummary::blank(Network::WhatsApp)
        }
    }

    fn msg(id: &str, who: &str, ts: i64) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            chat_id: "c".into(),
            sender: who.into(),
            sender_id: who.to_lowercase(),
            from_me: who == "You",
            ts,
            text: format!("text {id}"),
            ..ChatMessage::blank(Network::WhatsApp)
        }
    }

    /// The rows of chat `c` against a clock, the default layout and no downloads.
    fn rows_with(d: &NetData, new_from: Option<&str>, media: &NetMedia) -> Vec<MsgItem> {
        let c = clock();
        let look = Look {
            clock: &c,
            fmt: Fmt::default(),
            media,
            inline: true,
            max_bytes: 25 << 20,
        };
        message_items(d, "c", new_from, None, &mut BodyCache::default(), &look)
    }

    fn rows(d: &NetData) -> Vec<MsgItem> {
        rows_with(d, None, &NetMedia::default())
    }

    fn kinds(rows: &[MsgItem]) -> Vec<Kind> {
        rows.iter().map(|r| r.kind).collect()
    }

    #[test]
    fn a_jump_gap_shows_one_row_that_loads_the_newer_messages_after_the_window() {
        let mut d = data();
        d.messages.insert(
            "c".into(),
            vec![
                msg("m1", "Alex", T0),
                msg("m2", "Alex", T0 + 1),
                msg("m3", "Alex", T0 + 2),
            ],
        );
        assert!(!kinds(&rows(&d)).contains(&Kind::Gap));
        d.gaps.insert("c".into(), (T0 + 1, "m2".into()));
        let r = rows(&d);
        let at = r
            .iter()
            .position(|x| x.kind == Kind::Gap)
            .expect("a gap row");
        assert_eq!(
            r[at - 1].id,
            "m2",
            "right after the message the gap starts after"
        );
        assert_eq!(r[at + 1].id, "m3");
        assert_eq!(r.iter().filter(|x| x.kind == Kind::Gap).count(), 1);
        assert_eq!(Kind::Gap.word(), "gap");
        // Open-ended: nothing held after it, the row ends the list.
        d.gaps.insert("c".into(), (T0 + 2, "m3".into()));
        assert_eq!(rows(&d).last().map(|x| x.kind), Some(Kind::Gap));
    }

    #[test]
    fn tints_are_stable_readable_and_never_red() {
        assert_eq!(tint("Alex"), tint("Alex"));
        let lum = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        for (r, g, b) in TINTS {
            let l = 0.2126 * lum(r) + 0.7152 * lum(g) + 0.0722 * lum(b);
            assert!(1.05 / (l + 0.05) >= 4.5, "{r:02x}{g:02x}{b:02x}");
            assert!(!(r > g + 60 && r > b + 60), "reddish {r:02x}{g:02x}{b:02x}");
        }
    }

    #[test]
    fn initials_are_the_first_and_last_word() {
        assert_eq!(initials("Alex Example"), "AE");
        assert_eq!(initials("alex"), "A");
        assert_eq!(initials("Mary Jane Watson"), "MW");
        assert_eq!(initials(""), "");
    }

    #[test]
    fn status_words_follow_the_status() {
        let word = |s: &Status, re| status_chip(s, re).0;
        assert_eq!(word(&Status::Starting, false), "CONNECTING");
        assert_eq!(word(&Status::Connecting, true), "RECONNECTING");
        assert_eq!(
            word(&Status::NeedsLogin { reason: None }, false),
            "SIGN-IN NEEDED"
        );
        assert_eq!(word(&Status::Qr { code: "x".into() }, false), "SCAN QR");
        assert_eq!(
            word(
                &Status::Online {
                    live: true,
                    detail: None
                },
                false
            ),
            "LIVE"
        );
        assert_eq!(
            word(
                &Status::Online {
                    live: false,
                    detail: None
                },
                false
            ),
            "NOT LIVE"
        );
        let err = Status::Error {
            message: "bad".into(),
        };
        assert_eq!(status_chip(&err, false), ("ERROR", Tone::Danger));
        // Only an error is red, and only a sign-in or a drop asks for attention.
        assert_eq!(
            status_chip(&Status::NeedsLogin { reason: None }, false).1,
            Tone::Warn
        );
        assert_eq!(status_chip(&Status::Connecting, false).1, Tone::Neutral);
        assert_eq!(banner(&err, false), "ERROR: bad");
        assert_eq!(banner(&Status::Connecting, true), "Reconnecting...");
        assert_eq!(banner(&Status::Connecting, false), "");
        let slow = Status::Online {
            live: false,
            detail: Some("relay not set up".into()),
        };
        assert_eq!(banner(&slow, false), "NOT LIVE: relay not set up");
    }

    #[test]
    fn a_tab_counts_unread_without_muted_chats_and_flags_mentions() {
        let mut d = data();
        d.chats = vec![
            ChatSummary {
                unread: 3,
                mentions: 1,
                ..chat("a", 1)
            },
            ChatSummary {
                unread: 9,
                mentions: 2,
                flags: ChatFlags {
                    muted_until: Some(MUTE_FOREVER),
                    ..ChatFlags::default()
                },
                ..chat("b", 2)
            },
        ];
        let t = tab(&d, false);
        assert_eq!(
            (t.unread, t.mention, t.key, t.initials.as_str()),
            (3, true, "whatsapp", "W")
        );
        d.chats[0].mentions = 0;
        assert!(
            !tab(&d, false).mention,
            "a muted chat's mention does not count"
        );
    }

    #[test]
    fn the_list_has_pinned_and_chats_headings_only_when_something_is_pinned() {
        let mut d = data();
        let mut pinned = chat("p", 1);
        pinned.flags.pinned = true;
        let mut hidden = chat("h", 9);
        hidden.flags.hidden = true;
        d.chats = vec![pinned, chat("a", 5), hidden, chat("b", 4)];
        let items = chat_items(&d, &clock(), Fmt::default(), false, &NetMedia::default());
        let ids: Vec<(&str, &str)> = items.iter().map(|c| (c.section, c.id.as_str())).collect();
        assert_eq!(
            ids,
            [
                ("Pinned", ""),
                ("", "p"),
                ("Chats", ""),
                ("", "a"),
                ("", "b")
            ]
        );
        d.chats.remove(0);
        let items = chat_items(&d, &clock(), Fmt::default(), false, &NetMedia::default());
        assert!(items.iter().all(|c| c.section.is_empty()) && items.len() == 2);
    }

    #[test]
    fn a_chat_row_carries_unread_mention_mute_and_time() {
        let mut d = data();
        let mut c = chat("a", T0 - 5 * 60_000);
        c.unread = 4;
        c.mentions = 1;
        c.kind = ChatKind::Group;
        c.flags.muted_until = Some(MUTE_FOREVER);
        d.chats = vec![c];
        let item = &chat_items(&d, &clock(), Fmt::default(), false, &NetMedia::default())[0];
        assert_eq!(
            (item.unread, item.mention, item.muted, item.group),
            (4, true, true, true)
        );
        assert_eq!(
            (item.time.as_str(), item.initials.as_str()),
            ("07:55", "CA")
        );
    }

    #[test]
    fn runs_share_a_name_row_for_five_minutes_and_one_sender() {
        let mut d = data();
        let m = 60_000;
        d.messages.insert(
            "c".into(),
            vec![
                msg("1", "Alex", T0),
                msg("2", "Alex", T0 + 2 * m),
                msg("3", "Alex", T0 + 9 * m),
                msg("4", "Sam", T0 + 10 * m),
                msg("5", "You", T0 + 11 * m),
            ],
        );
        let r = rows(&d);
        assert_eq!(r[0].kind, Kind::Older);
        assert_eq!(r[1].kind, Kind::Day);
        let heads: Vec<bool> = r[2..].iter().map(|x| x.head).collect();
        assert_eq!(heads, [true, false, true, true, true]);
        assert!(r[6].mine && r[6].sender == "You");
    }

    #[test]
    fn a_run_ends_where_the_next_row_is_not_a_message_that_continues_it() {
        let mut d = data();
        let m = 60_000;
        d.messages.insert(
            "c".into(),
            vec![
                msg("1", "Alex", T0),
                msg("2", "Alex", T0 + m),
                msg("3", "Alex", T0 + 2 * m),
                msg("4", "Sam", T0 + 3 * m),
            ],
        );
        let ends: Vec<bool> = rows(&d)[2..].iter().map(|x| x.run_end).collect();
        assert_eq!(ends, [false, false, true, true]);
        // The NEW line between two messages of one sender closes the run before it.
        let r = rows_with(&d, Some("3"), &NetMedia::default());
        let ends: Vec<(Kind, bool)> = r[2..].iter().map(|x| (x.kind, x.run_end)).collect();
        assert_eq!(
            ends,
            [
                (Kind::Msg, false),
                (Kind::Msg, true),
                (Kind::New, true),
                (Kind::Msg, true),
                (Kind::Msg, true)
            ]
        );
    }

    #[test]
    fn a_reply_carries_the_id_of_the_message_it_quotes() {
        let mut d = data();
        let mut reply = msg("2", "Alex", T0 + 1000);
        reply.reply_to = Some(QuotedRef {
            id: "1".into(),
            sender: "Sam".into(),
            sender_id: String::new(),
            preview: "hello".into(),
        });
        d.messages
            .insert("c".into(), vec![msg("1", "Sam", T0), reply]);
        let r = rows(&d);
        assert_eq!(r[3].reply_id, "1");
        assert_eq!(rows(&d)[2].reply_id, "");
    }

    #[test]
    fn a_new_day_a_reply_and_the_new_line_start_a_run() {
        let mut d = data();
        let day = 24 * 3_600_000;
        let mut reply = msg("3", "Alex", T0 + 1000);
        reply.reply_to = Some(QuotedRef {
            id: "1".into(),
            sender: "Sam".into(),
            sender_id: String::new(),
            preview: String::new(),
        });
        d.messages.insert(
            "c".into(),
            vec![
                msg("1", "Alex", T0 - day),
                msg("2", "Alex", T0),
                reply,
                msg("4", "Alex", T0 + 2000),
            ],
        );
        let r = rows_with(&d, Some("4"), &NetMedia::default());
        assert_eq!(
            kinds(&r),
            [
                Kind::Older,
                Kind::Day,
                Kind::Msg,
                Kind::Day,
                Kind::Msg,
                Kind::Msg,
                Kind::New,
                Kind::Msg
            ]
        );
        assert!(r[4].head, "first of the day");
        assert!(r[5].head, "a reply");
        assert!(r[7].head, "after the NEW line");
        assert_eq!(r[5].reply_sender, "Sam");
        assert_eq!(r[5].reply_text, "[original message not available]");
        assert_eq!(r[1].label, "Yesterday");
        assert_eq!(r[3].label, "Today");
    }

    #[test]
    fn the_new_line_goes_before_the_oldest_unread_incoming_message() {
        let mut d = data();
        d.messages.insert(
            "c".into(),
            vec![
                msg("1", "Alex", 1),
                msg("2", "You", 2),
                msg("3", "Alex", 3),
                msg("4", "You", 4),
                msg("5", "Alex", 5),
            ],
        );
        assert_eq!(first_unread(&d, "c", 0), None);
        assert_eq!(first_unread(&d, "c", 1).as_deref(), Some("5"));
        assert_eq!(first_unread(&d, "c", 2).as_deref(), Some("3"));
        assert_eq!(first_unread(&d, "c", 3).as_deref(), Some("1"));
        assert_eq!(first_unread(&d, "c", 4), None, "more unread than is held");
        assert_eq!(first_unread(&d, "none", 1), None);
    }

    #[test]
    fn the_top_row_follows_the_older_state() {
        let mut d = data();
        d.messages.insert("c".into(), vec![msg("1", "Alex", T0)]);
        assert_eq!(rows(&d)[0].kind, Kind::Older);
        d.older.insert("c".into(), Older::Loading);
        assert_eq!(rows(&d)[0].kind, Kind::Loading);
        d.older.insert("c".into(), Older::AtStart);
        assert_eq!(rows(&d)[0].kind, Kind::Start);
        d.messages.insert("c".into(), Vec::new());
        assert!(rows(&d).is_empty(), "an empty chat shows nothing");
    }

    #[test]
    fn own_messages_show_sending_not_sent_and_the_receipts() {
        let mut d = data();
        let mut pending = msg("p", "You", T0 + 50);
        pending.state = MessageState::Pending;
        let mut failed = msg("f", "You", T0 + 60);
        failed.state = MessageState::Failed("refused".into());
        d.messages.insert(
            "c".into(),
            vec![
                msg("old", "You", T0 - 10),
                msg("read", "You", T0),
                msg("deliv", "You", T0 + 10),
                msg("sent", "You", T0 + 20),
                msg("theirs", "Alex", T0 + 30),
                pending,
                failed,
            ],
        );
        d.apply_receipts("c".into(), Some(T0), Some(T0 + 10), Some(T0 - 5));
        let r = rows(&d);
        let state = |i: usize| {
            r.iter()
                .filter(|x| x.kind == Kind::Msg)
                .nth(i)
                .unwrap()
                .state
        };
        assert_eq!(state(0), "", "sent before tracking began");
        assert_eq!(state(1), "read");
        assert_eq!(state(2), "delivered");
        assert_eq!(state(3), "sent");
        assert_eq!(state(4), "", "someone else's");
        assert_eq!(state(5), "pending");
        assert_eq!(state(6), "failed");
        let failed = r.iter().find(|x| x.state == "failed").unwrap();
        assert_eq!(failed.fail_reason, "refused");
        // No receipts at all (Teams): only the sending state shows.
        d.receipts.clear();
        let r = rows(&d);
        assert!(r
            .iter()
            .filter(|x| x.kind == Kind::Msg)
            .take(5)
            .all(|x| x.state.is_empty()));
    }

    #[test]
    fn deleted_edited_and_file_only_messages() {
        let mut d = data();
        let mut deleted = msg("d", "Alex", T0);
        deleted.state = MessageState::Deleted;
        deleted.text.clear();
        deleted.edited = true;
        let mut edited = msg("e", "Alex", T0 + 1);
        edited.edited = true;
        let mut file = msg("f", "Alex", T0 + 2);
        file.text = "[document: notes.txt]".into();
        file.attachments = vec![chatcli_core::model::Attachment {
            kind: chatcli_core::model::MediaKind::Document,
            name: Some("notes.txt".into()),
            mime: None,
            size: Some(1200),
            fetch_ref: chatcli_core::model::FetchRef::default(),
            open_url: None,
        }];
        d.messages.insert("c".into(), vec![deleted, edited, file]);
        let r: Vec<MsgItem> = rows(&d)
            .into_iter()
            .filter(|x| x.kind == Kind::Msg)
            .collect();
        assert!(
            r[0].body.is_some() && !r[0].edited,
            "a deleted message says so, never (edited)"
        );
        assert!(r[1].edited);
        assert!(r[2].body.is_none(), "the marker text goes, the card stays");
        assert_eq!(
            (r[2].files[0].name.as_str(), r[2].files[0].meta.as_str()),
            ("notes.txt", "TXT  2 KB")
        );
    }

    #[test]
    fn the_typing_line_and_the_member_count() {
        let mut d = data();
        assert_eq!(typing_line(&d, "c"), "");
        d.apply_typing("c".into(), "Riley Sample", true, T0);
        assert_eq!(typing_line(&d, "c"), "Riley Sample is typing...");
        assert_eq!(subtitle(&d, "c"), "");
        d.apply_members(
            "c".into(),
            vec![
                PersonRef {
                    id: "1".into(),
                    name: "A".into(),
                },
                PersonRef {
                    id: "2".into(),
                    name: "B".into(),
                },
            ],
        );
        assert_eq!(subtitle(&d, "c"), "2 members");
    }

    fn items_with(d: &NetData, selected: Option<&str>, cache: &mut BodyCache) -> Vec<MsgItem> {
        let c = clock();
        let media = NetMedia::default();
        let look = Look {
            clock: &c,
            fmt: Fmt::default(),
            media: &media,
            inline: true,
            max_bytes: 25 << 20,
        };
        message_items(d, "c", None, selected, cache, &look)
            .into_iter()
            .filter(|x| x.kind == Kind::Msg)
            .collect()
    }

    #[test]
    fn a_button_exists_only_where_the_network_and_the_message_allow_it() {
        let mut d = data();
        let mut failed = msg("f", "You", T0 + 3);
        failed.state = MessageState::Failed("no".into());
        let mut gone = msg("g", "You", T0 + 4);
        gone.state = MessageState::Deleted;
        d.messages.insert(
            "c".into(),
            vec![
                msg("theirs", "Alex", T0),
                msg("mine", "You", T0 + 1),
                failed,
                gone,
            ],
        );
        let flags = |m: &MsgItem| (m.can_reply, m.can_react, m.can_edit, m.can_delete);
        let mut cache = BodyCache::default();
        // Before the backend reports what it can do, nothing is offered.
        let r = items_with(&d, None, &mut cache);
        assert!(r.iter().all(|m| flags(m) == (false, false, false, false)));
        d.caps = Capabilities::all();
        let r = items_with(&d, None, &mut cache);
        assert_eq!(
            flags(&r[0]),
            (true, true, false, false),
            "not yours: no edit, no delete"
        );
        assert_eq!(flags(&r[1]), (true, true, true, true));
        assert_eq!(
            flags(&r[2]),
            (false, false, false, false),
            "a failed send has no network id"
        );
        assert_eq!(
            flags(&r[3]),
            (false, false, false, false),
            "a deleted message"
        );
        // A network that cannot edit shows no edit even on your own message.
        d.caps.edit = false;
        d.caps.react = false;
        let r = items_with(&d, None, &mut cache);
        assert_eq!(flags(&r[1]), (true, false, false, true));
    }

    #[test]
    fn the_selected_message_is_marked_and_rows_carry_their_id() {
        let mut d = data();
        d.messages.insert(
            "c".into(),
            vec![msg("a", "Alex", T0), msg("b", "Alex", T0 + 1)],
        );
        let mut cache = BodyCache::default();
        let r = items_with(&d, Some("b"), &mut cache);
        assert_eq!((r[0].id.as_str(), r[0].selected), ("a", false));
        assert_eq!((r[1].id.as_str(), r[1].selected), ("b", true));
        assert!(items_with(&d, None, &mut cache).iter().all(|m| !m.selected));
    }

    #[test]
    fn a_body_is_rendered_once_and_again_only_when_its_message_changes() {
        let mut d = data();
        d.messages.insert(
            "c".into(),
            vec![msg("a", "Alex", T0), msg("b", "Alex", T0 + 1)],
        );
        let mut cache = BodyCache::default();
        items_with(&d, None, &mut cache);
        assert_eq!(cache.renders, 2);
        items_with(&d, None, &mut cache);
        items_with(&d, Some("a"), &mut cache);
        assert_eq!(
            cache.renders, 2,
            "a refresh with nothing new renders nothing"
        );
        // An edit renders that one message again.
        d.messages.get_mut("c").unwrap()[0].text = "edited".into();
        items_with(&d, None, &mut cache);
        assert_eq!(cache.renders, 3);
        // A delete does too, and the body then says so.
        d.messages.get_mut("c").unwrap()[1].state = MessageState::Deleted;
        let r = items_with(&d, None, &mut cache);
        assert_eq!(cache.renders, 4);
        assert_eq!(
            r[1].body,
            Some(StyledText::from_plain_text("[message deleted]"))
        );
        // A message that left the chat leaves the cache; coming back renders it again.
        let gone = d.messages.get_mut("c").unwrap().remove(0);
        items_with(&d, None, &mut cache);
        d.messages.get_mut("c").unwrap().insert(0, gone);
        items_with(&d, None, &mut cache);
        assert_eq!(cache.renders, 5);
        cache.clear();
        items_with(&d, None, &mut cache);
        assert_eq!(cache.renders, 7);
    }

    #[test]
    fn hidden_chats_are_listed_only_when_asked() {
        let mut d = data();
        let mut hidden = chat("h", 9);
        hidden.flags.hidden = true;
        d.chats = vec![hidden, chat("a", 5)];
        let ids = |show| {
            chat_items(&d, &clock(), Fmt::default(), show, &NetMedia::default())
                .into_iter()
                .map(|c| (c.id, c.hidden))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(false), [("a".to_string(), false)]);
        assert_eq!(
            ids(true),
            [("h".to_string(), true), ("a".to_string(), false)]
        );
    }

    fn att(kind: MediaKind, name: &str, fetch: &str) -> Attachment {
        Attachment {
            kind,
            name: Some(name.into()),
            mime: None,
            size: Some(2048),
            fetch_ref: chatcli_core::model::FetchRef::new(fetch),
            open_url: None,
        }
    }

    fn card(a: &Attachment, media: &NetMedia, inline: bool) -> FileView {
        let c = clock();
        let look = Look {
            clock: &c,
            fmt: Fmt::default(),
            media,
            inline,
            max_bytes: 25 << 20,
        };
        file_view(a, "c", "m", 0, &look)
    }

    fn key() -> MediaKey {
        MediaKey {
            chat: "c".into(),
            msg: "m".into(),
            idx: 0,
        }
    }

    fn picture(w: u32, h: u32) -> crate::pics::Picture {
        crate::pics::Picture {
            w,
            h,
            px: slint::SharedPixelBuffer::new(w, h),
        }
    }

    #[test]
    fn a_sticker_is_a_picture_without_a_frame_and_its_placeholder_says_so() {
        let sticker = Attachment {
            kind: MediaKind::Sticker,
            name: None,
            mime: Some("image/webp".into()),
            size: Some(9_000),
            fetch_ref: chatcli_core::model::FetchRef::new("r"),
            open_url: None,
        };
        let mut media = NetMedia::default();
        // Not loaded yet: the placeholder card, named for what it is.
        let v = card(&sticker, &media, true);
        assert_eq!(
            (v.picture, v.sticker, v.state, v.name.as_str()),
            (true, true, "idle", "Sticker")
        );
        assert_eq!(
            (v.note.as_str(), v.meta.as_str()),
            ("Click to load", "9 KB")
        );
        // Pictures switched off in the settings: still a card that names a sticker.
        let v = card(&sticker, &media, false);
        assert_eq!(
            (v.picture, v.sticker, v.name.as_str()),
            (false, true, "Sticker")
        );
        // Loaded: the picture, with its decoded size.
        let k = key();
        media.entry(k.clone()).fetch = Fetch::Ready("x.webp".into());
        media.entry(k.clone()).view = View::Shown;
        media.thumbs.insert(k, picture(280, 280));
        let v = card(&sticker, &media, true);
        assert_eq!((v.state, v.sticker), ("thumb", true));
        assert_eq!(v.thumb.map(|t| (t.1, t.2)), Some((280, 280)));
        // Pictures off: a picture that is held is not drawn; the card opens it in its app.
        let v = card(&sticker, &media, false);
        assert_eq!(v.state, "ready");
        assert!(v.thumb.is_none());
        // A photo is not a sticker.
        let photo = att(MediaKind::Image, "p.png", "r");
        assert!(!card(&photo, &NetMedia::default(), true).sticker);
    }

    #[test]
    fn a_lone_sticker_has_no_bubble_but_a_quote_or_a_caption_keeps_it() {
        let sticker = Attachment {
            kind: MediaKind::Sticker,
            name: None,
            mime: None,
            size: Some(9_000),
            fetch_ref: chatcli_core::model::FetchRef::new("r"),
            open_url: None,
        };
        let mut d = data();
        d.chats = vec![chat("c", 1)];
        let mut plain = msg("s1", "Alex", T0 + 1);
        plain.text = "[sticker]".into();
        plain.attachments = vec![sticker.clone()];
        let mut quoting = plain.clone();
        quoting.id = "s2".into();
        quoting.reply_to = Some(chatcli_core::model::QuotedRef {
            id: "x".into(),
            sender: "Sam".into(),
            sender_id: String::new(),
            preview: "hi".into(),
        });
        let mut caption = plain.clone();
        caption.id = "s3".into();
        caption.text = "[sticker] look at this".into();
        let mut photo = plain.clone();
        photo.id = "s4".into();
        photo.attachments[0].kind = MediaKind::Image;
        photo.text = "[image]".into();
        d.messages
            .insert("c".into(), vec![plain, quoting, caption, photo]);
        let rows = rows_with(&d, None, &NetMedia::default());
        let flags: Vec<bool> = rows
            .iter()
            .filter(|r| r.kind == Kind::Msg)
            .map(|r| r.sticker)
            .collect();
        assert_eq!(flags, [true, false, false, false]);
        let first = rows.iter().find(|r| r.id == "s1").unwrap();
        assert!(
            first.body.is_none(),
            "no text of its own: the marker is dropped"
        );
    }

    #[test]
    fn a_picture_card_follows_its_download_and_preview() {
        let img = att(MediaKind::Image, "sunset.png", "r");
        let mut media = NetMedia::default();
        let v = card(&img, &media, true);
        assert_eq!(
            (v.picture, v.state, v.note.as_str()),
            (true, "idle", "Click to load")
        );
        assert_eq!(v.meta, "PNG  2 KB");

        media.entry(key()).fetch = Fetch::Downloading(crate::pics::Then::View);
        let v = card(&img, &media, true);
        assert_eq!(
            (v.state, v.note.as_str()),
            ("downloading", "Downloading...")
        );

        media.entry(key()).fetch = Fetch::Ready("C:/cache/x.png".into());
        media.entry(key()).view = View::Decoding;
        let v = card(&img, &media, true);
        assert_eq!(
            (v.state, v.note.as_str()),
            ("loading", "Loading preview...")
        );

        media.thumbs.insert(key(), picture(360, 203));
        media.entry(key()).view = View::Shown;
        let v = card(&img, &media, true);
        assert_eq!(v.state, "thumb");
        assert_eq!(v.thumb.as_ref().map(|t| (t.1, t.2)), Some((360, 203)));

        // A picture that was pushed out of the cache is never drawn as a blank.
        let mut gone = NetMedia::default();
        gone.entry(key()).fetch = Fetch::Ready("C:/cache/x.png".into());
        gone.entry(key()).view = View::Shown;
        let v = card(&img, &gone, true);
        assert!(v.thumb.is_none() && v.state != "thumb", "{:?}", v.state);

        media.entry(key()).view = View::Failed("IMAGE TOO LARGE".into());
        let v = card(&img, &media, true);
        assert_eq!((v.state, v.note.as_str()), ("failed", "IMAGE TOO LARGE"));
    }

    #[test]
    fn a_failed_download_says_why_and_a_web_address_offers_the_browser() {
        let file = att(MediaKind::Document, "report.docx", "r");
        let mut media = NetMedia::default();
        media.entry(key()).fetch = Fetch::Failed {
            reason: "MEDIA EXPIRED".into(),
            fallback: None,
        };
        let v = card(&file, &media, true);
        assert_eq!(
            (v.state, v.note.as_str(), v.browser),
            ("failed", "FAILED - MEDIA EXPIRED", false)
        );
        media.entry(key()).fetch = Fetch::Failed {
            reason: "FILE: open in browser".into(),
            fallback: Some("https://files.example.invalid/r".into()),
        };
        let v = card(&file, &media, true);
        assert_eq!(
            (v.state, v.note.as_str(), v.browser),
            ("browser", "DOCX  2 KB  -  OneDrive", true),
            "the card says what the file is, not what the button beside it does"
        );
        media.entry(key()).fetch = Fetch::Failed {
            reason: "SOMETHING ELSE".into(),
            fallback: Some("https://files.example.invalid/r".into()),
        };
        assert_eq!(card(&file, &media, true).note, "SOMETHING ELSE");
    }

    #[test]
    fn a_file_over_the_download_limit_says_so_on_its_card_before_anyone_clicks() {
        let mut big = att(MediaKind::Document, "archive.zip", "r");
        big.size = Some(30 << 20);
        let v = card(&big, &NetMedia::default(), true);
        assert_eq!(
            (v.state, v.note.as_str()),
            ("failed", "TOO BIG - over 25 MB")
        );
        // At the limit it downloads as usual, and a file with nothing to fetch is left alone.
        big.size = Some(25 << 20);
        assert_eq!(card(&big, &NetMedia::default(), true).state, "idle");
        big.size = Some(30 << 20);
        big.fetch_ref = chatcli_core::model::FetchRef::new("");
        assert_eq!(card(&big, &NetMedia::default(), true).state, "idle");
    }

    #[test]
    fn a_downloaded_file_reads_opened_and_an_executable_reads_blocked() {
        let file = att(MediaKind::Document, "notes.txt", "r");
        let mut media = NetMedia::default();
        let v = card(&file, &media, true);
        assert_eq!((v.picture, v.state, v.note.as_str()), (false, "idle", ""));
        media.entry(key()).fetch = Fetch::Ready("C:/cache/n.txt".into());
        assert_eq!(card(&file, &media, true).note, "Downloaded");
        media.entry(key()).opened = true;
        assert_eq!(card(&file, &media, true).note, "Opened");
        let exe = att(MediaKind::Document, "setup.exe", "r");
        let v = card(&exe, &NetMedia::default(), true);
        assert_eq!(
            (v.state, v.note.as_str()),
            ("blocked", "BLOCKED - .exe not opened")
        );
    }

    #[test]
    fn inline_pictures_off_draws_a_picture_as_a_plain_file_card() {
        let img = att(MediaKind::Image, "sunset.png", "r");
        let v = card(&img, &NetMedia::default(), false);
        assert_eq!((v.picture, v.note.as_str()), (false, ""));
    }

    #[test]
    fn a_file_that_cannot_be_downloaded_does_not_invite_a_click() {
        // Your own file still going out has nothing to fetch yet.
        let img = att(MediaKind::Image, "mine.png", "");
        let v = card(&img, &NetMedia::default(), true);
        assert_eq!(v.note, "");
    }

    #[test]
    fn a_message_going_out_shows_its_upload_progress() {
        let mut d = data();
        let mut m = msg("p", "You", T0);
        m.state = MessageState::Pending;
        m.attachments = vec![att(MediaKind::Document, "a.pdf", "")];
        d.messages.insert("c".into(), vec![m]);
        d.progress.insert("p".into(), (45, 100));
        let items = |d: &NetData| {
            rows(d)
                .into_iter()
                .filter(|r| r.kind == Kind::Msg)
                .collect::<Vec<_>>()
        };
        assert_eq!(items(&d)[0].progress, "Uploading 45%");
        // Before the first progress event, and once the send is confirmed, there is none.
        d.progress.clear();
        assert_eq!(items(&d)[0].progress, "");
        d.progress.insert("p".into(), (45, 100));
        d.messages.get_mut("c").unwrap()[0].state = MessageState::Sent;
        assert_eq!(items(&d)[0].progress, "");
    }

    #[test]
    fn the_settings_page_says_signed_in_where_the_sidebar_says_live() {
        assert_eq!(account_word("LIVE"), "SIGNED IN");
        assert_eq!(account_word("SIGN-IN NEEDED"), "SIGN-IN NEEDED");
        assert_eq!(account_word("NOT LIVE"), "NOT LIVE");
    }

    #[test]
    fn a_one_to_one_preview_drops_the_name_the_title_already_says_and_a_group_keeps_it() {
        let mut c = chat("c", T0);
        c.title = "Alex Example".into();
        c.last_preview = "Alex Example: lunch?".into();
        assert_eq!(preview_line(&c), "lunch?");
        c.last_preview = "You: yes".into();
        assert_eq!(
            preview_line(&c),
            "You: yes",
            "your own name is not the title"
        );
        c.last_preview = "Alex Example: ".into();
        assert_eq!(preview_line(&c), "Alex Example: ", "never an empty line");
        c.kind = ChatKind::Group;
        c.last_preview = "Alex Example: lunch?".into();
        assert_eq!(preview_line(&c), "Alex Example: lunch?");
    }

    #[test]
    fn a_person_wears_the_same_colour_in_the_chat_list_and_in_the_conversation() {
        let mut d = NetData::new(Network::Teams, T0);
        let mut c = chat("19:abc@thread.v2", T0);
        c.kind = ChatKind::Direct;
        d.chats = vec![c.clone()];
        let mut m = msg("1", "Alex", T0);
        m.chat_id = c.id.clone();
        m.sender_id = "aad-guid-1".into();
        d.messages.insert(c.id.clone(), vec![m]);
        let clock = clock();
        let list = chat_items(&d, &clock, Fmt::default(), false, &NetMedia::default());
        let look = Look {
            clock: &clock,
            fmt: Fmt::default(),
            media: &NetMedia::default(),
            inline: true,
            max_bytes: 25 << 20,
        };
        let rows = message_items(&d, &c.id, None, None, &mut BodyCache::default(), &look);
        let shown = rows.iter().find(|r| r.kind == Kind::Msg).unwrap();
        assert_eq!(shown.tint, list[0].tint);
        assert_eq!(
            list[0].person, "aad-guid-1",
            "the person is known from the chat's messages"
        );
        // A group keeps one colour per person.
        d.chats[0].kind = ChatKind::Group;
        let rows = message_items(&d, &c.id, None, None, &mut BodyCache::default(), &look);
        let shown = rows.iter().find(|r| r.kind == Kind::Msg).unwrap();
        assert_eq!(shown.tint, tint("aad-guid-1"));
    }

    #[test]
    fn a_loaded_photo_marks_its_sender_and_a_direct_whatsapp_chat() {
        let mut d = data();
        d.messages.insert("c".into(), vec![msg("1", "Alex", T0)]);
        d.chats = vec![chat("alex@s.whatsapp.net", T0)];
        let mut media = NetMedia::default();
        let r = &rows_with(&d, None, &media)[2];
        assert_eq!((r.person.as_str(), r.photo), ("alex", false));
        media.photos.insert("alex".into(), picture(96, 96));
        media
            .photos
            .insert("alex@s.whatsapp.net".into(), picture(96, 96));
        assert!(rows_with(&d, None, &media)[2].photo);
        let items = chat_items(&d, &clock(), Fmt::default(), false, &media);
        assert_eq!(
            (items[0].person.as_str(), items[0].photo),
            ("alex@s.whatsapp.net", true)
        );
        // A group has no person to show; Teams ids are not people.
        d.chats[0].kind = ChatKind::Group;
        let items = chat_items(&d, &clock(), Fmt::default(), false, &media);
        assert_eq!((items[0].person.as_str(), items[0].photo), ("", false));
    }
}
