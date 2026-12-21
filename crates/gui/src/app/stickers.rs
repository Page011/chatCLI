//! The sticker library in the window: the `:name` list's sticker rows, the picker's Stickers
//! tab, sending a sticker and adding a picture to the library. The folder and its listing are
//! `crate::stickers`; this is the app's rules around them, in plain state.

use std::path::PathBuf;

use chatcli_client::history::upsert_message;
use chatcli_core::model::{Attachment, ChatMessage, Command, MediaKind, MessageState, Network};

use super::media::{Decode, DecodeJob};
use super::{GuiApp, Out};
use crate::pics::{Fetch, MediaKey, View};
use crate::stickers::{Imported, Library, Sticker, LIBRARY_MAX};
use crate::view::StickerCell;

/// Stickers per row of the picker's grid.
pub const STICKER_COLS: usize = 5;

/// The two tabs of the picker opened from the message box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PickerTab {
    #[default]
    Emoji,
    Stickers,
}

impl PickerTab {
    pub fn word(self) -> &'static str {
        match self {
            PickerTab::Emoji => "emoji",
            PickerTab::Stickers => "stickers",
        }
    }
}

/// Files to copy into the sticker folder, for the driver's worker.
pub struct ImportJob {
    pub network: Network,
    pub dir: PathBuf,
    pub paths: Vec<PathBuf>,
}

/// What a sticker has in the chat as text: the one a received sticker gets.
const MARKER: &str = "[sticker]";

impl GuiApp {
    /// An edit waits in the open chat's message box: it takes no sticker.
    pub(super) fn editing_open(&self, n: Network) -> bool {
        let ns = self.ns(n);
        matches!(
            ns.open.as_ref().and_then(|c| ns.targets.get(c)),
            Some(super::message::Target::Edit { .. })
        )
    }

    pub fn library(&self) -> &Library {
        &self.library
    }

    /// Points the library at a folder (a test's).
    #[cfg(test)]
    pub fn with_sticker_dir(mut self, dir: Option<PathBuf>) -> GuiApp {
        self.library = Library::new(dir);
        self
    }

    pub fn take_open_dirs(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.open_dirs)
    }

    /// Asks the worker for the small pictures of `shown` that are not made yet.
    pub(super) fn queue_sticker_thumbs(&mut self, shown: &[Sticker]) {
        let max_bytes = self.max_file_bytes();
        let network = self.active;
        for s in self.library.wanted(shown.iter()) {
            self.decodes.push(DecodeJob {
                network,
                what: Decode::Sticker(s.key.clone()),
                path: s.path.clone(),
                max_bytes,
            });
        }
    }

    /// The worker made (or could not make) a small picture.
    pub fn sticker_thumb_ready(
        &mut self,
        key: String,
        result: Result<crate::pics::Picture, String>,
    ) {
        if let Err(e) = &result {
            chatcli_core::log::error("gui", &format!("a sticker was not shown: {e}"));
        }
        self.library.thumb_ready(key, result);
    }

    // ---- the picker's tabs ----

    pub fn picker_tab(&self) -> PickerTab {
        self.picker.as_ref().map_or(PickerTab::Emoji, |p| p.tab)
    }

    /// The Emoji or Stickers tab. Only the picker of the message box has them: the one over a
    /// message is for reactions.
    pub fn picker_set_tab(&mut self, tab: PickerTab) {
        let editing = self.editing_open(self.active);
        let Some(p) = self.picker.as_mut().filter(|p| p.message_id.is_none()) else {
            return;
        };
        if editing && tab == PickerTab::Stickers {
            return;
        }
        p.tab = tab;
        p.sel = 0;
        if tab == PickerTab::Stickers {
            self.refresh_library();
            let shown = self.picker_stickers();
            self.queue_sticker_thumbs(&shown);
        }
    }

    /// The stickers the Stickers tab shows for what is typed in the search box.
    pub(super) fn picker_stickers(&self) -> Vec<Sticker> {
        let Some(p) = &self.picker else {
            return Vec::new();
        };
        self.library
            .matching(&p.query, LIBRARY_MAX)
            .into_iter()
            .cloned()
            .collect()
    }

    /// The Stickers tab's cells, and the words for an empty one.
    pub(super) fn sticker_cells(&self, sel: usize) -> (Vec<StickerCell>, String) {
        let list = self.picker_stickers();
        let cells: Vec<StickerCell> = list
            .iter()
            .enumerate()
            .map(|(i, s)| StickerCell {
                name: s.name.clone(),
                key: s.key.clone(),
                index: i as i32,
                selected: i == sel,
                has_thumb: self.library.thumb(&s.key).is_some(),
            })
            .collect();
        let empty = if !cells.is_empty() {
            String::new()
        } else if self
            .picker
            .as_ref()
            .is_some_and(|p| !p.query.trim().is_empty())
        {
            "No sticker matches.".to_string()
        } else {
            "No stickers yet. Add copies a picture into the sticker folder.".to_string()
        };
        (cells, empty)
    }

    // ---- sending ----

    /// Sends `s` as a sticker in the open chat of `n`: a pending message at once (its picture
    /// read from the library file, so it shows before the network answers) and the command.
    pub fn send_sticker(&mut self, n: Network, s: &Sticker) -> Out {
        let Some(chat_id) = self.ns(n).open.clone() else {
            return Vec::new();
        };
        self.next_client += 1;
        let client_id = format!("local-{}-{}", self.now_ms, self.next_client);
        let msg = ChatMessage {
            network: n,
            chat_id: chat_id.clone(),
            id: client_id.clone(),
            ts: self.now_ms,
            sender: "You".to_string(),
            from_me: true,
            text: MARKER.to_string(),
            state: MessageState::Pending,
            attachments: vec![Attachment {
                kind: MediaKind::Sticker,
                name: Some(s.name.clone()),
                mime: None,
                size: std::fs::metadata(&s.path).ok().map(|m| m.len()),
                fetch_ref: Default::default(),
                open_url: None,
            }],
            ..ChatMessage::blank(n)
        };
        let max_bytes = self.max_file_bytes();
        let inline = self.inline();
        let ns = self.ns_mut(n);
        upsert_message(ns.data.messages.entry(chat_id.clone()).or_default(), msg);
        ns.fresh = Some(client_id.clone());
        ns.msgs_rev += 1;
        let key = MediaKey {
            chat: chat_id.clone(),
            msg: client_id.clone(),
            idx: 0,
        };
        let item = ns.media.entry(key.clone());
        item.fetch = Fetch::Ready(s.path.clone());
        // With inline pictures off the sticker stays a file card, openable in its app.
        if inline {
            item.view = View::Decoding;
        }
        let paused = ns.composing.remove(&chat_id);
        if inline {
            self.decodes.push(DecodeJob {
                network: n,
                what: Decode::Thumb(key),
                path: s.path.clone(),
                max_bytes,
            });
        }
        self.pin_epoch += 1;
        let mut out = vec![(
            n,
            Command::SendSticker {
                chat_id: chat_id.clone(),
                client_id,
                path: s.path.clone(),
            },
        )];
        if paused {
            out.push((
                n,
                Command::Typing {
                    chat_id,
                    active: false,
                },
            ));
        }
        out
    }

    // ---- the library's folder ----

    /// The Add button's files: queued for the driver, which copies them on a worker (they can be
    /// on a slow drive) and hands the result to `stickers_imported`.
    pub fn stickers_add(&mut self, paths: Vec<PathBuf>) {
        let n = self.active;
        match self.library.dir().map(PathBuf::from) {
            Some(dir) => self.sticker_imports.push(ImportJob {
                network: n,
                dir,
                paths,
            }),
            None => self.push_notice(
                n,
                "STICKER FOLDER UNKNOWN - no settings folder to keep stickers in",
                true,
            ),
        }
    }

    pub fn take_sticker_imports(&mut self) -> Vec<ImportJob> {
        std::mem::take(&mut self.sticker_imports)
    }

    /// The worker copied the files: one notice says how it went, and the folder it read is the
    /// library's listing.
    pub fn stickers_imported(&mut self, job: &ImportJob, got: Imported) {
        let n = job.network;
        let listed = match got.scan {
            Ok(found) => {
                self.library.install(found);
                true
            }
            Err(e) => {
                if got.refused.is_empty() {
                    self.push_notice(n, &e, true);
                }
                false
            }
        };
        if let Some(why) = got.refused.first() {
            self.push_notice(n, why, true);
        } else if let [name] = got.added.as_slice() {
            self.push_notice(n, &format!("Sticker :{name} added."), false);
        } else if !got.added.is_empty() {
            self.push_notice(n, &format!("{} stickers added.", got.added.len()), false);
        }
        if listed && !got.added.is_empty() {
            let shown = self.picker_stickers();
            self.queue_sticker_thumbs(&shown);
        }
    }

    /// Looks at the sticker folder again; a read error is a notice, once.
    pub(super) fn refresh_library(&mut self) {
        if let Some(e) = self.library.refresh() {
            let n = self.active;
            self.push_notice(n, &e, true);
        }
    }

    /// The Open folder button: the folder is made if it is not there, and opened by the driver.
    pub fn stickers_open_folder(&mut self) {
        let n = self.active;
        let Some(dir) = self.library.dir().map(PathBuf::from) else {
            self.push_notice(n, "STICKER FOLDER UNKNOWN - no settings folder", true);
            return;
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.push_notice(n, &format!("STICKER FOLDER FAILED - {e}"), true);
            return;
        }
        self.open_dirs.push(dir);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chatcli_core::model::{Capabilities, ChatSummary, Event, Status};
    use chatcli_core::runtime::NoNotifier;
    use chatcli_core::settings::Settings;
    use chatcli_core::store::Store;
    use image::{ImageFormat, Rgba, RgbaImage};

    use super::*;
    use crate::compose::Kind;

    const T0: i64 = 1_800_000_000_000;
    const N: Network = Network::WhatsApp;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("chatcli-gui-st-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png(dir: &std::path::Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        RgbaImage::from_pixel(8, 8, Rgba([9, 99, 199, 255]))
            .save_with_format(&path, ImageFormat::Png)
            .unwrap();
        path
    }

    /// An online WhatsApp tab with chat `a` open and a library of `names` in a temp folder.
    fn app(tag: &str, names: &[&str]) -> (GuiApp, PathBuf) {
        let dir = temp(tag);
        for n in names {
            png(&dir, n);
        }
        let mut a = GuiApp::new(
            Arc::new(Settings::default()),
            Some(Store::open_in_memory().expect("a store")),
            Arc::new(NoNotifier),
            T0,
        )
        .with_sticker_dir(Some(dir.clone()));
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
                last_ts: Some(T0),
                ..ChatSummary::blank(N)
            }],
        ));
        a.set_focus(true);
        a.open_chat(N, "a");
        (a, dir)
    }

    /// The Add button as the driver runs it: the copy, then its result.
    fn add_now(a: &mut GuiApp, paths: Vec<PathBuf>) {
        a.stickers_add(paths);
        for job in a.take_sticker_imports() {
            let got = crate::stickers::import(&job.dir, &job.paths);
            a.stickers_imported(&job, got);
        }
    }

    fn type_at_end(a: &mut GuiApp, text: &str) {
        a.draft_edited(N, text);
        a.draft_cursor(N, text.len());
    }

    fn sticker_cmds(out: &Out) -> Vec<(String, PathBuf)> {
        out.iter()
            .filter_map(|(_, c)| match c {
                Command::SendSticker {
                    client_id, path, ..
                } => Some((client_id.clone(), path.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_colon_and_a_letter_list_the_sticker_made_from_l_png_before_any_emoji() {
        let (mut a, dir) = app("list", &["L.png", "lol.png", "party.png"]);
        type_at_end(&mut a, ":L");
        let p = a.popup().expect("a list on one character");
        assert_eq!(p.kind, Kind::Emoji);
        let names: Vec<&str> = p.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(names, ["L", "lol"], "by name, start of the name first");
        assert!(p.items.iter().all(|i| i.sticker.is_some()));
        assert_eq!(a.popup_view().map(|v| v.title), Some("Stickers and emoji"));
        // Two characters: the stickers still lead, the emoji follow.
        type_at_end(&mut a, ":lo");
        let p = a.popup().expect("a list");
        assert_eq!(
            p.items[0].label, "lol",
            "the one sticker that has `lo` in its name"
        );
        assert!(p.items.len() > 1, "emoji after the stickers");
        assert!(p.items[1..].iter().all(|i| i.sticker.is_none()));
        // The small pictures are asked for, once each.
        let jobs: Vec<_> = a
            .take_decodes()
            .into_iter()
            .filter(|j| matches!(j.what, Decode::Sticker(_)))
            .collect();
        assert_eq!(jobs.len(), 2);
        // No sticker by that name and one character: no list; a time stays text.
        type_at_end(&mut a, ":q");
        assert!(a.popup().is_none());
        type_at_end(&mut a, "10:3");
        assert!(a.popup().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn enter_on_a_sticker_sends_it_at_once_and_removes_the_typed_name() {
        let (mut a, dir) = app("send", &["L.png", "other.png"]);
        type_at_end(&mut a, "hi :L");
        let out = a.popup_accept();
        let sent = sticker_cmds(&out);
        assert_eq!(sent.len(), 1, "{out:?}");
        assert_eq!(sent[0].1, dir.join("L.png"));
        assert_eq!(
            a.ns(N).draft(),
            "hi ",
            "the typed :L is gone, the rest stays"
        );
        assert!(a.popup().is_none());
        // A pending message shows it at once, as a sticker, with its picture read from the file.
        let held = &a.ns(N).data.messages["a"];
        let m = held.last().expect("a pending message");
        assert_eq!(m.id, sent[0].0);
        assert_eq!(m.state, MessageState::Pending);
        assert!(m.from_me && m.text == "[sticker]");
        assert_eq!(m.attachments[0].kind, MediaKind::Sticker);
        let id = sent[0].0.clone();
        assert!(a
            .take_decodes()
            .iter()
            .any(|j| matches!(&j.what, Decode::Thumb(k) if k.msg == id)
                && j.path == dir.join("L.png")));
        // A click on the line does the same.
        type_at_end(&mut a, ":ot");
        let out = a.popup_pick(0);
        assert_eq!(sticker_cmds(&out)[0].1, dir.join("other.png"));
        // With nothing else typed the box is empty afterwards.
        type_at_end(&mut a, ":L");
        a.popup_accept();
        assert_eq!(a.ns(N).draft(), "");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn with_inline_pictures_off_a_sent_sticker_stays_a_file_card() {
        let (mut a, dir) = app("noinline", &["L.png"]);
        a.settings = Arc::new({
            let mut s = Settings::default();
            s.media.inline_images = false;
            s
        });
        type_at_end(&mut a, ":L");
        let out = a.popup_accept();
        assert_eq!(sticker_cmds(&out).len(), 1);
        assert!(
            !a.take_decodes()
                .iter()
                .any(|j| matches!(j.what, Decode::Thumb(_))),
            "nothing is decoded for the picture"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_pickers_stickers_tab_lists_the_library_and_sends_the_chosen_one() {
        let (mut a, dir) = app(
            "picker",
            &["a.png", "b.png", "c.png", "d.png", "e.png", "f.png"],
        );
        a.compose_emoji(N);
        let v = a.picker_view().expect("the picker");
        assert!((v.tab, v.tabs) == ("emoji", true) && v.stickers.is_empty());
        a.picker_set_tab(PickerTab::Stickers);
        let v = a.picker_view().expect("the picker");
        assert_eq!((v.tab, v.hint), ("stickers", "send"));
        let names: Vec<&str> = v.stickers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c", "d", "e", "f"]);
        assert!(v.stickers[0].selected && v.name == ":a");
        let thumbs = a
            .take_decodes()
            .iter()
            .filter(|j| matches!(j.what, Decode::Sticker(_)))
            .count();
        assert_eq!(thumbs, 6);
        // Arrows move on a grid five wide; a second row has only the last sticker.
        a.picker_step(1, 0);
        a.picker_step(0, 1);
        assert_eq!(a.picker_sel(), Some(1), "no cell under the second one");
        a.picker_step(-1, 0);
        a.picker_step(0, 1);
        assert_eq!(a.picker_sel(), Some(5), "down a row");
        // Typing filters by name.
        a.picker_query("c");
        assert_eq!(a.picker_view().unwrap().stickers.len(), 1);
        a.picker_query("zzz");
        assert_eq!(a.picker_view().unwrap().empty, "No sticker matches.");
        a.picker_query("");
        let out = a.picker_pick(2);
        assert_eq!(sticker_cmds(&out)[0].1, dir.join("c.png"));
        assert!(!a.picker_open());
        // A picker over a message is for reactions: it has no tabs and cannot switch.
        let (mut b, d2) = app("react", &["a.png"]);
        b.ns_mut(N).data.messages.insert(
            "a".into(),
            vec![ChatMessage {
                id: "m1".into(),
                chat_id: "a".into(),
                state: MessageState::Sent,
                text: "hi".into(),
                ..ChatMessage::blank(N)
            }],
        );
        b.open_picker(N, "a", Some("m1"));
        b.picker_set_tab(PickerTab::Stickers);
        let v = b.picker_view().unwrap();
        assert_eq!((v.tab, v.tabs, v.hint), ("emoji", false, "react"));
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(d2);
    }

    #[test]
    fn while_an_edit_waits_in_the_box_there_are_no_sticker_rows_and_no_stickers_tab() {
        let (mut a, dir) = app("editing", &["lol.png", "lemon.png"]);
        a.ns_mut(N).data.messages.insert(
            "a".into(),
            vec![ChatMessage {
                id: "m1".into(),
                chat_id: "a".into(),
                from_me: true,
                state: MessageState::Sent,
                text: "my own".into(),
                ..ChatMessage::blank(N)
            }],
        );
        a.message_action(N, "m1", super::super::message::MsgAction::Edit);
        assert_eq!(a.target_bar(N).0, "edit");
        type_at_end(&mut a, ":lo");
        let p = a.popup().expect("emoji still listed");
        assert!(
            p.items.iter().all(|i| i.sticker.is_none()),
            "no sticker rows"
        );
        assert!(!p.items.is_empty());
        // A single character offers stickers only: nothing while editing.
        type_at_end(&mut a, ":l");
        assert!(a.popup().is_none());
        a.compose_emoji(N);
        assert!(!a.picker_view().unwrap().tabs, "no Stickers tab");
        assert_eq!(
            a.picker_view().unwrap().hint,
            "insert",
            "the box picker inserts"
        );
        let before = a.ns(N).draft().len();
        let _ = a.picker_pick(0);
        assert!(
            a.ns(N).draft().len() > before,
            "the emoji went into the edit"
        );
        a.compose_emoji(N);
        a.picker_set_tab(PickerTab::Stickers);
        assert_eq!(a.picker_view().unwrap().tab, "emoji");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_empty_library_says_how_to_fill_it() {
        let (mut a, dir) = app("empty", &[]);
        a.compose_emoji(N);
        a.picker_set_tab(PickerTab::Stickers);
        let v = a.picker_view().unwrap();
        assert!(v.stickers.is_empty() && v.empty.starts_with("No stickers yet"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn add_copies_a_file_in_and_a_notice_says_so() {
        let (mut a, dir) = app("add", &["a.png"]);
        let from = temp("add-from");
        let new = png(&from, "fresh.png");
        a.compose_emoji(N);
        a.picker_set_tab(PickerTab::Stickers);
        add_now(&mut a, vec![new.clone()]);
        assert!(dir.join("fresh.png").is_file() && new.is_file());
        assert_eq!(a.picker_view().unwrap().stickers.len(), 2);
        assert_eq!(
            a.notice().map(|n| n.text.as_str()),
            Some("Sticker :fresh added.")
        );
        // A file that is not a picture is refused in the notice, and nothing is copied.
        let text = from.join("a.txt");
        std::fs::write(&text, "x").unwrap();
        add_now(&mut a, vec![text]);
        let n = a.notice().expect("a notice");
        assert!(
            n.is_error && n.text.starts_with("STICKER REFUSED"),
            "{}",
            n.text
        );
        assert_eq!(a.picker_view().unwrap().stickers.len(), 2);
        // Open folder: queued for the driver, and the folder is made if it is not there.
        let _ = std::fs::remove_dir_all(&dir);
        a.stickers_open_folder();
        assert_eq!(a.take_open_dirs(), vec![dir.clone()]);
        assert!(dir.is_dir());
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(from);
    }
}
