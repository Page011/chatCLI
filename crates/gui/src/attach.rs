//! Files waiting in the message box: what a path becomes (a card, or a card that says why it
//! cannot go), why a drop is refused before it lands, and the words of a message that carries a
//! file. The terminal app's rules (`crates/tui/src/app/media.rs`), with the one difference that
//! a path can be a whole selection, so each file gets its own card.

use std::path::{Path, PathBuf};

use chatcli_client::text::clean_line;
use chatcli_core::limits;
use chatcli_core::media::kind_for_path;
use chatcli_core::model::{MediaKind, Network};

const MIB: u64 = 1024 * 1024;

/// A file chosen for the next message of one chat. Nothing is read or sent until Enter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub path: PathBuf,
    /// Display name, one line; never used as a path.
    pub name: String,
    pub size: u64,
    pub kind: MediaKind,
    /// A clipboard picture saved in the data folder: deleted once the send is over or the card
    /// goes.
    pub temp: bool,
    /// What was at the path when the card was made. What the network and the settings allow is
    /// not kept here: `error` works it out against the settings of the moment, so a card turns
    /// good when the setting it waits on is turned on.
    entry: Entry,
}

/// What is at a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Missing,
    Unreadable,
    Folder,
    /// Neither a file nor a folder (a device, a pipe).
    Other,
    File {
        len: u64,
    },
}

/// Asks the file system what `path` is. Nothing is opened or read.
pub fn inspect(path: &Path) -> Entry {
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => Entry::Folder,
        Ok(m) if m.is_file() => Entry::File { len: m.len() },
        Ok(_) => Entry::Other,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Entry::Missing,
        Err(_) => Entry::Unreadable,
    }
}

/// What the network and the settings let this window send right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sending {
    pub network: Network,
    /// `Capabilities::send_image` and `send_file`.
    pub images: bool,
    pub files: bool,
    /// `[teams] files_write`: only Teams has the switch.
    pub files_setting: bool,
}

/// Why files other than pictures cannot be sent, as one line.
pub fn files_blocked(s: &Sending) -> String {
    match s.network {
        Network::Teams if !s.files_setting => {
            "SENDING FILES OFF - turn on in Settings > Teams".to_string()
        }
        Network::Teams => "SENDING FILES NOT ALLOWED - sign in to Teams again".to_string(),
        Network::WhatsApp => "CANNOT SEND FILES on WhatsApp".to_string(),
    }
}

impl Card {
    /// Why this file cannot be sent right now, as the line the card shows in red; None when it
    /// can. A card with an error blocks Enter.
    pub fn error(&self, s: &Sending) -> Option<String> {
        let kind = self.kind;
        match self.entry {
            Entry::Missing => Some("FILE NOT FOUND".to_string()),
            Entry::Unreadable => Some("CANNOT READ - check you can open it".to_string()),
            Entry::Folder => Some("NOT A FILE - folders cannot be sent".to_string()),
            Entry::Other => Some("NOT A FILE - pick a file".to_string()),
            Entry::File { len: 0 } => Some("EMPTY FILE - nothing to send".to_string()),
            Entry::File { len } => {
                let limit = limits::send_limit_bytes(s.network, kind);
                if len > limit {
                    Some(format!("TOO BIG - max {} MB", limit / MIB))
                } else if kind == MediaKind::Image && !s.images {
                    Some(format!("CANNOT SEND PICTURES on {}", s.network.label()))
                } else if kind != MediaKind::Image && !s.files {
                    Some(files_blocked(s))
                } else {
                    None
                }
            }
        }
    }
}

/// The card for what is at `path`. `kind` is only read for a file.
pub fn decide(path: PathBuf, entry: Entry, kind: MediaKind, temp: bool) -> Card {
    let name = if temp {
        "pasted image".to_string()
    } else {
        path.file_name()
            .map(|n| clean_line(&n.to_string_lossy()))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "file".to_string())
    };
    let size = match entry {
        Entry::File { len } => len,
        _ => 0,
    };
    Card {
        path,
        name,
        size,
        kind,
        temp,
        entry,
    }
}

/// The card for `path`, asking the file system. This touches the disk, and a path on a network
/// drive that is offline can wait a long time: run it on a worker, never on the window's thread.
pub fn card(path: PathBuf, temp: bool) -> Card {
    let entry = inspect(&path);
    let kind = match entry {
        Entry::File { .. } => kind_for_path(&path),
        _ => MediaKind::Document,
    };
    decide(path, entry, kind, temp)
}

/// The cards for the chosen paths, in order. Touches the disk: run it on a worker.
pub fn cards_for(paths: &[PathBuf]) -> Vec<Card> {
    paths.iter().map(|p| card(p.clone(), false)).collect()
}

/// What a file being dragged over the window looks like, from its name alone: the drag has not
/// been dropped, so nothing is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hover {
    Picture,
    Other,
}

pub fn hover_kind(path: &Path) -> Hover {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
        Hover::Picture
    } else {
        Hover::Other
    }
}

/// What decides whether a drop can land.
pub struct DropCtx {
    pub chat_open: bool,
    /// A message is being edited: it cannot take a file.
    pub editing: bool,
    pub sending: Sending,
}

/// Why a drop cannot attach, as the one line the drop overlay shows instead of "Drop to attach";
/// None when it can. A drop of pictures only needs picture sending, so on Teams with file
/// sending off the overlay blocks only when nothing being dragged is a picture.
pub fn drop_block(ctx: &DropCtx, hovered: &[Hover]) -> Option<String> {
    let s = &ctx.sending;
    if !ctx.chat_open {
        return Some("NO CHAT OPEN - open a chat first".to_string());
    }
    if ctx.editing {
        return Some("EDITING - finish or cancel the edit first".to_string());
    }
    if !s.images && !s.files {
        return Some(format!("CANNOT SEND FILES on {}", s.network.label()));
    }
    if !s.files && !hovered.is_empty() && hovered.iter().all(|h| *h == Hover::Other) {
        return Some(files_blocked(s));
    }
    None
}

/// The marker the backends put in a message's text for its file, with the caption after it.
/// The window draws the file as a card and drops the marker.
pub fn marker_text(kind: MediaKind, name: &str, caption: &str) -> String {
    let marker = match kind {
        MediaKind::Image => "[image]".to_string(),
        _ => format!("[document: {name}]"),
    };
    if caption.is_empty() {
        marker
    } else {
        format!("{marker} {caption}")
    }
}

/// What a message still going out says beside its time.
pub fn progress_text(done: u64, total: u64) -> String {
    match (done.min(total) * 100).checked_div(total) {
        Some(p) => format!("Uploading {p}%"),
        None => "Uploading...".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WA: Sending = Sending {
        network: Network::WhatsApp,
        images: true,
        files: true,
        files_setting: true,
    };
    const TEAMS: Sending = Sending {
        network: Network::Teams,
        images: true,
        files: false,
        files_setting: false,
    };

    fn p(name: &str) -> PathBuf {
        PathBuf::from(name)
    }

    /// A card with the error it has under `s`.
    struct Decided {
        name: String,
        size: u64,
        temp: bool,
        error: Option<String>,
    }

    fn decide(path: PathBuf, entry: Entry, kind: MediaKind, temp: bool, s: &Sending) -> Decided {
        let c = super::decide(path, entry, kind, temp);
        Decided {
            error: c.error(s),
            name: c.name,
            size: c.size,
            temp: c.temp,
        }
    }

    #[test]
    fn a_card_waiting_on_a_setting_turns_good_when_the_setting_is_on() {
        let c = super::decide(
            p("a.pdf"),
            Entry::File { len: 10 },
            MediaKind::Document,
            false,
        );
        assert!(c
            .error(&TEAMS)
            .is_some_and(|e| e.starts_with("SENDING FILES OFF")));
        let on = Sending {
            files: true,
            files_setting: true,
            ..TEAMS
        };
        assert_eq!(c.error(&on), None, "the same card, the setting is on now");
        // What is wrong with the file itself stays wrong under any setting.
        let gone = super::decide(p("g.pdf"), Entry::Missing, MediaKind::Document, false);
        assert_eq!(gone.error(&on).as_deref(), Some("FILE NOT FOUND"));
    }

    #[test]
    fn a_folder_a_missing_path_and_an_empty_file_each_say_why() {
        let c = decide(p("dir"), Entry::Folder, MediaKind::Document, false, &WA);
        assert_eq!(
            c.error.as_deref(),
            Some("NOT A FILE - folders cannot be sent")
        );
        let c = decide(
            p("gone.txt"),
            Entry::Missing,
            MediaKind::Document,
            false,
            &WA,
        );
        assert_eq!(c.error.as_deref(), Some("FILE NOT FOUND"));
        let c = decide(p("pipe"), Entry::Other, MediaKind::Document, false, &WA);
        assert_eq!(c.error.as_deref(), Some("NOT A FILE - pick a file"));
        let c = decide(
            p("a.txt"),
            Entry::Unreadable,
            MediaKind::Document,
            false,
            &WA,
        );
        assert!(c.error.is_some_and(|e| e.starts_with("CANNOT READ")));
        let c = decide(
            p("e.txt"),
            Entry::File { len: 0 },
            MediaKind::Document,
            false,
            &WA,
        );
        assert_eq!(c.error.as_deref(), Some("EMPTY FILE - nothing to send"));
    }

    #[test]
    fn a_file_over_the_networks_limit_is_too_big_and_one_at_the_limit_is_not() {
        let img = |len| {
            decide(
                p("a.png"),
                Entry::File { len },
                MediaKind::Image,
                false,
                &WA,
            )
        };
        assert_eq!(img(16 * MIB).error, None);
        assert_eq!(
            img(16 * MIB + 1).error.as_deref(),
            Some("TOO BIG - max 16 MB")
        );
        let doc = |len, s| {
            decide(
                p("a.pdf"),
                Entry::File { len },
                MediaKind::Document,
                false,
                s,
            )
        };
        assert_eq!(doc(100 * MIB, &WA).error, None);
        assert_eq!(
            doc(100 * MIB + 1, &WA).error.as_deref(),
            Some("TOO BIG - max 100 MB")
        );
        // Teams pictures are held to 4 MB, whatever the file setting says.
        let t = decide(
            p("a.png"),
            Entry::File { len: 5 * MIB },
            MediaKind::Image,
            false,
            &TEAMS,
        );
        assert_eq!(t.error.as_deref(), Some("TOO BIG - max 4 MB"));
        assert_eq!(t.size, 5 * MIB);
    }

    #[test]
    fn teams_files_need_the_setting_and_pictures_do_not() {
        let doc = decide(
            p("a.pdf"),
            Entry::File { len: 10 },
            MediaKind::Document,
            false,
            &TEAMS,
        );
        assert_eq!(
            doc.error.as_deref(),
            Some("SENDING FILES OFF - turn on in Settings > Teams")
        );
        let pic = decide(
            p("a.png"),
            Entry::File { len: 10 },
            MediaKind::Image,
            false,
            &TEAMS,
        );
        assert_eq!(pic.error, None);
        // The setting is on but the sign-in does not carry the permission yet.
        let on = Sending {
            files_setting: true,
            ..TEAMS
        };
        let doc = decide(
            p("a.pdf"),
            Entry::File { len: 10 },
            MediaKind::Document,
            false,
            &on,
        );
        assert_eq!(
            doc.error.as_deref(),
            Some("SENDING FILES NOT ALLOWED - sign in to Teams again")
        );
        let none = Sending {
            images: false,
            files: false,
            ..WA
        };
        let pic = decide(
            p("a.png"),
            Entry::File { len: 10 },
            MediaKind::Image,
            false,
            &none,
        );
        assert_eq!(
            pic.error.as_deref(),
            Some("CANNOT SEND PICTURES on WhatsApp")
        );
    }

    #[test]
    fn a_good_file_is_a_clean_card_named_after_the_file_and_a_paste_is_named_for_what_it_is() {
        let c = decide(
            p("C:/docs/report\u{1b}[2J.pdf"),
            Entry::File { len: 1234 },
            MediaKind::Document,
            false,
            &WA,
        );
        assert_eq!((c.error.clone(), c.size), (None, 1234));
        assert!(!c.name.contains('\u{1b}'), "{:?}", c.name);
        assert!(c.name.ends_with(".pdf"));
        let c = decide(
            p("paste-1.png"),
            Entry::File { len: 9 },
            MediaKind::Image,
            true,
            &WA,
        );
        assert_eq!((c.name.as_str(), c.temp), ("pasted image", true));
    }

    #[test]
    fn a_real_path_is_inspected_and_turned_into_a_card() {
        let dir = std::env::temp_dir().join(format!("chatcli-gui-attach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hello.txt");
        std::fs::write(&file, b"hello").unwrap();
        assert_eq!(inspect(&file), Entry::File { len: 5 });
        assert_eq!(inspect(&dir), Entry::Folder);
        assert_eq!(inspect(&dir.join("nope")), Entry::Missing);
        let c = card(file, false);
        assert_eq!(
            (c.name.as_str(), c.size, c.error(&WA)),
            ("hello.txt", 5, None)
        );
        assert_eq!(c.kind, MediaKind::Document);
        let c = card(dir.clone(), false);
        assert_eq!(
            c.error(&WA).as_deref(),
            Some("NOT A FILE - folders cannot be sent")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn ctx(sending: Sending) -> DropCtx {
        DropCtx {
            chat_open: true,
            editing: false,
            sending,
        }
    }

    #[test]
    fn the_overlay_says_why_a_drop_cannot_land() {
        let docs = [Hover::Other];
        assert_eq!(drop_block(&ctx(WA), &docs), None);
        let mut c = ctx(WA);
        c.chat_open = false;
        assert_eq!(
            drop_block(&c, &docs).as_deref(),
            Some("NO CHAT OPEN - open a chat first")
        );
        let mut c = ctx(WA);
        c.editing = true;
        assert!(drop_block(&c, &docs).is_some_and(|t| t.starts_with("EDITING")));
        let none = Sending {
            images: false,
            files: false,
            ..WA
        };
        assert_eq!(
            drop_block(&ctx(none), &docs).as_deref(),
            Some("CANNOT SEND FILES on WhatsApp")
        );
    }

    #[test]
    fn teams_with_file_sending_off_blocks_only_a_drop_of_nothing_but_files() {
        let t = ctx(TEAMS);
        assert_eq!(
            drop_block(&t, &[Hover::Other, Hover::Other]).as_deref(),
            Some("SENDING FILES OFF - turn on in Settings > Teams")
        );
        assert_eq!(drop_block(&t, &[Hover::Other, Hover::Picture]), None);
        assert_eq!(drop_block(&t, &[Hover::Picture]), None);
        assert_eq!(drop_block(&t, &[]), None, "nothing known yet: no refusal");
    }

    #[test]
    fn a_dragged_file_is_a_picture_by_its_extension_alone() {
        for yes in ["a.PNG", "b.jpg", "c.JPEG", "d.gif", "e.webp"] {
            assert_eq!(hover_kind(Path::new(yes)), Hover::Picture, "{yes}");
        }
        for no in ["a.pdf", "b", "c.png.exe", "d.heic"] {
            assert_eq!(hover_kind(Path::new(no)), Hover::Other, "{no}");
        }
    }

    #[test]
    fn the_message_text_marks_the_file_and_carries_the_caption() {
        assert_eq!(marker_text(MediaKind::Image, "x.png", ""), "[image]");
        assert_eq!(
            marker_text(MediaKind::Image, "x.png", "look"),
            "[image] look"
        );
        assert_eq!(
            marker_text(MediaKind::Document, "a.pdf", "see"),
            "[document: a.pdf] see"
        );
    }

    #[test]
    fn progress_reads_as_a_whole_percent_and_never_past_a_hundred() {
        assert_eq!(progress_text(45, 100), "Uploading 45%");
        assert_eq!(progress_text(1, 3), "Uploading 33%");
        assert_eq!(progress_text(0, 10), "Uploading 0%");
        assert_eq!(progress_text(150, 100), "Uploading 100%");
        assert_eq!(progress_text(5, 0), "Uploading...", "total not known yet");
    }
}
