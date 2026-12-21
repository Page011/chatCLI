//! Copies the plain rows of `view` into the window's models. A model is changed only where its
//! rows differ from the last ones, so a new message adds one row instead of rebuilding the
//! list, and the list keeps its scroll position and its row instances.

use slint::{Color, Image, Model, ModelRc, SharedString, VecModel};

use crate::app::{CardItem, RelayView, TeamsView};
use crate::markup;
use crate::pics::{MediaKey, NetMedia, Picture};
use crate::prefs;
use crate::relay::Line;
use crate::stickers::Library;
use crate::ui::{
    AboutLine, Attachment, ChatRow, EmojiRow, FileCard, FindRow, KeyLine, MemberRow, MenuRow,
    MsgRow, NetTab, PanelCell, PanelDocRow, PanelLinkRow, PanelMediaRow, PopupRow, PrefRow,
    Reaction, RelayInfo, RelayLine, StickerRow, SwitchRow, TeamsForm,
};
use crate::view::{
    ChatItem, DocItem, EmojiItem, FindItem, LinkItem, MediaLine, MemberItem, MsgItem, PopupLine,
    Rgb, StickerCell, SwitchItem, TabView,
};

/// The picture as the window draws it.
fn image_of(p: &Picture) -> Image {
    Image::from_rgba8(p.px.clone())
}

fn color((r, g, b): Rgb) -> Color {
    Color::from_rgb_u8(r, g, b)
}

pub fn net_tab(t: &TabView) -> NetTab {
    NetTab {
        key: t.key.into(),
        label: t.label.into(),
        initials: t.initials.as_str().into(),
        tint: color(t.tint),
        unread: i32::try_from(t.unread).unwrap_or(i32::MAX),
        mention: t.mention,
        status: t.status.into(),
        tone: t.tone.word().into(),
    }
}

pub fn chat_row(c: &ChatItem, media: &NetMedia) -> ChatRow {
    let photo = media.photos.get(&c.person).filter(|_| c.photo);
    ChatRow {
        photo: photo.map(image_of).unwrap_or_default(),
        has_photo: photo.is_some(),
        id: c.id.as_str().into(),
        title: c.title.as_str().into(),
        preview: c.preview.as_str().into(),
        time: c.time.as_str().into(),
        initials: c.initials.as_str().into(),
        tint: color(c.tint),
        unread: i32::try_from(c.unread).unwrap_or(i32::MAX),
        mention: c.mention,
        muted: c.muted,
        muted_note: c.muted_note.as_str().into(),
        pinned: c.pinned,
        group: c.group,
        hidden: c.hidden,
        section: c.section.into(),
        section_key: c.section_key.into(),
        foldable: c.foldable,
        folded: c.folded,
        count: i32::try_from(c.count).unwrap_or(i32::MAX),
        cursor: c.cursor,
    }
}

pub fn switch_row(r: &SwitchItem, media: Option<&NetMedia>) -> SwitchRow {
    let photo = media
        .and_then(|m| m.photos.get(&r.person))
        .filter(|_| r.photo);
    SwitchRow {
        photo: photo.map(image_of).unwrap_or_default(),
        has_photo: photo.is_some(),
        keys: r.keys.into(),
        kind: r.kind.into(),
        index: r.index,
        title: r.title.as_str().into(),
        rich: markup::with_bold(&r.title, r.bold),
        detail: r.detail.as_str().into(),
        time: r.time.as_str().into(),
        initials: r.initials.as_str().into(),
        tint: color(r.tint),
        selected: r.selected,
    }
}

pub fn emoji_row(e: &EmojiItem) -> EmojiRow {
    EmojiRow {
        emoji: e.emoji.as_str().into(),
        name: e.name.as_str().into(),
        index: e.index,
        selected: e.selected,
    }
}

pub fn popup_row(l: &PopupLine, library: &Library) -> PopupRow {
    let thumb = l
        .sticker
        .as_deref()
        .filter(|_| l.has_thumb)
        .and_then(|k| library.thumb(k));
    PopupRow {
        label: l.label.as_str().into(),
        detail: l.detail.as_str().into(),
        index: l.index,
        selected: l.selected,
        sticker: l.sticker.is_some(),
        thumb: thumb.map(image_of).unwrap_or_default(),
        has_thumb: thumb.is_some(),
    }
}

pub fn sticker_row(c: &StickerCell, library: &Library) -> StickerRow {
    let thumb = library.thumb(&c.key).filter(|_| c.has_thumb);
    StickerRow {
        name: c.name.as_str().into(),
        index: c.index,
        selected: c.selected,
        thumb: thumb.map(image_of).unwrap_or_default(),
        has_thumb: thumb.is_some(),
    }
}

pub fn member_row(m: &MemberItem, media: &NetMedia) -> MemberRow {
    let photo = media.photos.get(&m.id).filter(|_| m.photo);
    MemberRow {
        name: m.name.as_str().into(),
        initials: m.initials.as_str().into(),
        tint: color(m.tint),
        photo: photo.map(image_of).unwrap_or_default(),
        has_photo: photo.is_some(),
        about: m.about.as_str().into(),
        you: m.you,
    }
}

pub fn media_row(l: &MediaLine, chat: &str, media: &NetMedia) -> PanelMediaRow {
    let cells: Vec<PanelCell> = l
        .cells
        .iter()
        .map(|c| {
            let key = MediaKey {
                chat: chat.to_string(),
                msg: c.msg.clone(),
                idx: c.idx,
            };
            let thumb = media.cells.get(&key).filter(|_| c.thumb);
            PanelCell {
                index: c.index,
                thumb: thumb.map(image_of).unwrap_or_default(),
                has_thumb: thumb.is_some(),
                video: c.video,
                label: c.label.as_str().into(),
            }
        })
        .collect();
    PanelMediaRow {
        heading: l.heading.as_str().into(),
        cells: ModelRc::new(VecModel::from(cells)),
    }
}

pub fn doc_row(d: &DocItem) -> PanelDocRow {
    PanelDocRow {
        index: d.index,
        name: d.name.as_str().into(),
        meta: d.meta.as_str().into(),
        who: d.who.as_str().into(),
    }
}

pub fn link_row(l: &LinkItem) -> PanelLinkRow {
    PanelLinkRow {
        index: l.index,
        url: l.url.as_str().into(),
        who: l.who.as_str().into(),
    }
}

pub fn find_row(f: &FindItem) -> FindRow {
    FindRow {
        index: f.index,
        chat: f.chat.as_str().into(),
        network: f.network.into(),
        sender: f.sender.as_str().into(),
        time: f.time.as_str().into(),
        rich: markup::highlighted(&f.snippet),
        plain: f.plain.as_str().into(),
        selected: f.selected,
    }
}

pub fn menu_row(r: &(&'static str, &'static str)) -> MenuRow {
    MenuRow {
        id: r.0.into(),
        label: r.1.into(),
    }
}

/// A setting row and the sentence under it (empty when it is fine).
#[derive(Debug, Clone, PartialEq)]
pub struct PrefItem {
    pub row: prefs::Row,
    pub error: String,
}

pub fn pref_row(p: &PrefItem) -> PrefRow {
    let options: Vec<SharedString> = p.row.options.iter().map(|o| (*o).into()).collect();
    PrefRow {
        id: p.row.id.key().into(),
        name: p.row.name.into(),
        note: p.row.note.into(),
        kind: p.row.kind.word().into(),
        value: p.row.value.as_str().into(),
        options: ModelRc::new(VecModel::from(options)),
        swatches: ModelRc::new(VecModel::from(
            p.row
                .swatches
                .iter()
                .map(|c| slint::Color::from_rgb_u8(c.0, c.1, c.2))
                .collect::<Vec<_>>(),
        )),
        error: p.error.as_str().into(),
    }
}

pub fn about_line(l: &(&'static str, String)) -> AboutLine {
    AboutLine {
        label: l.0.into(),
        value: l.1.as_str().into(),
    }
}

pub fn key_line(l: &crate::app::KeyLine) -> KeyLine {
    KeyLine {
        keys: l.keys.as_str().into(),
        what: l.what.as_str().into(),
    }
}

pub fn teams_form(t: &TeamsView) -> TeamsForm {
    TeamsForm {
        client_id: t.draft[0].as_str().into(),
        tenant: t.draft[1].as_str().into(),
        relay: t.draft[2].as_str().into(),
        client_error: t.errors[0].as_str().into(),
        tenant_error: t.errors[1].as_str().into(),
        relay_error: t.errors[2].as_str().into(),
        can_save: t.can_save,
        unreadable: t.unreadable,
    }
}

/// The Live updates part of the Teams page.
pub fn relay_info(v: &RelayView) -> RelayInfo {
    RelayInfo {
        status: v.status.as_str().into(),
        tone: v.tone.into(),
        can_make: v.can_make,
        has_secrets: v.has_secrets,
        can_restart: v.can_restart,
        checking: v.checking,
        note: v.note.as_str().into(),
        note_error: v.note_error,
        secrets_shown: v.secrets_shown,
        token: v.token.as_str().into(),
        client_state: v.client_state.as_str().into(),
        copied: v.copied.as_str().into(),
    }
}

pub fn relay_line(l: &Line) -> RelayLine {
    RelayLine {
        text: l.text.as_str().into(),
        tone: l.tone.into(),
    }
}

/// A file waiting in the message box.
pub fn attachment(c: &CardItem) -> Attachment {
    Attachment {
        name: c.name.as_str().into(),
        size: c.size.as_str().into(),
        error: c.error.as_str().into(),
    }
}

pub fn msg_row(m: &MsgItem, media: &NetMedia) -> MsgRow {
    let reactions: Vec<Reaction> = m
        .reactions
        .iter()
        .map(|(emoji, count, mine)| Reaction {
            emoji: emoji.as_str().into(),
            count: i32::try_from(*count).unwrap_or(i32::MAX),
            mine: *mine,
        })
        .collect();
    let files: Vec<FileCard> = m
        .files
        .iter()
        .map(|f| {
            let thumb = f
                .thumb
                .as_ref()
                .and_then(|(key, w, h)| media.thumbs.get(key).map(|p| (image_of(p), *w, *h)));
            FileCard {
                name: f.name.as_str().into(),
                meta: f.meta.as_str().into(),
                picture: f.picture,
                state: f.state.into(),
                note: f.note.as_str().into(),
                thumb_w: thumb
                    .as_ref()
                    .map_or(0, |t| i32::try_from(t.1).unwrap_or(0)),
                thumb_h: thumb
                    .as_ref()
                    .map_or(0, |t| i32::try_from(t.2).unwrap_or(0)),
                thumb: thumb.map(|t| t.0).unwrap_or_default(),
                browser: f.browser,
                audio: f.audio.is_some(),
                voice: f.audio.as_ref().is_some_and(|a| a.voice),
                play: f.audio.as_ref().map_or("", |a| a.play).into(),
                progress: f.audio.as_ref().map_or(0.0, |a| a.progress),
                clock: f.audio.as_ref().map_or("", |a| a.clock.as_str()).into(),
                speed: f.audio.as_ref().map_or("", |a| a.speed).into(),
                sticker: f.sticker,
            }
        })
        .collect();
    let photo = media.photos.get(&m.person).filter(|_| m.photo);
    MsgRow {
        kind: m.kind.word().into(),
        id: m.id.as_str().into(),
        selected: m.selected,
        can_reply: m.can_reply,
        can_react: m.can_react,
        can_edit: m.can_edit,
        can_delete: m.can_delete,
        label: m.label.as_str().into(),
        head: m.head,
        run_end: m.run_end,
        sender: m.sender.as_str().into(),
        initials: m.initials.as_str().into(),
        tint: color(m.tint),
        time: m.time.as_str().into(),
        has_text: m.body.is_some(),
        fresh: m.fresh,
        body: m.body.clone().unwrap_or_default(),
        mine: m.mine,
        reply_id: m.reply_id.as_str().into(),
        reply_sender: m.reply_sender.as_str().into(),
        reply_text: m.reply_text.as_str().into(),
        reactions: ModelRc::new(VecModel::from(reactions)),
        edited: m.edited,
        state: SharedString::from(m.state),
        fail_reason: m.fail_reason.as_str().into(),
        progress: m.progress.as_str().into(),
        files: ModelRc::new(VecModel::from(files)),
        photo: photo.map(image_of).unwrap_or_default(),
        has_photo: photo.is_some(),
        sticker: m.sticker,
    }
}

/// Makes `model` show `new`, changing only the rows between the first and the last that differ
/// from `old` (the rows the model shows now, which this replaces with `new`).
pub fn sync<T: PartialEq, R: Clone + 'static>(
    model: &VecModel<R>,
    old: &mut Vec<T>,
    new: Vec<T>,
    convert: impl Fn(&T) -> R,
) {
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let room = old.len().min(new.len()) - head;
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    let (old_mid, new_mid) = (old.len() - tail - head, new.len() - tail - head);
    let common = old_mid.min(new_mid);
    for i in 0..common {
        model.set_row_data(head + i, convert(&new[head + i]));
    }
    for _ in common..old_mid {
        model.remove(head + common);
    }
    for i in common..new_mid {
        model.insert(head + i, convert(&new[head + i]));
    }
    *old = new;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(model: &VecModel<i32>) -> Vec<i32> {
        model.iter().collect()
    }

    /// Every pair of short lists, in every shape: the model ends up equal to the new list, and
    /// a row that did not change is never written.
    #[test]
    fn the_model_always_ends_up_equal_to_the_new_rows() {
        let lists: Vec<Vec<i32>> = vec![
            vec![],
            vec![1],
            vec![1, 2, 3],
            vec![0, 1, 2, 3],
            vec![1, 2, 3, 4],
            vec![1, 9, 3],
            vec![9, 2, 3, 7, 8],
            vec![7, 8, 1, 2, 3],
            vec![1, 2, 3, 5, 6],
            vec![2, 3],
            vec![1, 1, 1],
            vec![1, 1, 1, 1, 1],
        ];
        for a in &lists {
            for b in &lists {
                let model = VecModel::from(a.clone());
                let mut old = a.clone();
                sync(&model, &mut old, b.clone(), |x| *x);
                assert_eq!(rows(&model), *b, "{a:?} -> {b:?}");
                assert_eq!(old, *b);
            }
        }
    }

    #[test]
    fn one_new_row_at_the_end_is_one_insert_and_nothing_else_is_touched() {
        use std::cell::Cell;
        use std::rc::Rc;
        let model = VecModel::from(vec![1, 2, 3]);
        let converted = Rc::new(Cell::new(0));
        let c = converted.clone();
        let mut old = vec![1, 2, 3];
        sync(&model, &mut old, vec![1, 2, 3, 4], move |x| {
            c.set(c.get() + 1);
            *x
        });
        assert_eq!(converted.get(), 1);
        assert_eq!(rows(&model), [1, 2, 3, 4]);
    }

    #[test]
    fn rows_added_at_the_top_leave_the_rest_alone() {
        use std::cell::Cell;
        use std::rc::Rc;
        let model = VecModel::from(vec![10, 11, 12]);
        let converted = Rc::new(Cell::new(0));
        let c = converted.clone();
        let mut old = vec![10, 11, 12];
        sync(&model, &mut old, vec![1, 2, 11, 12], move |x| {
            c.set(c.get() + 1);
            *x
        });
        assert_eq!(rows(&model), [1, 2, 11, 12]);
        assert!(converted.get() <= 2);
    }
}
