//! Files, pictures and photos: choosing and sending files, downloading and opening what others
//! sent, thumbnails and profile photos. The terminal app's rules (`crates/tui/src/app/media.rs`
//! and `everyday.rs`) in plain state. The app never reads a picture, opens a file or touches the
//! clipboard: it queues those jobs (`take_decodes`, `take_open_files`, `take_copy`, `take_trash`)
//! for the driver and learns the answers (`thumb_ready`, `open_done`, `copy_done`).

use std::path::{Path, PathBuf};

use chatcli_client::text::clean_line;
use chatcli_core::limits;
use chatcli_core::log;
use chatcli_core::media::is_blocked;
use chatcli_core::model::{
    Attachment, ChatKind, ChatMessage, Command, MediaKind, MessageState, Network, Status,
};

use super::{too_long, GuiApp, Out, Prompt};
use crate::attach::{self, Card, DropCtx, Hover, Sending};
use crate::markup;
use crate::pics::{self, Fetch, MediaKey, Picture, Then, View};

const MIB: u64 = 1024 * 1024;
/// How many of a chat's newest messages get their pictures downloaded by themselves.
const AUTO_IMAGE_MSGS: usize = 20;
/// Most automatic picture downloads running at once; the rest wait for one to finish.
const AUTO_IMAGE_IN_FLIGHT: usize = 3;
/// Most files in one message box at a time.
const CARDS_MAX: usize = 10;
/// Senders (newest messages first) and chat rows asked for profile photos.
const PHOTO_MSGS: usize = 50;
const PHOTO_CHATS: usize = 12;
/// Longest file name in a question.
const NAME_MAX: usize = 24;

/// A file to open with the system's own app, already past the executable check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenJob {
    /// Pairs the opener's first result with a late launcher failure for the same open.
    pub id: u64,
    pub network: Network,
    pub key: MediaKey,
    pub path: PathBuf,
}

/// What a decode job makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decode {
    Thumb(MediaKey),
    /// A small square for the side panel's Media tab.
    Cell(MediaKey),
    Photo(String),
    /// The small picture of a sticker of the library, by its key.
    Sticker(String),
}

/// A picture file to read and scale off the window thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeJob {
    pub network: Network,
    pub what: Decode,
    pub path: PathBuf,
    /// Files over this are refused (`[media] max_file_mb`).
    pub max_bytes: u64,
}

/// Chosen files to look at off the window thread, and the chat they are for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectJob {
    pub network: Network,
    pub chat_id: String,
    pub paths: Vec<PathBuf>,
}

/// A file card as the message box shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardItem {
    pub name: String,
    /// "184 KB"; empty on a card that cannot go.
    pub size: String,
    /// Why this file cannot be sent; empty when it can.
    pub error: String,
}

/// What decides whether the media follow-ups must be looked at again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MediaSig {
    network: Network,
    chat: Option<String>,
    rev: u64,
    visible: bool,
    previewing: bool,
    online: bool,
}

/// `path` is inside `root`: it starts with it and never climbs out with `..` (`starts_with`
/// compares components and does not normalise, so `root/../x` would pass it).
fn inside(root: &Path, path: &Path) -> bool {
    path.starts_with(root)
        && !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
}

/// What a message's copy puts on the clipboard: its text without the file markers; for a file
/// with no caption, the file names.
pub fn copy_text(m: &ChatMessage) -> String {
    let text = markup::strip_markers(&m.text, m.attachments.len())
        .trim()
        .to_string();
    if !text.is_empty() {
        return text;
    }
    m.attachments
        .iter()
        .filter_map(|a| a.name.clone())
        .collect::<Vec<_>>()
        .join(", ")
}

fn short(name: &str) -> String {
    if name.chars().count() <= NAME_MAX {
        return name.to_string();
    }
    let cut: String = name.chars().take(NAME_MAX - 3).collect();
    format!("{cut}...")
}

impl GuiApp {
    pub fn is_demo(&self) -> bool {
        self.demo
    }

    // ---- queues the driver drains ----

    /// Pictures to read and scale on the worker thread.
    pub fn take_decodes(&mut self) -> Vec<DecodeJob> {
        std::mem::take(&mut self.decodes)
    }

    /// Chosen files to look at on a worker, which answers with `cards_ready`.
    pub fn take_inspects(&mut self) -> Vec<InspectJob> {
        std::mem::take(&mut self.inspects)
    }

    /// Queue a file for the driver to open; its id waits for the first result.
    fn queue_open(&mut self, network: Network, key: MediaKey, path: PathBuf) {
        let id = self.next_open;
        self.next_open += 1;
        self.opens.insert(id, false);
        self.open_files.push(OpenJob {
            id,
            network,
            key,
            path,
        });
    }

    /// Files to hand to the system's app.
    pub fn take_open_files(&mut self) -> Vec<OpenJob> {
        std::mem::take(&mut self.open_files)
    }

    /// Text to put on the clipboard, once.
    pub fn take_copy(&mut self) -> Option<(Network, String)> {
        self.copy.take()
    }

    /// Clipboard pictures that are no longer needed.
    pub fn take_trash(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.trash)
    }

    pub(super) fn max_file_bytes(&self) -> u64 {
        self.settings.media.max_file_mb.saturating_mul(MIB)
    }

    pub(super) fn inline(&self) -> bool {
        self.settings.media.inline_images
    }

    // ---- the driver's answers ----

    /// The system was asked to open a file: say how it went.
    pub fn open_done(&mut self, job: &OpenJob, result: Result<(), String>) {
        let n = job.network;
        // The launcher can fail before this result is delivered: that failure stands.
        let late_first = self.opens.remove(&job.id).unwrap_or(false);
        match result {
            Ok(()) if late_first => {}
            Ok(()) => {
                self.ns_mut(n).media.entry(job.key.clone()).opened = true;
                self.ns_mut(n).msgs_rev += 1;
                self.push_notice(n, "Opened.", false);
            }
            Err(e) => self.push_notice(n, &e, true),
        }
    }

    /// The system's launcher gave up: no app for the file. It may arrive before or after
    /// `open_done`; either way the opened mark is cleared and the notice (it names the saved
    /// file) is shown, and a success that arrives later does not undo it.
    pub fn open_failed_late(&mut self, job: &OpenJob, notice: &str) {
        let n = job.network;
        if let Some(first) = self.opens.get_mut(&job.id) {
            *first = true;
        }
        self.ns_mut(n).media.entry(job.key.clone()).opened = false;
        self.ns_mut(n).msgs_rev += 1;
        self.push_notice(n, notice, true);
    }

    /// A worker finished a picture. A failure is on the picture and in a notice.
    pub fn thumb_ready(&mut self, n: Network, key: MediaKey, result: Result<Picture, String>) {
        match result {
            Ok(pic) => {
                let media = &mut self.ns_mut(n).media;
                for gone in media.thumbs.insert(key.clone(), pic) {
                    // Dropped for room: it is drawn as not loaded, and may be loaded again.
                    media.entry(gone).view = View::Hidden;
                }
                media.entry(key).view = View::Shown;
            }
            Err(e) => {
                let e = clean_line(&e);
                self.ns_mut(n).media.entry(key).view = View::Failed(e.clone());
                self.push_notice(n, &e, true);
            }
        }
        self.ns_mut(n).msgs_rev += 1;
    }

    /// A worker finished a side panel picture. One that cannot be read keeps its type icon, with
    /// no notice: nobody asked for it by name.
    pub fn cell_ready(&mut self, n: Network, key: MediaKey, result: Result<Picture, String>) {
        if let Ok(pic) = result {
            self.ns_mut(n).media.cells.insert(key, pic);
        }
    }

    /// A worker finished a profile photo. One that cannot be read keeps the initials.
    pub fn photo_ready(&mut self, n: Network, person: String, result: Result<Picture, String>) {
        match result {
            Ok(pic) => {
                self.ns_mut(n).media.photos.insert(person, pic);
                self.ns_mut(n).msgs_rev += 1;
            }
            Err(e) => log::error("gui", &format!("a profile photo was not shown: {e}")),
        }
    }

    /// How a copy went: the notice line says so.
    pub fn copy_done(&mut self, n: Network, result: Result<(), String>) {
        match result {
            Ok(()) => self.push_notice(n, "Copied.", false),
            Err(e) => self.push_notice(n, &format!("COPY FAILED - {e}"), true),
        }
    }

    // ---- events from the backends ----

    /// A backend put attachment `index` in the media cache.
    pub(super) fn media_ready(
        &mut self,
        n: Network,
        chat_id: String,
        message_id: String,
        index: u32,
        path: PathBuf,
    ) {
        if self.media_root.as_ref().is_some_and(|r| !inside(r, &path)) {
            // Defence in depth: a path outside the cache is never opened.
            log::error("gui", "a backend gave a media path outside the cache");
            self.media_failed(
                n,
                chat_id,
                message_id,
                index,
                "MEDIA PATH OUTSIDE THE CACHE - restart chatcli".to_string(),
                None,
            );
            return;
        }
        let key = MediaKey {
            chat: chat_id,
            msg: message_id,
            idx: index,
        };
        self.panel_media_ready(n, &key, &path);
        let max_bytes = self.max_file_bytes();
        let item = self.ns_mut(n).media.entry(key.clone());
        let then = match item.fetch {
            Fetch::Downloading(t) => t,
            _ => Then::Nothing,
        };
        item.fetch = Fetch::Ready(path.clone());
        if then == Then::View {
            item.view = View::Decoding;
        }
        match then {
            Then::Open => self.queue_open(n, key, path),
            Then::View => self.decodes.push(DecodeJob {
                network: n,
                what: Decode::Thumb(key),
                path,
                max_bytes,
            }),
            Then::Play => self.audio_fetched(n, &key, path),
            Then::Nothing => {}
        }
    }

    /// A backend could not fetch attachment `index`. A Teams file it cannot download itself
    /// comes with its web address: the browser is offered behind the usual link question.
    pub(super) fn media_failed(
        &mut self,
        n: Network,
        chat_id: String,
        message_id: String,
        index: u32,
        reason: String,
        fallback_url: Option<String>,
    ) {
        let reason = clean_line(&reason);
        let key = MediaKey {
            chat: chat_id,
            msg: message_id,
            idx: index,
        };
        self.audio_fetch_failed(n, &key);
        let item = self.ns_mut(n).media.entry(key);
        if matches!(item.fetch, Fetch::Downloading(Then::View)) {
            item.view = View::Hidden;
        }
        item.fetch = Fetch::Failed {
            reason: reason.clone(),
            fallback: fallback_url.clone(),
        };
        // A web address stands in for the file: the card offers it, so no red notice.
        self.push_notice(n, &reason, fallback_url.is_none());
    }

    /// `Event::Avatar`: the photo's file is read off the window thread.
    pub(super) fn avatar_answer(&mut self, n: Network, person: String, path: Option<PathBuf>) {
        self.ns_mut(n).data.apply_avatar(&person, path.clone());
        let Some(path) = path.filter(|_| self.settings.layout.photos) else {
            return;
        };
        if self.media_root.as_ref().is_some_and(|r| !inside(r, &path)) {
            log::error("gui", "a backend gave a photo path outside the cache");
            return;
        }
        self.decodes.push(DecodeJob {
            network: n,
            what: Decode::Photo(person),
            path,
            max_bytes: chatcli_core::media::AVATAR_MAX_BYTES,
        });
    }

    /// A send is over, confirmed or failed: the clipboard picture it carried goes. Its upload
    /// progress goes with the message (`NetData::apply_confirmed`, `apply_failed`).
    pub(super) fn release_send(&mut self, client_id: &str) {
        if let Some(path) = self.temp_for.remove(client_id) {
            self.trash.push(path);
        }
    }

    // ---- pictures and files in messages ----

    fn attachment(&self, n: Network, msg_id: &str, idx: usize) -> Option<(String, Attachment)> {
        let ns = self.ns(n);
        let chat = ns.open.clone()?;
        let m = ns
            .data
            .messages
            .get(&chat)?
            .iter()
            .find(|m| m.id == msg_id)?;
        Some((chat, m.attachments.get(idx)?.clone()))
    }

    /// The file is bigger than the download cap: the same sentence the cache gives.
    fn download_cap(&self, size: Option<u64>) -> Result<(), String> {
        match size {
            Some(s) if s > self.max_file_bytes() => Err(format!(
                "FILE OVER {} MB - raise Largest file in Settings > Media to download it",
                self.max_file_bytes() / MIB
            )),
            _ => Ok(()),
        }
    }

    /// A click on a picture or a file under a message. A picture that is not loaded loads (and
    /// shows); anything else, a loaded picture too, opens in its app after it is downloaded.
    pub fn file_clicked(&mut self, n: Network, msg_id: &str, idx: usize) -> Out {
        let Some((chat, att)) = self.attachment(n, msg_id, idx) else {
            return Vec::new();
        };
        let key = MediaKey {
            chat,
            msg: msg_id.to_string(),
            idx: u32::try_from(idx).unwrap_or(u32::MAX),
        };
        let item = self.ns(n).media.get(&key).cloned().unwrap_or_default();
        let picture = att.kind.is_picture() && self.inline();
        self.ns_mut(n).msgs_rev += 1;
        // A picture not shown yet loads. One that was tried and cannot be previewed (too large,
        // not a picture the viewer reads) opens in its app instead, as any file does.
        if picture && item.view == View::Hidden && !matches!(item.fetch, Fetch::Downloading(_)) {
            return self.begin_view(n, key, &att, &item.fetch);
        }
        if matches!(item.view, View::Decoding) {
            return Vec::new();
        }
        self.open_media(n, key, &att)
    }

    /// "Open in browser" on a card whose file has a web address: behind the link question.
    pub fn file_browser(&mut self, n: Network, msg_id: &str, idx: usize) {
        let key = self.attachment(n, msg_id, idx).map(|(chat, _)| MediaKey {
            chat,
            msg: msg_id.to_string(),
            idx: u32::try_from(idx).unwrap_or(u32::MAX),
        });
        let url = key
            .and_then(|k| self.ns(n).media.get(&k).cloned())
            .and_then(|i| match i.fetch {
                Fetch::Failed { fallback, .. } => fallback,
                _ => None,
            });
        if let Some(url) = url {
            self.ask_link(&url);
        }
    }

    /// Download the attachment if needed, then open it with its app. Executable types are
    /// refused before anything is fetched.
    pub(super) fn open_media(&mut self, n: Network, key: MediaKey, att: &Attachment) -> Out {
        if is_blocked(att.name.as_deref(), att.mime.as_deref()) {
            self.push_notice(n, "BLOCKED: executable", true);
            return Vec::new();
        }
        match self.ns(n).media.get(&key).map(|i| i.fetch.clone()) {
            // Already in the cache (and still there: the cache evicts): open it.
            Some(Fetch::Ready(p)) if p.is_file() => {
                self.queue_open(n, key, p);
                return Vec::new();
            }
            Some(Fetch::Downloading(_)) => {
                self.push_notice(n, "Already downloading.", false);
                return Vec::new();
            }
            _ => {}
        }
        self.begin_fetch(n, key, att, Then::Open)
    }

    /// Asks the backend for the attachment, to `then` when it arrives. Where the file cannot be
    /// fetched, says why and asks for nothing.
    pub(super) fn begin_fetch(
        &mut self,
        n: Network,
        key: MediaKey,
        att: &Attachment,
        then: Then,
    ) -> Out {
        // A Teams file in someone's OneDrive: without the optional file scope the browser is
        // the only way, so skip the round trip.
        if let Some(url) = att.open_url.clone() {
            if att.fetch_ref.is_empty() || !self.ns(n).data.caps.fetch_files {
                self.push_notice(n, "FILE: open in browser", false);
                self.ask_link(&url);
                return Vec::new();
            }
        }
        if att.fetch_ref.is_empty() {
            self.push_notice(n, "This attachment cannot be downloaded.", true);
            return Vec::new();
        }
        if let Err(e) = self.download_cap(att.size) {
            self.push_notice(n, &e, true);
            return Vec::new();
        }
        let cmd = Command::FetchMedia {
            chat_id: key.chat.clone(),
            message_id: key.msg.clone(),
            index: key.idx,
        };
        let item = self.ns_mut(n).media.entry(key);
        item.fetch = Fetch::Downloading(then);
        item.opened = false;
        vec![(n, cmd)]
    }

    /// Start showing a picture: decode it when it is cached, else fetch it (shown when it
    /// arrives). Shared by a click and the automatic downloads.
    fn begin_view(&mut self, n: Network, key: MediaKey, att: &Attachment, fetch: &Fetch) -> Out {
        if let Err(e) = self.download_cap(att.size) {
            self.ns_mut(n).media.entry(key).view = View::Failed(pics::TOO_LARGE.to_string());
            self.push_notice(n, pics::TOO_LARGE, true);
            log::error("gui", &format!("image not previewed: {e}"));
            return Vec::new();
        }
        if let Fetch::Ready(p) = fetch {
            if p.is_file() {
                let max_bytes = self.max_file_bytes();
                self.ns_mut(n).media.entry(key.clone()).view = View::Decoding;
                self.decodes.push(DecodeJob {
                    network: n,
                    what: Decode::Thumb(key),
                    path: p.clone(),
                    max_bytes,
                });
                return Vec::new();
            }
        }
        if att.fetch_ref.is_empty() {
            let msg = "This picture cannot be downloaded.";
            self.push_notice(n, msg, true);
            return Vec::new();
        }
        let cmd = Command::FetchMedia {
            chat_id: key.chat.clone(),
            message_id: key.msg.clone(),
            index: key.idx,
        };
        let item = self.ns_mut(n).media.entry(key);
        item.fetch = Fetch::Downloading(Then::View);
        item.view = View::Hidden;
        vec![(n, cmd)]
    }

    /// `[whatsapp] download_images`: once the open WhatsApp chat is on screen and counts as
    /// read (opened, or previewed long enough) or a new message lands in it, fetch the
    /// pictures of its newest messages and show them as a click would. Each picture is asked
    /// for once per run; a failure is retried only by a click.
    fn auto_images(&mut self, n: Network) -> Out {
        let ns = self.ns(n);
        if !self.settings.whatsapp.download_images
            || !self.inline()
            || n != Network::WhatsApp
            || !ns.data.caps.fetch_media
            || ns.reader.previewing
            || !self.visible(n)
        {
            return Vec::new();
        }
        let Some(chat) = ns.open.clone() else {
            return Vec::new();
        };
        let wanted: Vec<(MediaKey, Attachment)> = ns
            .data
            .messages
            .get(&chat)
            .into_iter()
            .flat_map(|ms| ms.iter().rev().take(AUTO_IMAGE_MSGS))
            .flat_map(|m| {
                m.attachments
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| a.kind.is_picture())
                    .map(|(i, a)| {
                        let key = MediaKey {
                            chat: chat.clone(),
                            msg: m.id.clone(),
                            idx: i as u32,
                        };
                        (key, a, m.from_me)
                    })
            })
            // Never more pictures than the thumbnail cache holds: a picture pushed out for room
            // would come back as a wanted one and push another out, for as long as the chat is open.
            .take(pics::THUMBS_KEPT)
            // Our own pictures are not fetched back, our own stickers are: they have no file
            // here to show once the pending copy is replaced by the sent one.
            .filter(|(_, a, from_me)| {
                (!from_me || a.kind == MediaKind::Sticker) && !a.fetch_ref.is_empty()
            })
            .map(|(key, a, _)| (key, a.clone()))
            .collect();
        let media = &ns.media;
        let mut running = media
            .items
            .iter()
            .filter(|(k, i)| {
                i.fetch == Fetch::Downloading(Then::View) && media.auto_tried.contains(*k)
            })
            .count();
        let mut out = Vec::new();
        for (key, att) in wanted {
            let idle = self
                .ns(n)
                .media
                .get(&key)
                .is_none_or(|i| i.fetch == Fetch::Idle && i.view == View::Hidden);
            if idle
                && running < AUTO_IMAGE_IN_FLIGHT
                && self.download_cap(att.size).is_ok()
                && self.ns_mut(n).media.auto_tried.insert(key.clone())
            {
                let cmds = self.begin_view(n, key, &att, &Fetch::Idle);
                running += cmds.len();
                out.extend(cmds);
            }
        }
        out
    }

    /// Pictures of the open chat that are in the cache already but not drawn (the window was
    /// restarted, or the picture was pushed out of the thumbnail cache): decoded again, with no
    /// network call.
    fn redraw_cached(&mut self, n: Network) {
        if !self.inline() {
            return;
        }
        let ns = self.ns(n);
        let Some(chat) = ns.open.clone() else {
            return;
        };
        let wanted: Vec<(MediaKey, PathBuf)> = ns
            .data
            .messages
            .get(&chat)
            .into_iter()
            .flat_map(|ms| ms.iter().rev().take(AUTO_IMAGE_MSGS))
            .flat_map(|m| {
                m.attachments
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| a.kind.is_picture())
                    .map(|(i, _)| MediaKey {
                        chat: chat.clone(),
                        msg: m.id.clone(),
                        idx: i as u32,
                    })
            })
            // Same bound as `auto_images`: more than the cache holds would be decoded in a loop.
            .take(pics::THUMBS_KEPT)
            .filter_map(|k| match ns.media.get(&k) {
                Some(i) if i.view == View::Hidden => match &i.fetch {
                    Fetch::Ready(p) if p.is_file() => Some((k, p.clone())),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let max_bytes = self.max_file_bytes();
        for (key, path) in wanted {
            self.ns_mut(n).media.entry(key.clone()).view = View::Decoding;
            self.decodes.push(DecodeJob {
                network: n,
                what: Decode::Thumb(key),
                path,
                max_bytes,
            });
        }
    }

    /// FetchAvatars for the people on screen not asked yet this session: the senders of the
    /// open chat's newest messages, then the top one-to-one WhatsApp chats. Only with
    /// `[layout] photos` on and the network online. Each person is asked for once (a "no photo"
    /// answer stops the asking too).
    fn avatar_requests(&mut self, n: Network) -> Out {
        if !self.settings.layout.photos || !matches!(self.ns(n).data.status, Status::Online { .. })
        {
            return Vec::new();
        }
        let ns = self.ns(n);
        let mut people: Vec<String> = Vec::new();
        let senders = ns
            .open
            .as_ref()
            .and_then(|c| ns.data.messages.get(c))
            .into_iter()
            .flat_map(|ms| ms.iter().rev().take(PHOTO_MSGS))
            .map(|m| m.sender_id.clone());
        let rows = (n == Network::WhatsApp)
            .then(|| {
                ns.data
                    .chats
                    .iter()
                    .filter(|c| c.kind == ChatKind::Direct)
                    .take(PHOTO_CHATS)
                    .map(|c| c.id.clone())
            })
            .into_iter()
            .flatten();
        // The people of the open group while its panel is on screen.
        let panel = (self.panel_open()
            && self.panel_tab(n) == super::panel::Tab::Members
            && ns.open_is_group())
        .then(|| ns.open.as_ref().and_then(|c| ns.data.members.get(c)))
        .flatten()
        .into_iter()
        .flatten()
        .take(super::popups::PHOTO_MEMBERS)
        .map(|m| m.id.clone());
        for p in senders.chain(rows).chain(panel) {
            if !p.is_empty() && !people.contains(&p) {
                people.push(p);
            }
        }
        let asked = self.ns_mut(n).data.ask_avatars(&people);
        if asked.is_empty() {
            Vec::new()
        } else {
            vec![(n, Command::FetchAvatars { people: asked })]
        }
    }

    /// What the window asks of the backends and the driver after anything changed: pictures
    /// that load by themselves, cached ones drawn again, photos for the people on screen. Looks
    /// only when what it depends on changed.
    pub fn media_followups(&mut self) -> Out {
        let mut out = self.panel_followups();
        let n = self.active;
        let ns = self.ns(n);
        let sig = MediaSig {
            network: n,
            chat: ns.open.clone(),
            rev: ns.msgs_rev,
            visible: self.visible(n),
            previewing: ns.reader.previewing,
            online: matches!(ns.data.status, Status::Online { .. }),
        };
        if self.media_sig.as_ref() == Some(&sig) {
            return out;
        }
        self.media_sig = Some(sig);
        out.extend(self.auto_images(n));
        self.redraw_cached(n);
        out.extend(self.avatar_requests(n));
        out
    }

    // ---- choosing files ----

    fn sending(&self, n: Network) -> Sending {
        let caps = self.ns(n).data.caps;
        Sending {
            network: n,
            images: caps.send_image,
            files: caps.send_file,
            files_setting: self.settings.teams.files_write,
        }
    }

    /// Where pasted pictures go instead of the data folder's `tmp`: the demo's own temp folder
    /// (the one its `settings.toml` copy is in, deleted when the demo ends), so a demo never
    /// writes into the real data folder. None for a live run.
    pub fn paste_root(&self) -> Option<PathBuf> {
        if !self.demo {
            return None;
        }
        // No folder for the copy (a test) leaves the demo a folder of its own under the OS's temp.
        let base = self
            .files
            .settings
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| std::env::temp_dir().join("chatcli-demo-paste"));
        Some(base.join("tmp"))
    }

    /// A message of `chat_id` is being edited: its box cannot take a file.
    fn editing(&self, n: Network, chat_id: &str) -> bool {
        matches!(
            self.ns(n).targets.get(chat_id),
            Some(super::message::Target::Edit { .. })
        )
    }

    /// The conversation can take a file now: a chat is on screen and no message is being edited.
    fn drop_ctx(&self) -> DropCtx {
        let n = self.active;
        DropCtx {
            chat_open: self.screen() == "chat" && !self.settings_open,
            editing: self.ns(n).open.as_ref().is_some_and(|c| self.editing(n, c)),
            sending: self.sending(n),
        }
    }

    /// A file is being dragged over the window.
    pub fn hover_file(&mut self, path: PathBuf) {
        self.hovered.push(path);
    }

    /// The drag left the window.
    pub fn hover_end(&mut self) {
        self.hovered.clear();
    }

    /// The overlay shows: something is being dragged over the window.
    pub fn dropping(&self) -> bool {
        !self.hovered.is_empty()
    }

    /// Why a drop cannot land, as the overlay line; empty when it can.
    pub fn drop_text(&self) -> String {
        let kinds: Vec<Hover> = self.hovered.iter().map(|p| attach::hover_kind(p)).collect();
        attach::drop_block(&self.drop_ctx(), &kinds).unwrap_or_default()
    }

    /// A file was dropped on the window (one call per file). It becomes a card in the open
    /// chat's message box, or a notice says why not.
    pub fn drop_file(&mut self, path: PathBuf) {
        self.hovered.clear();
        self.attach_paths(vec![path]);
    }

    /// Files chosen for the open chat's next message (the + button, Ctrl+O, a drop). What the
    /// overlay refuses as a whole (no chat, an edit, a network that sends nothing) stays refused
    /// here too. A file the network would take only as a picture still lands as a card that says
    /// so, so one drop of several files never loses the good ones. The files are looked at on a
    /// worker and become cards in `cards_ready`.
    pub fn attach_paths(&mut self, mut paths: Vec<PathBuf>) {
        let n = self.active;
        if let Some(why) = attach::drop_block(&self.drop_ctx(), &[]) {
            self.push_notice(n, &why, true);
            return;
        }
        let Some(chat_id) = self.ns(n).open.clone() else {
            self.push_notice(n, "NO CHAT OPEN - open a chat first", true);
            return;
        };
        // One more than fits, so `cards_ready` still says the box is full.
        paths.truncate(CARDS_MAX + 1);
        self.inspects.push(InspectJob {
            network: n,
            chat_id,
            paths,
        });
        self.focus_epoch += 1;
    }

    /// A path typed or pasted into the "Path to file" box (where there is no file dialog). A
    /// path copied from a file manager often carries quotes; blank text adds nothing.
    pub fn attach_typed_path(&mut self, text: &str) {
        let text = text.trim();
        let text = text
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .or_else(|| text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
            .unwrap_or(text)
            .trim();
        if !text.is_empty() {
            self.attach_paths(vec![PathBuf::from(text)]);
        }
    }

    /// The worker looked at the chosen files. Each becomes a card, unless it is there already or
    /// the message box is full; one that cannot go says why on its card.
    pub fn cards_ready(&mut self, job: InspectJob, cards: Vec<Card>) {
        let n = job.network;
        for card in cards {
            let list = self.ns(n).cards.get(&job.chat_id);
            if list.is_some_and(|c| c.iter().any(|x| x.path == card.path)) {
                continue;
            }
            if list.map_or(0, Vec::len) >= CARDS_MAX {
                self.push_notice(
                    n,
                    &format!("TOO MANY FILES - at most {CARDS_MAX} in one message"),
                    true,
                );
                break;
            }
            self.ns_mut(n)
                .cards
                .entry(job.chat_id.clone())
                .or_default()
                .push(card);
        }
        self.focus_epoch += 1;
    }

    /// The Ctrl+V worker found a picture on the clipboard, or not: the picture becomes a card
    /// in the chat the paste was made in.
    pub fn clipboard_done(
        &mut self,
        n: Network,
        chat_id: &str,
        result: Result<Option<PathBuf>, String>,
    ) {
        let path = match result {
            Ok(Some(p)) => p,
            // Text, or nothing: the box has pasted it itself.
            Ok(None) => return,
            Err(e) => {
                self.push_notice(n, &e, true);
                return;
            }
        };
        let sending = self.sending(n);
        // The picture was saved by the worker in the data folder, so looking at it here is a
        // local read. Like a drop, it cannot land while a message is being edited.
        let card = attach::card(path.clone(), true);
        let is_open = self.ns(n).open.as_deref() == Some(chat_id);
        let editing = DropCtx {
            chat_open: true,
            editing: self.editing(n, chat_id),
            sending,
        };
        let error = attach::drop_block(&editing, &[]).or_else(|| card.error(&sending));
        if error.is_some()
            || !is_open
            || self.ns(n).cards.get(chat_id).map_or(0, Vec::len) >= CARDS_MAX
        {
            if let Some(e) = &error {
                self.push_notice(n, e, true);
            }
            self.trash.push(path);
            return;
        }
        self.ns_mut(n)
            .cards
            .entry(chat_id.to_string())
            .or_default()
            .push(card);
        self.focus_epoch += 1;
    }

    /// The x on a card.
    pub fn remove_card(&mut self, idx: usize) {
        let n = self.active;
        let Some(chat) = self.ns(n).open.clone() else {
            return;
        };
        let Some(list) = self.ns_mut(n).cards.get_mut(&chat) else {
            return;
        };
        if idx < list.len() {
            let card = list.remove(idx);
            if list.is_empty() {
                self.ns_mut(n).cards.remove(&chat);
            }
            if card.temp {
                self.trash.push(card.path);
            }
        }
        self.focus_epoch += 1;
    }

    /// The cards of the open chat, as the message box shows them.
    pub fn cards_view(&self) -> Vec<CardItem> {
        let ns = self.ns(self.active);
        let sending = self.sending(self.active);
        ns.open
            .as_ref()
            .and_then(|c| ns.cards.get(c))
            .into_iter()
            .flatten()
            .map(|c| {
                let error = c.error(&sending);
                CardItem {
                    name: c.name.clone(),
                    size: if error.is_some() {
                        String::new()
                    } else {
                        markup::human_size(c.size)
                    },
                    error: error.unwrap_or_default(),
                }
            })
            .collect()
    }

    // ---- sending ----

    /// Enter with files in the box: check the caption and the cards, ask first for what needs
    /// asking, then send.
    pub(super) fn send_cards(&mut self, n: Network, chat_id: String, caption: String) -> Out {
        if !caption.is_empty() && !limits::text_fits(n, &caption) {
            self.push_notice(n, &too_long(n), true);
            return Vec::new();
        }
        let cards = self.ns(n).cards.get(&chat_id).cloned().unwrap_or_default();
        // Judged by the settings of this moment, not those of the day the file was chosen.
        let sending = self.sending(n);
        if cards.iter().any(|c| c.error(&sending).is_some()) {
            self.push_notice(n, "CANNOT SEND - remove the file marked in red first", true);
            return Vec::new();
        }
        // A file that has gone since it was chosen is not looked for here, on the window's
        // thread: the backend finds out and the message says NOT SENT - FILE NOT FOUND.
        let names: Vec<String> = cards
            .iter()
            .filter(|c| is_blocked(Some(&c.name), None))
            .map(|c| c.name.clone())
            .collect();
        // Teams puts a file in the sender's OneDrive and links it: people in the chat may have
        // no access to it. Say so before it is uploaded.
        let onedrive = n == Network::Teams && cards.iter().any(|c| c.kind != MediaKind::Image);
        if !names.is_empty() || onedrive {
            let first = cards
                .iter()
                .find(|c| c.kind != MediaKind::Image || is_blocked(Some(&c.name), None))
                .map(|c| c.name.clone())
                .unwrap_or_default();
            self.prompt = Some(Prompt::SendFiles {
                network: n,
                chat_id,
                first,
                count: cards.len(),
                executables: names.len(),
                onedrive,
                caption,
            });
            return Vec::new();
        }
        self.deliver_cards(n, &chat_id, &caption)
    }

    /// Sends every card of `chat_id`: one pending message with a file and one
    /// `Command::SendMedia` each, in order. The draft is the first file's caption. The backend
    /// reads the files; the window never does.
    pub(super) fn deliver_cards(&mut self, n: Network, chat_id: &str, caption: &str) -> Out {
        let cards = self.ns_mut(n).cards.remove(chat_id).unwrap_or_default();
        if cards.is_empty() {
            return Vec::new();
        }
        let reply_kept = matches!(
            self.ns(n).targets.get(chat_id),
            Some(super::message::Target::Reply(_))
        );
        let mut out: Out = Vec::new();
        for (i, card) in cards.into_iter().enumerate() {
            self.next_client += 1;
            let client_id = format!("local-{}-{}", self.now_ms, self.next_client);
            let caption = if i == 0 { caption } else { "" };
            let msg = ChatMessage {
                network: n,
                chat_id: chat_id.to_string(),
                id: client_id.clone(),
                // One millisecond apart, so the files stay in the order they were chosen.
                ts: self.now_ms + i as i64,
                sender: "You".to_string(),
                from_me: true,
                text: attach::marker_text(card.kind, &card.name, caption),
                state: MessageState::Pending,
                attachments: vec![Attachment {
                    kind: card.kind,
                    name: Some(card.name.clone()),
                    mime: None,
                    size: Some(card.size),
                    fetch_ref: Default::default(),
                    open_url: None,
                }],
                ..ChatMessage::blank(n)
            };
            let ns = self.ns_mut(n);
            chatcli_client::history::upsert_message(
                ns.data.messages.entry(chat_id.to_string()).or_default(),
                msg,
            );
            if card.temp {
                self.temp_for.insert(client_id.clone(), card.path.clone());
            }
            out.push((
                n,
                Command::SendMedia {
                    chat_id: chat_id.to_string(),
                    client_id,
                    path: card.path,
                    kind: card.kind,
                    caption: caption.to_string(),
                },
            ));
        }
        let ns = self.ns_mut(n);
        ns.drafts.remove(chat_id);
        ns.msgs_rev += 1;
        if ns.composing.remove(chat_id) {
            out.push((
                n,
                Command::Typing {
                    chat_id: chat_id.to_string(),
                    active: false,
                },
            ));
        }
        if reply_kept {
            self.push_notice(
                n,
                "A file cannot quote a reply: the reply stays for your next text.",
                false,
            );
        }
        self.draft_epoch += 1;
        self.pin_epoch += 1;
        out
    }

    /// The question before a send (an executable, a Teams upload) as the dialog shows it.
    pub(super) fn send_question(
        first: &str,
        count: usize,
        executables: usize,
        onedrive: bool,
    ) -> (String, String, &'static str) {
        let name = short(first);
        let one = count == 1;
        let title = match (executables > 0, onedrive) {
            (true, true) if one => format!("Upload EXECUTABLE {name} to your OneDrive?"),
            (true, true) => format!("Upload {count} files, with EXECUTABLES, to your OneDrive?"),
            (true, false) if executables == 1 => format!("Send EXECUTABLE {name}?"),
            (true, false) => format!("Send {executables} EXECUTABLES?"),
            (false, _) if one => format!("Upload {name} to your OneDrive?"),
            (false, _) => format!("Upload {count} files to your OneDrive?"),
        };
        let body = if onedrive {
            "The chat may not have access.".to_string()
        } else {
            String::new()
        };
        (title, body, if onedrive { "Upload" } else { "Send" })
    }

    // ---- copying ----

    /// Queues `text` for the clipboard.
    pub(super) fn queue_copy(&mut self, n: Network, text: String) {
        if text.is_empty() {
            self.push_notice(n, "Nothing to copy in this message.", false);
        } else {
            self.copy = Some((n, text));
        }
    }
}

#[cfg(test)]
mod tests {
    use chatcli_core::model::{Capabilities, ChatSummary, Event, FetchRef};
    use chatcli_core::runtime::NoNotifier;
    use chatcli_core::settings::Settings;
    use std::sync::Arc;

    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const WA: Network = Network::WhatsApp;
    const ROOT: &str = "C:/cache";

    fn app_with(settings: Settings) -> GuiApp {
        let mut a = GuiApp::new(Arc::new(settings), None, Arc::new(NoNotifier), T0);
        a.set_active(WA);
        a.handle_event(Event::Status(
            WA,
            Status::Online {
                live: true,
                detail: None,
            },
        ));
        a.handle_event(Event::Capabilities {
            network: WA,
            caps: Capabilities::all(),
        });
        a.handle_event(Event::Chats(
            WA,
            vec![ChatSummary {
                id: "a".into(),
                title: "Chat a".into(),
                ..ChatSummary::blank(WA)
            }],
        ));
        a.set_focus(true);
        a.open_chat(WA, "a");
        a.media_root = Some(PathBuf::from(ROOT));
        a
    }

    fn app() -> GuiApp {
        app_with(Settings::default())
    }

    fn att(kind: MediaKind, name: &str, size: u64, fetch: &str) -> Attachment {
        Attachment {
            kind,
            name: Some(name.into()),
            mime: None,
            size: Some(size),
            fetch_ref: FetchRef::new(fetch),
            open_url: None,
        }
    }

    fn msg(id: &str, from_me: bool, attachments: Vec<Attachment>) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            chat_id: "a".into(),
            sender: "Alex".into(),
            sender_id: "alex@s.whatsapp.net".into(),
            from_me,
            ts: T0,
            text: "[image]".into(),
            attachments,
            ..ChatMessage::blank(WA)
        }
    }

    fn hold(a: &mut GuiApp, msgs: Vec<ChatMessage>) {
        a.handle_event(Event::Messages {
            network: WA,
            chat_id: "a".into(),
            messages: msgs,
        });
    }

    fn key(msg: &str) -> MediaKey {
        MediaKey {
            chat: "a".into(),
            msg: msg.into(),
            idx: 0,
        }
    }

    /// Runs the worker's part in line: the chosen files are looked at and the cards handed back.
    fn settle(a: &mut GuiApp) {
        for job in a.take_inspects() {
            let cards = attach::cards_for(&job.paths);
            a.cards_ready(job, cards);
        }
    }

    fn attach(a: &mut GuiApp, paths: Vec<PathBuf>) {
        a.attach_paths(paths);
        settle(a);
    }

    fn dropped(a: &mut GuiApp, path: PathBuf) {
        a.drop_file(path);
        settle(a);
    }

    fn fetches(out: &Out) -> Vec<String> {
        out.iter()
            .filter_map(|(_, c)| match c {
                Command::FetchMedia { message_id, .. } => Some(message_id.clone()),
                _ => None,
            })
            .collect()
    }

    fn pic() -> Picture {
        Picture {
            w: 4,
            h: 3,
            px: slint::SharedPixelBuffer::new(4, 3),
        }
    }

    // ---- automatic downloads ----

    #[test]
    fn pictures_of_the_newest_messages_from_others_load_by_themselves_three_at_a_time() {
        let mut a = app();
        let imgs: Vec<ChatMessage> = (0..5)
            .map(|i| {
                msg(
                    &format!("p{i}"),
                    false,
                    vec![att(MediaKind::Image, "x.jpg", 1000, &format!("r{i}"))],
                )
            })
            .collect();
        hold(&mut a, imgs);
        let out = a.media_followups();
        assert_eq!(fetches(&out).len(), 3, "three in flight, the rest wait");
        // One arrives; the next waiting one is asked for when the window looks again.
        let first = fetches(&out)[0].clone();
        a.handle_event(Event::MediaReady {
            network: WA,
            chat_id: "a".into(),
            message_id: first.clone(),
            index: 0,
            path: PathBuf::from(ROOT).join("whatsapp/x.jpg"),
        });
        let out = a.media_followups();
        assert_eq!(fetches(&out).len(), 1);
        assert!(!fetches(&out).contains(&first), "never asked twice");
        assert_eq!(a.take_decodes().len(), 1, "the arrived one is decoded");
    }

    #[test]
    fn a_sticker_loads_like_a_picture_and_waits_for_a_click_when_downloads_are_off() {
        let sticker =
            |id: &str, from_me| msg(id, from_me, vec![att(MediaKind::Sticker, "", 9_000, "r")]);
        // Someone else's, and your own after it was sent (its pending copy is replaced).
        let mut a = app();
        hold(&mut a, vec![sticker("s1", false), sticker("s2", true)]);
        let got = fetches(&a.media_followups());
        assert_eq!(got.len(), 2, "{got:?}");
        // With "Download images" off nothing is fetched by itself ...
        let mut s = Settings::default();
        s.whatsapp.download_images = false;
        let mut a = app_with(s);
        hold(&mut a, vec![sticker("s1", false)]);
        assert!(fetches(&a.media_followups()).is_empty());
        assert!(a.take_decodes().is_empty());
        // ... and a click loads it, as it loads a photo.
        let out = a.file_clicked(WA, "s1", 0);
        assert_eq!(fetches(&out), ["s1"]);
        // A pending sticker has nothing to fetch.
        let mut a = app();
        hold(
            &mut a,
            vec![msg(
                "p",
                true,
                vec![att(MediaKind::Sticker, "L", 9_000, "")],
            )],
        );
        assert!(fetches(&a.media_followups()).is_empty());
    }

    #[test]
    fn nothing_loads_by_itself_where_the_terminals_rules_say_no() {
        let one = |from_me, kind| vec![msg("p", from_me, vec![att(kind, "x.jpg", 1000, "r")])];
        // Your own picture, a document, and a picture with nothing to fetch.
        let mut a = app();
        hold(&mut a, one(true, MediaKind::Image));
        assert!(fetches(&a.media_followups()).is_empty(), "your own");
        let mut a = app();
        hold(&mut a, one(false, MediaKind::Document));
        assert!(fetches(&a.media_followups()).is_empty(), "a document");
        let mut a = app();
        hold(
            &mut a,
            vec![msg(
                "p",
                false,
                vec![att(MediaKind::Image, "x.jpg", 1000, "")],
            )],
        );
        assert!(fetches(&a.media_followups()).is_empty(), "no fetch recipe");
        // A picture over the download limit.
        let mut a = app();
        hold(
            &mut a,
            vec![msg(
                "p",
                false,
                vec![att(MediaKind::Image, "x.jpg", 26 * MIB, "r")],
            )],
        );
        assert!(fetches(&a.media_followups()).is_empty(), "over 25 MB");
        // Switches: the WhatsApp setting, and inline pictures.
        let mut s = Settings::default();
        s.whatsapp.download_images = false;
        let mut a = app_with(s);
        hold(&mut a, one(false, MediaKind::Image));
        assert!(fetches(&a.media_followups()).is_empty(), "switch off");
        let mut s = Settings::default();
        s.media.inline_images = false;
        let mut a = app_with(s);
        hold(&mut a, one(false, MediaKind::Image));
        assert!(
            fetches(&a.media_followups()).is_empty(),
            "no inline pictures"
        );
        // Not seen: an unfocused window downloads nothing.
        let mut a = app();
        a.set_focus(false);
        hold(&mut a, one(false, MediaKind::Image));
        assert!(
            fetches(&a.media_followups()).is_empty(),
            "nobody is looking"
        );
        a.set_focus(true);
        assert_eq!(fetches(&a.media_followups()).len(), 1, "now they are");
    }

    #[test]
    fn only_the_newest_twenty_messages_are_considered() {
        let mut a = app();
        let mut list: Vec<ChatMessage> = (0..21)
            .map(|i| {
                let mut m = msg(
                    &format!("m{i:02}"),
                    false,
                    vec![att(MediaKind::Image, "x.jpg", 1000, &format!("r{i}"))],
                );
                m.ts = T0 + i;
                m
            })
            .collect();
        list.sort_by_key(|m| m.ts);
        hold(&mut a, list);
        let mut asked = fetches(&a.media_followups());
        for _ in 0..30 {
            for id in asked.clone() {
                a.handle_event(Event::MediaFailed {
                    network: WA,
                    chat_id: "a".into(),
                    message_id: id,
                    index: 0,
                    reason: "x".into(),
                    fallback_url: None,
                });
            }
            asked.extend(fetches(&a.media_followups()));
        }
        assert!(!asked.contains(&"m00".to_string()), "the oldest is past 20");
        assert_eq!(asked.len(), 20);
    }

    #[test]
    fn the_terminal_only_loads_whatsapp_pictures_by_itself_and_so_does_the_window() {
        let mut a = app();
        a.handle_event(Event::Status(
            Network::Teams,
            Status::Online {
                live: true,
                detail: None,
            },
        ));
        a.handle_event(Event::Capabilities {
            network: Network::Teams,
            caps: Capabilities::all(),
        });
        a.handle_event(Event::Chats(
            Network::Teams,
            vec![ChatSummary {
                id: "t".into(),
                ..ChatSummary::blank(Network::Teams)
            }],
        ));
        a.set_active(Network::Teams);
        a.open_chat(Network::Teams, "t");
        a.handle_event(Event::Messages {
            network: Network::Teams,
            chat_id: "t".into(),
            messages: vec![ChatMessage {
                id: "p".into(),
                chat_id: "t".into(),
                attachments: vec![att(MediaKind::Image, "x.jpg", 1000, "r")],
                ..ChatMessage::blank(Network::Teams)
            }],
        });
        assert!(fetches(&a.media_followups()).is_empty());
    }

    #[test]
    fn more_pictures_than_the_cache_holds_settle_instead_of_decoding_for_ever() {
        let dir = std::env::temp_dir().join(format!("chatcli-gui-many-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("x.png");
        std::fs::write(&file, b"x").unwrap();
        let mut a = app();
        // 20 messages with 3 pictures each: 60, over the 48 the cache keeps.
        let msgs: Vec<ChatMessage> = (0..20)
            .map(|i| {
                msg(
                    &format!("m{i:02}"),
                    false,
                    vec![att(MediaKind::Image, "x.png", 10, "r"); 3],
                )
            })
            .collect();
        hold(&mut a, msgs);
        for i in 0..20 {
            for idx in 0..3 {
                let k = MediaKey {
                    chat: "a".into(),
                    msg: format!("m{i:02}"),
                    idx,
                };
                let item = a.ns_mut(WA).media.entry(k.clone());
                item.fetch = Fetch::Ready(file.clone());
                a.ns_mut(WA).media.auto_tried.insert(k);
            }
        }
        let mut decoded = 0;
        let mut quiet_at = None;
        for round in 0..8 {
            a.media_followups();
            let jobs = a.take_decodes();
            if jobs.is_empty() {
                quiet_at = Some(round);
                break;
            }
            decoded += jobs.len();
            for j in jobs {
                if let Decode::Thumb(k) = j.what {
                    a.thumb_ready(WA, k, Ok(pic()));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            quiet_at.is_some(),
            "still decoding after 8 rounds ({decoded} jobs)"
        );
        assert_eq!(
            decoded,
            pics::THUMBS_KEPT,
            "each newest picture once, no more"
        );
    }

    // ---- clicks ----

    #[test]
    fn a_click_on_an_unloaded_picture_loads_it_and_a_click_on_a_loaded_one_opens_it() {
        let mut a = app();
        hold(
            &mut a,
            vec![msg(
                "p",
                false,
                vec![att(MediaKind::Image, "x.jpg", 1000, "r")],
            )],
        );
        // Not by itself (this one is clicked before the follow-up ran).
        let out = a.file_clicked(WA, "p", 0);
        assert_eq!(fetches(&out), ["p"]);
        assert_eq!(
            a.ns(WA).media.get(&key("p")).map(|i| i.fetch.clone()),
            Some(Fetch::Downloading(Then::View))
        );
        let path = PathBuf::from(ROOT).join("x.jpg");
        a.handle_event(Event::MediaReady {
            network: WA,
            chat_id: "a".into(),
            message_id: "p".into(),
            index: 0,
            path: path.clone(),
        });
        let jobs = a.take_decodes();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].what, Decode::Thumb(key("p")));
        assert_eq!(jobs[0].max_bytes, 25 * MIB);
        a.thumb_ready(WA, key("p"), Ok(pic()));
        assert_eq!(
            a.ns(WA).media.get(&key("p")).map(|i| i.view.clone()),
            Some(View::Shown)
        );
        // The file must really be there to be opened: it is not, so it downloads again.
        let out = a.file_clicked(WA, "p", 0);
        assert_eq!(fetches(&out), ["p"]);
        assert!(a.take_open_files().is_empty());
    }

    #[test]
    fn a_picture_that_cannot_be_previewed_opens_in_its_app_when_clicked() {
        let dir = std::env::temp_dir().join(format!("chatcli-gui-bigpic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("huge.png");
        std::fs::write(&file, b"x").unwrap();
        let mut a = app();
        a.media_root = Some(dir.clone());
        hold(
            &mut a,
            vec![msg(
                "p",
                false,
                vec![att(MediaKind::Image, "huge.png", 1, "r")],
            )],
        );
        a.file_clicked(WA, "p", 0);
        a.handle_event(Event::MediaReady {
            network: WA,
            chat_id: "a".into(),
            message_id: "p".into(),
            index: 0,
            path: file.clone(),
        });
        a.take_decodes();
        a.thumb_ready(WA, key("p"), Err("IMAGE TOO LARGE".into()));
        // The preview failed: a click opens the file, it does not try the preview again.
        let out = a.file_clicked(WA, "p", 0);
        assert!(out.is_empty());
        assert!(a.take_decodes().is_empty());
        let jobs = a.take_open_files();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].path, file);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_late_failure_that_arrives_before_the_open_result_still_wins() {
        let dir = std::env::temp_dir().join(format!("chatcli-gui-late-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.txt");
        std::fs::write(&file, b"hi").unwrap();
        let mut a = app();
        a.media_root = Some(dir.clone());
        hold(
            &mut a,
            vec![msg(
                "d",
                false,
                vec![att(MediaKind::Document, "notes.txt", 2, "r1")],
            )],
        );
        a.file_clicked(WA, "d", 0);
        a.handle_event(Event::MediaReady {
            network: WA,
            chat_id: "a".into(),
            message_id: "d".into(),
            index: 0,
            path: file.clone(),
        });
        let jobs = a.take_open_files();
        assert_eq!(jobs.len(), 1);
        a.open_failed_late(&jobs[0], "NO APP FOR THIS FILE - saved at x");
        a.open_done(&jobs[0], Ok(()));
        assert_eq!(a.ns(WA).media.get(&key("d")).map(|i| i.opened), Some(false));
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text == "NO APP FOR THIS FILE - saved at x"));
        // A later open of the same file is not held back by the old failure.
        a.file_clicked(WA, "d", 0);
        let again = a.take_open_files();
        assert_eq!(again.len(), 1);
        assert_ne!(again[0].id, jobs[0].id);
        a.open_done(&again[0], Ok(()));
        assert_eq!(a.ns(WA).media.get(&key("d")).map(|i| i.opened), Some(true));
        assert!(a
            .notice()
            .is_some_and(|n| !n.is_error && n.text == "Opened."));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_ready_file_that_is_there_opens_and_an_executable_never_does() {
        let dir = std::env::temp_dir().join(format!("chatcli-gui-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.txt");
        std::fs::write(&file, b"hi").unwrap();
        let mut a = app();
        a.media_root = Some(dir.clone());
        hold(
            &mut a,
            vec![
                msg(
                    "d",
                    false,
                    vec![att(MediaKind::Document, "notes.txt", 2, "r1")],
                ),
                msg(
                    "e",
                    false,
                    vec![att(MediaKind::Document, "setup.exe", 2, "r2")],
                ),
            ],
        );
        let out = a.file_clicked(WA, "d", 0);
        assert_eq!(fetches(&out), ["d"], "downloaded first");
        a.handle_event(Event::MediaReady {
            network: WA,
            chat_id: "a".into(),
            message_id: "d".into(),
            index: 0,
            path: file.clone(),
        });
        let jobs = a.take_open_files();
        assert_eq!(jobs.len(), 1);
        a.open_done(&jobs[0], Ok(()));
        assert_eq!(a.ns(WA).media.get(&key("d")).map(|i| i.opened), Some(true));
        a.open_failed_late(&jobs[0], "NO APP FOR THIS FILE - saved at x");
        assert_eq!(a.ns(WA).media.get(&key("d")).map(|i| i.opened), Some(false));
        a.open_done(&jobs[0], Ok(()));
        // Once it is in the cache, a click opens it with no new download.
        let out = a.file_clicked(WA, "d", 0);
        assert!(out.is_empty());
        assert_eq!(a.take_open_files().len(), 1);
        // The executable is refused before anything is fetched.
        let out = a.file_clicked(WA, "e", 0);
        assert!(out.is_empty() && a.take_open_files().is_empty());
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text == "BLOCKED: executable"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_click_while_downloading_does_not_start_a_second_download() {
        let mut a = app();
        hold(
            &mut a,
            vec![msg(
                "d",
                false,
                vec![att(MediaKind::Document, "a.pdf", 10, "r")],
            )],
        );
        assert_eq!(fetches(&a.file_clicked(WA, "d", 0)).len(), 1);
        assert!(a.file_clicked(WA, "d", 0).is_empty());
        assert!(a.notice().is_some_and(|n| n.text == "Already downloading."));
    }

    #[test]
    fn a_file_over_the_download_limit_says_so_and_asks_for_nothing() {
        let mut a = app();
        hold(
            &mut a,
            vec![msg(
                "d",
                false,
                vec![att(MediaKind::Document, "big.zip", 30 * MIB, "r")],
            )],
        );
        assert!(a.file_clicked(WA, "d", 0).is_empty());
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text.starts_with("FILE OVER 25 MB")));
    }

    #[test]
    fn a_failed_download_says_why_and_a_click_tries_again() {
        let mut a = app();
        hold(
            &mut a,
            vec![msg(
                "p",
                false,
                vec![att(MediaKind::Image, "x.jpg", 1000, "r")],
            )],
        );
        a.file_clicked(WA, "p", 0);
        a.handle_event(Event::MediaFailed {
            network: WA,
            chat_id: "a".into(),
            message_id: "p".into(),
            index: 0,
            reason: "MEDIA EXPIRED".into(),
            fallback_url: None,
        });
        assert!(matches!(
            a.ns(WA).media.get(&key("p")).map(|i| i.fetch.clone()),
            Some(Fetch::Failed { ref reason, fallback: None }) if reason == "MEDIA EXPIRED"
        ));
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text == "MEDIA EXPIRED"));
        assert_eq!(fetches(&a.file_clicked(WA, "p", 0)).len(), 1, "tried again");
    }

    #[test]
    fn a_failure_with_a_web_address_offers_the_browser_behind_the_link_question() {
        let mut a = app();
        hold(
            &mut a,
            vec![msg(
                "d",
                false,
                vec![att(MediaKind::Document, "r.docx", 10, "r")],
            )],
        );
        a.file_clicked(WA, "d", 0);
        a.handle_event(Event::MediaFailed {
            network: WA,
            chat_id: "a".into(),
            message_id: "d".into(),
            index: 0,
            reason: "FILE: open in browser".into(),
            fallback_url: Some("https://files.example.invalid/r.docx".into()),
        });
        assert!(a.notice().is_some_and(|n| !n.is_error), "not a red failure");
        a.file_browser(WA, "d", 0);
        let q = a.prompt_view().expect("the link question");
        assert_eq!(q.title, "Open files.example.invalid?");
    }

    #[test]
    fn a_teams_file_with_only_a_web_address_goes_straight_to_the_link_question() {
        let mut a = app();
        let mut m = msg("d", false, vec![att(MediaKind::Document, "r.docx", 10, "")]);
        m.attachments[0].open_url = Some("https://files.example.invalid/r.docx".into());
        hold(&mut a, vec![m]);
        assert!(a.file_clicked(WA, "d", 0).is_empty());
        assert!(a
            .prompt_view()
            .is_some_and(|q| q.title.starts_with("Open files.")));
    }

    #[test]
    fn a_path_outside_the_cache_is_refused_and_never_opened_or_decoded() {
        let mut a = app();
        hold(
            &mut a,
            vec![msg(
                "d",
                false,
                vec![att(MediaKind::Document, "a.pdf", 10, "r")],
            )],
        );
        a.file_clicked(WA, "d", 0);
        a.handle_event(Event::MediaReady {
            network: WA,
            chat_id: "a".into(),
            message_id: "d".into(),
            index: 0,
            path: PathBuf::from("C:/elsewhere/a.pdf"),
        });
        assert!(a.take_open_files().is_empty() && a.take_decodes().is_empty());
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text.starts_with("MEDIA PATH OUTSIDE")));
        a.handle_event(Event::MediaReady {
            network: WA,
            chat_id: "a".into(),
            message_id: "d".into(),
            index: 0,
            path: PathBuf::from(ROOT).join("..").join("x.pdf"),
        });
        assert!(
            a.take_open_files().is_empty(),
            "a climb out with .. is outside too"
        );
    }

    #[test]
    fn a_picture_the_cache_pushed_out_is_drawn_again_without_a_download() {
        let dir = std::env::temp_dir().join(format!("chatcli-gui-redraw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("x.png");
        std::fs::write(&file, b"x").unwrap();
        let mut a = app();
        a.media_root = Some(dir.clone());
        hold(
            &mut a,
            vec![msg(
                "p",
                false,
                vec![att(MediaKind::Image, "x.png", 1, "r")],
            )],
        );
        a.file_clicked(WA, "p", 0);
        a.handle_event(Event::MediaReady {
            network: WA,
            chat_id: "a".into(),
            message_id: "p".into(),
            index: 0,
            path: file,
        });
        a.take_decodes();
        a.thumb_ready(WA, key("p"), Ok(pic()));
        // Pretend the cache pushed it out.
        a.ns_mut(WA).media.entry(key("p")).view = View::Hidden;
        let out = a.media_followups();
        assert!(fetches(&out).is_empty(), "no network call");
        assert_eq!(a.take_decodes().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_decode_that_fails_shows_on_the_picture_and_in_a_notice() {
        let mut a = app();
        a.thumb_ready(WA, key("p"), Err("IMAGE TOO LARGE".into()));
        assert_eq!(
            a.ns(WA).media.get(&key("p")).map(|i| i.view.clone()),
            Some(View::Failed("IMAGE TOO LARGE".into()))
        );
        assert!(a.notice().is_some_and(|n| n.is_error));
    }

    #[test]
    fn a_download_event_redraws_the_rows() {
        let mut a = app();
        let before = a.ns(WA).msgs_rev;
        a.handle_event(Event::MediaFailed {
            network: WA,
            chat_id: "a".into(),
            message_id: "p".into(),
            index: 0,
            reason: "x".into(),
            fallback_url: None,
        });
        assert!(
            a.ns(WA).msgs_rev > before,
            "a download event redraws the rows"
        );
    }

    // ---- profile photos ----

    #[test]
    fn photos_are_asked_for_once_per_person_for_senders_and_top_chats() {
        let mut a = app();
        let mut other = msg("m1", false, vec![]);
        other.sender_id = "bo@s.whatsapp.net".into();
        hold(
            &mut a,
            vec![msg("m0", false, vec![]), other, msg("m2", false, vec![])],
        );
        let out = a.media_followups();
        let asked: Vec<String> = out
            .iter()
            .filter_map(|(_, c)| match c {
                Command::FetchAvatars { people } => Some(people.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(asked.contains(&"alex@s.whatsapp.net".to_string()));
        assert!(asked.contains(&"bo@s.whatsapp.net".to_string()));
        assert!(asked.contains(&"a".to_string()), "the one-to-one chat row");
        assert_eq!(asked.len(), 3, "each once");
        // A second look asks for nobody.
        a.ns_mut(WA).msgs_rev += 1;
        assert!(a.media_followups().is_empty());
    }

    #[test]
    fn photos_off_asks_for_nothing_and_a_photo_outside_the_cache_is_ignored() {
        let mut s = Settings::default();
        s.layout.photos = false;
        let mut a = app_with(s);
        hold(&mut a, vec![msg("m0", false, vec![])]);
        assert!(a.media_followups().is_empty());
        let mut a = app();
        a.ns_mut(WA).data.avatars.insert("p".into(), None);
        a.handle_event(Event::Avatar {
            network: WA,
            person_id: "p".into(),
            path: Some(PathBuf::from("C:/elsewhere/p.png")),
        });
        assert!(a.take_decodes().is_empty());
        a.ns_mut(WA).data.avatars.insert("q".into(), None);
        a.handle_event(Event::Avatar {
            network: WA,
            person_id: "q".into(),
            path: Some(PathBuf::from(ROOT).join("avatars/q")),
        });
        let jobs = a.take_decodes();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].what, Decode::Photo("q".into()));
        a.photo_ready(WA, "q".into(), Ok(pic()));
        assert!(a.ns(WA).media.photos.get(&"q".to_string()).is_some());
    }

    // ---- cards and sending ----

    fn temp_files(tag: &str, names: &[(&str, usize)]) -> (PathBuf, Vec<PathBuf>) {
        let dir =
            std::env::temp_dir().join(format!("chatcli-gui-cards-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = names
            .iter()
            .map(|(n, len)| {
                let p = dir.join(n);
                std::fs::write(&p, vec![b'x'; *len]).unwrap();
                p
            })
            .collect();
        (dir, paths)
    }

    fn sends(out: &Out) -> Vec<(String, Option<String>, MediaKind)> {
        out.iter()
            .filter_map(|(_, c)| match c {
                Command::SendMedia {
                    client_id,
                    caption,
                    kind,
                    path,
                    ..
                } => Some((
                    format!(
                        "{}|{client_id}",
                        path.file_name().unwrap().to_string_lossy()
                    ),
                    Some(caption.clone()),
                    *kind,
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn dropped_files_become_cards_and_enter_sends_one_command_per_file_with_the_caption_on_the_first(
    ) {
        let (dir, paths) = temp_files("send", &[("a.pdf", 10), ("b.txt", 20)]);
        let mut a = app();
        for p in &paths {
            a.hover_file(p.clone());
            assert!(a.dropping());
            dropped(&mut a, p.clone());
        }
        assert!(!a.dropping());
        let cards = a.cards_view();
        assert_eq!(
            cards.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["a.pdf", "b.txt"]
        );
        assert!(cards.iter().all(|c| c.error.is_empty()));
        a.draft_edited(WA, "see these");
        let out = a.send(WA, "see these");
        let sent = sends(&out);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].1.as_deref(), Some("see these"));
        assert_eq!(sent[1].1.as_deref(), Some(""));
        assert!(sent[0].0.starts_with("a.pdf|local-") && sent[1].0.starts_with("b.txt|local-"));
        assert_ne!(
            sent[0].0.split('|').nth(1),
            sent[1].0.split('|').nth(1),
            "each its own id"
        );
        // Each file is its own pending message, in order, with the marker text.
        let held = &a.ns(WA).data.messages["a"];
        assert_eq!(held.len(), 2);
        assert!(held
            .iter()
            .all(|m| m.state == MessageState::Pending && m.from_me));
        assert_eq!(held[0].text, "[document: a.pdf] see these");
        assert_eq!(held[1].text, "[document: b.txt]");
        assert!(held[0].ts < held[1].ts);
        assert_eq!(held[0].attachments[0].size, Some(10));
        // The box is empty again.
        assert!(a.cards_view().is_empty());
        assert_eq!(a.ns(WA).draft(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_is_sent_as_an_image_with_its_caption() {
        let dir = std::env::temp_dir().join(format!("chatcli-gui-pic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("p.png");
        image::RgbaImage::from_pixel(3, 3, image::Rgba([1, 2, 3, 255]))
            .save_with_format(&p, image::ImageFormat::Png)
            .unwrap();
        let mut a = app();
        attach(&mut a, vec![p]);
        let out = a.send(WA, "look");
        let sent = sends(&out);
        assert_eq!((sent.len(), sent[0].2), (1, MediaKind::Image));
        assert_eq!(a.ns(WA).data.messages["a"][0].text, "[image] look");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_and_a_too_big_file_get_red_cards_and_block_enter() {
        let (dir, paths) = temp_files("block", &[("ok.txt", 10)]);
        let sub = dir.join("folder");
        std::fs::create_dir_all(&sub).unwrap();
        let mut a = app();
        attach(&mut a, vec![paths[0].clone(), sub.clone()]);
        let cards = a.cards_view();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].error, "");
        assert_eq!(cards[1].error, "NOT A FILE - folders cannot be sent");
        // Enter is blocked with one line, the cards and the draft stay.
        a.draft_edited(WA, "caption");
        assert!(a.send(WA, "caption").is_empty());
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text.starts_with("CANNOT SEND")));
        assert_eq!(a.cards_view().len(), 2);
        assert_eq!(a.ns(WA).draft(), "caption");
        assert!(a.ns(WA).data.messages.get("a").is_none_or(Vec::is_empty));
        // Remove the bad card and Enter sends the good one.
        a.remove_card(1);
        assert_eq!(sends(&a.send(WA, "caption")).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_over_the_networks_limit_is_marked_too_big_on_its_card() {
        let (dir, _) = temp_files("big", &[]);
        let p = dir.join("big.bin");
        // A sparse file: the size is what counts.
        let f = std::fs::File::create(&p).unwrap();
        f.set_len(100 * MIB + 1).unwrap();
        let mut a = app();
        attach(&mut a, vec![p]);
        assert_eq!(a.cards_view()[0].error, "TOO BIG - max 100 MB");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_drop_that_cannot_land_says_why_and_makes_no_card() {
        let (dir, paths) = temp_files("refuse", &[("a.pdf", 10)]);
        // Nothing open.
        let mut a = app();
        a.set_active(Network::Teams);
        a.hover_file(paths[0].clone());
        assert_eq!(a.drop_text(), "NO CHAT OPEN - open a chat first");
        dropped(&mut a, paths[0].clone());
        assert!(a.cards_view().is_empty());
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text.starts_with("NO CHAT OPEN")));
        // A network that cannot send files.
        let mut a = app();
        a.handle_event(Event::Capabilities {
            network: WA,
            caps: Capabilities {
                send_file: false,
                send_image: false,
                ..Capabilities::all()
            },
        });
        a.hover_file(paths[0].clone());
        assert_eq!(a.drop_text(), "CANNOT SEND FILES on WhatsApp");
        dropped(&mut a, paths[0].clone());
        assert!(a.cards_view().is_empty());
        // Hovering a file shows the overlay, and the drag leaving hides it.
        let mut a = app();
        a.hover_file(paths[0].clone());
        assert!(a.dropping() && a.drop_text().is_empty());
        a.hover_end();
        assert!(!a.dropping());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn teams_with_file_sending_off_refuses_a_file_drop_but_takes_a_picture() {
        let (dir, paths) = temp_files("teams", &[("a.pdf", 10)]);
        let pic = dir.join("p.png");
        image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]))
            .save_with_format(&pic, image::ImageFormat::Png)
            .unwrap();
        let mut a = app();
        a.handle_event(Event::Status(
            Network::Teams,
            Status::Online {
                live: true,
                detail: None,
            },
        ));
        a.handle_event(Event::Capabilities {
            network: Network::Teams,
            caps: Capabilities {
                send_file: false,
                ..Capabilities::all()
            },
        });
        a.handle_event(Event::Chats(
            Network::Teams,
            vec![ChatSummary {
                id: "t".into(),
                ..ChatSummary::blank(Network::Teams)
            }],
        ));
        a.set_active(Network::Teams);
        a.open_chat(Network::Teams, "t");
        a.hover_file(paths[0].clone());
        assert_eq!(
            a.drop_text(),
            "SENDING FILES OFF - turn on in Settings > Teams"
        );
        a.hover_end();
        a.hover_file(pic.clone());
        assert_eq!(a.drop_text(), "");
        dropped(&mut a, pic);
        assert_eq!(a.cards_view().len(), 1);
        assert_eq!(a.cards_view()[0].error, "");
        // A mixed drop lands: the file card carries the reason.
        a.hover_file(paths[0].clone());
        dropped(&mut a, paths[0].clone());
        assert_eq!(
            a.cards_view()[1].error,
            "SENDING FILES OFF - turn on in Settings > Teams"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn teams_asks_before_uploading_to_onedrive_and_an_executable_asks_on_any_network() {
        let (dir, paths) = temp_files("ask", &[("a.pdf", 10), ("setup.exe", 10)]);
        let mut a = app();
        attach(&mut a, vec![paths[1].clone()]);
        assert!(a.send(WA, "").is_empty());
        let q = a.prompt_view().expect("a question");
        assert_eq!(q.title, "Send EXECUTABLE setup.exe?");
        assert!(q.danger);
        // No: the card and the draft stay.
        a.prompt_no();
        assert_eq!(a.cards_view().len(), 1);
        a.send(WA, "my caption");
        let out = a.prompt_yes();
        assert_eq!(sends(&out).len(), 1);
        assert_eq!(
            sends(&out)[0].1.as_deref(),
            Some("my caption"),
            "the caption waits with the question"
        );
        assert!(a.cards_view().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = paths;
    }

    #[test]
    fn a_reply_waiting_is_kept_when_a_file_goes_out() {
        let (dir, paths) = temp_files("reply", &[("a.pdf", 10)]);
        let mut a = app();
        let mut m = msg("m1", false, vec![]);
        m.state = MessageState::Sent;
        hold(&mut a, vec![m]);
        a.message_action(WA, "m1", super::super::MsgAction::Reply);
        attach(&mut a, vec![paths[0].clone()]);
        let out = a.send(WA, "");
        assert_eq!(sends(&out).len(), 1);
        assert_eq!(
            a.target_bar(WA).0,
            "reply",
            "the reply stays for the next text"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_caption_over_the_limit_is_refused_with_the_cards_kept() {
        let (dir, paths) = temp_files("long", &[("a.pdf", 10)]);
        let mut a = app();
        attach(&mut a, vec![paths[0].clone()]);
        let long = "x".repeat(limits::WHATSAPP_TEXT_MAX_CHARS + 1);
        assert!(a.send(WA, &long).is_empty());
        assert!(a
            .notice()
            .is_some_and(|n| n.text.starts_with("MESSAGE TOO LONG")));
        assert_eq!(a.cards_view().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chosen_files_are_looked_at_on_the_worker_and_not_again_when_sent() {
        let (dir, paths) = temp_files("worker", &[("a.pdf", 10), ("b.pdf", 10)]);
        let mut a = app();
        a.attach_paths(paths.clone());
        // Nothing was read here: the job waits for the worker, and no card exists yet.
        assert!(a.cards_view().is_empty());
        let jobs = a.take_inspects();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].paths, paths);
        let cards = attach::cards_for(&jobs[0].paths);
        a.cards_ready(jobs[0].clone(), cards);
        assert_eq!(a.cards_view().len(), 2);
        // A file that went away since is not looked for on the window thread when Enter is
        // pressed: both go to the backend, which says NOT SENT for the missing one.
        std::fs::remove_file(&paths[0]).unwrap();
        assert_eq!(sends(&a.send(WA, "")).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_card_that_waited_on_a_setting_is_good_once_the_setting_is_on() {
        let (dir, paths) = temp_files("setting", &[("a.pdf", 10)]);
        let mut a = app();
        a.handle_event(Event::Status(
            Network::Teams,
            Status::Online {
                live: true,
                detail: None,
            },
        ));
        a.handle_event(Event::Capabilities {
            network: Network::Teams,
            caps: Capabilities {
                send_file: false,
                ..Capabilities::all()
            },
        });
        a.handle_event(Event::Chats(
            Network::Teams,
            vec![ChatSummary {
                id: "t".into(),
                ..ChatSummary::blank(Network::Teams)
            }],
        ));
        a.set_active(Network::Teams);
        a.open_chat(Network::Teams, "t");
        attach(&mut a, vec![paths[0].clone()]);
        assert!(a.cards_view()[0].error.starts_with("SENDING FILES"));
        assert!(
            a.send(Network::Teams, "").is_empty(),
            "a red card blocks Enter"
        );
        // The setting is turned on: the backend now reports it can send files.
        a.handle_event(Event::Capabilities {
            network: Network::Teams,
            caps: Capabilities::all(),
        });
        assert_eq!(
            a.cards_view()[0].error,
            "",
            "the card is judged by today's rules"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_plus_button_and_a_paste_are_refused_while_a_message_is_edited_like_a_drop() {
        let (dir, paths) = temp_files("editing", &[("a.pdf", 10), ("paste-3.png", 10)]);
        let mut a = app();
        a.ns_mut(WA).targets.insert(
            "a".into(),
            super::super::message::Target::Edit {
                message_id: "m".into(),
                original: "old".into(),
                saved: String::new(),
            },
        );
        a.attach_paths(vec![paths[0].clone()]);
        assert!(a.take_inspects().is_empty(), "no job while editing");
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text.starts_with("EDITING")));
        a.clipboard_done(WA, "a", Ok(Some(paths[1].clone())));
        assert!(a.cards_view().is_empty());
        assert_eq!(
            a.take_trash(),
            vec![paths[1].clone()],
            "the pasted file is freed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_typed_path_loses_its_quotes_and_blank_text_adds_nothing() {
        let mut a = app();
        a.attach_typed_path("   ");
        a.attach_typed_path("\"\"");
        assert!(a.take_inspects().is_empty());
        a.attach_typed_path(" \"/home/me/a b.pdf\" ");
        a.attach_typed_path("'/home/me/c.pdf'");
        a.attach_typed_path("/home/me/d.pdf");
        let jobs = a.take_inspects();
        let paths: Vec<PathBuf> = jobs.into_iter().flat_map(|j| j.paths).collect();
        assert_eq!(
            paths,
            [
                PathBuf::from("/home/me/a b.pdf"),
                PathBuf::from("/home/me/c.pdf"),
                PathBuf::from("/home/me/d.pdf")
            ]
        );
    }

    #[test]
    fn the_demo_pastes_into_its_own_folder_and_a_live_run_into_the_data_folder() {
        let mut a = app();
        assert_eq!(a.paste_root(), None);
        a.demo = true;
        a.files.settings = Some(PathBuf::from("T:/chatcli-demo-9/settings.toml"));
        assert_eq!(
            a.paste_root(),
            Some(PathBuf::from("T:/chatcli-demo-9").join("tmp"))
        );
    }

    #[test]
    fn the_same_file_twice_is_one_card_and_at_most_ten_go_in_one_message() {
        let (dir, paths) = temp_files("many", &[("a.pdf", 10)]);
        let mut a = app();
        attach(&mut a, vec![paths[0].clone(), paths[0].clone()]);
        assert_eq!(a.cards_view().len(), 1);
        let many: Vec<PathBuf> = (0..12).map(|i| dir.join(format!("f{i}.txt"))).collect();
        for p in &many {
            std::fs::write(p, b"x").unwrap();
        }
        attach(&mut a, many);
        assert_eq!(a.cards_view().len(), 10);
        assert!(a
            .notice()
            .is_some_and(|n| n.text.starts_with("TOO MANY FILES")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pasted_picture_is_a_card_and_its_file_goes_when_the_card_does_or_the_send_ends() {
        let (dir, paths) = temp_files("paste", &[("paste-1.png", 10)]);
        let p = paths[0].clone();
        let mut a = app();
        a.clipboard_done(WA, "a", Ok(Some(p.clone())));
        let c = a.cards_view();
        assert_eq!(c[0].name, "pasted image");
        // Removing the card trashes the file.
        a.remove_card(0);
        assert_eq!(a.take_trash(), vec![p.clone()]);
        // Sending keeps it until the network answers, then trashes it.
        a.clipboard_done(WA, "a", Ok(Some(p.clone())));
        let out = a.send(WA, "");
        let Some((_, Command::SendMedia { client_id, .. })) = out.first().cloned() else {
            panic!("a send: {out:?}");
        };
        assert!(a.take_trash().is_empty());
        a.handle_event(Event::MessageFailed {
            network: WA,
            chat_id: "a".into(),
            client_id,
            error: "refused".into(),
        });
        assert_eq!(a.take_trash(), vec![p.clone()]);
        // Text on the clipboard, or nothing, makes no card; an error is shown.
        a.clipboard_done(WA, "a", Ok(None));
        assert!(a.cards_view().is_empty());
        a.clipboard_done(
            WA,
            "a",
            Err("IMAGE TOO LARGE - pick one under 25 megapixels".into()),
        );
        assert!(a.notice().is_some_and(|n| n.is_error));
        // A picture that arrives for a chat that is no longer open is trashed, not attached.
        a.clipboard_done(WA, "b", Ok(Some(p.clone())));
        assert!(a.cards_view().is_empty());
        assert_eq!(a.take_trash(), vec![p]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_send_the_backend_never_got_fails_now_and_frees_its_pasted_file() {
        let (dir, paths) = temp_files("undelivered", &[("paste-2.png", 10)]);
        let mut a = app();
        a.clipboard_done(WA, "a", Ok(Some(paths[0].clone())));
        let out = a.send(WA, "");
        let (_, cmd) = out[0].clone();
        a.command_undelivered(WA, &cmd);
        assert!(matches!(
            &a.ns(WA).data.messages["a"][0].state,
            MessageState::Failed(r) if r.contains("Backend stopped")
        ));
        assert_eq!(a.take_trash(), vec![paths[0].clone()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upload_progress_shows_on_the_pending_message() {
        let (dir, paths) = temp_files("progress", &[("a.pdf", 10)]);
        let mut a = app();
        attach(&mut a, vec![paths[0].clone()]);
        let out = a.send(WA, "");
        let Some((_, Command::SendMedia { client_id, .. })) = out.first().cloned() else {
            panic!("a send");
        };
        let before = a.ns(WA).msgs_rev;
        a.handle_event(Event::SendProgress {
            network: WA,
            chat_id: "a".into(),
            client_id: client_id.clone(),
            done: 45,
            total: 100,
        });
        assert!(a.ns(WA).msgs_rev > before);
        assert_eq!(a.ns(WA).data.progress.get(&client_id), Some(&(45, 100)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_message_is_copied_as_its_text_or_its_file_names() {
        let mut m = msg(
            "m",
            false,
            vec![att(MediaKind::Image, "sunset.png", 1, "r")],
        );
        m.text = "[image] sunset from the lab".into();
        assert_eq!(copy_text(&m), "sunset from the lab");
        m.text = "[image]".into();
        assert_eq!(copy_text(&m), "sunset.png");
        m.attachments.clear();
        m.text = "plain words".into();
        assert_eq!(copy_text(&m), "plain words");
        m.text = String::new();
        assert_eq!(copy_text(&m), "");
        let mut a = app();
        a.queue_copy(WA, String::new());
        assert!(a.take_copy().is_none());
        assert!(a
            .notice()
            .is_some_and(|n| n.text.starts_with("Nothing to copy")));
        a.queue_copy(WA, "x".into());
        assert_eq!(a.take_copy(), Some((WA, "x".into())));
        a.copy_done(WA, Ok(()));
        assert!(a
            .notice()
            .is_some_and(|n| n.text == "Copied." && !n.is_error));
        a.copy_done(WA, Err("cannot reach the clipboard".into()));
        assert!(a
            .notice()
            .is_some_and(|n| n.is_error && n.text.starts_with("COPY FAILED")));
    }

    #[test]
    fn the_questions_before_a_send_read_as_the_terminals_do() {
        let q = |first, count, exe, drive| GuiApp::send_question(first, count, exe, drive);
        assert_eq!(q("a.pdf", 1, 0, true).0, "Upload a.pdf to your OneDrive?");
        assert_eq!(q("a.pdf", 1, 0, true).1, "The chat may not have access.");
        assert_eq!(q("a.pdf", 3, 0, true).0, "Upload 3 files to your OneDrive?");
        assert_eq!(
            q("x.exe", 1, 1, true).0,
            "Upload EXECUTABLE x.exe to your OneDrive?"
        );
        assert_eq!(q("x.exe", 1, 1, false).0, "Send EXECUTABLE x.exe?");
        assert_eq!(q("x.exe", 4, 2, false).0, "Send 2 EXECUTABLES?");
        let long = "n".repeat(60) + ".exe";
        assert!(q(&long, 1, 1, false).0.chars().count() < 50);
        assert_eq!(q("x.exe", 1, 1, false).2, "Send");
        assert_eq!(q("a.pdf", 1, 0, true).2, "Upload");
    }
}
