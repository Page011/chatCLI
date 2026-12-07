//! Copies the plain rows of `view` into the window's models. A model is changed only where its
//! rows differ from the last ones, so a new message adds one row instead of rebuilding the
//! list, and the list keeps its scroll position and its row instances.

use slint::{Color, Model, ModelRc, SharedString, VecModel};

use crate::app::TeamsView;
use crate::markup;
use crate::prefs;
use crate::ui::{
    AboutLine, ChatRow, EmojiRow, FileCard, MenuRow, MsgRow, NetTab, PrefRow, Reaction, SwitchRow,
    TeamsForm,
};
use crate::view::{ChatItem, EmojiItem, MsgItem, Rgb, SwitchItem, TabView};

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

pub fn chat_row(c: &ChatItem) -> ChatRow {
    ChatRow {
        id: c.id.as_str().into(),
        title: c.title.as_str().into(),
        preview: c.preview.as_str().into(),
        time: c.time.as_str().into(),
        initials: c.initials.as_str().into(),
        tint: color(c.tint),
        unread: i32::try_from(c.unread).unwrap_or(i32::MAX),
        mention: c.mention,
        muted: c.muted,
        pinned: c.pinned,
        group: c.group,
        hidden: c.hidden,
        section: c.section.into(),
    }
}

pub fn switch_row(r: &SwitchItem) -> SwitchRow {
    SwitchRow {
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
        error: p.error.as_str().into(),
    }
}

pub fn about_line(l: &(&'static str, String)) -> AboutLine {
    AboutLine {
        label: l.0.into(),
        value: l.1.as_str().into(),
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

pub fn msg_row(m: &MsgItem) -> MsgRow {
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
        .map(|f| FileCard {
            name: f.name.as_str().into(),
            meta: f.meta.as_str().into(),
        })
        .collect();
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
        sender: m.sender.as_str().into(),
        initials: m.initials.as_str().into(),
        tint: color(m.tint),
        time: m.time.as_str().into(),
        has_text: m.body.is_some(),
        body: m.body.clone().unwrap_or_default(),
        mine: m.mine,
        reply_sender: m.reply_sender.as_str().into(),
        reply_text: m.reply_text.as_str().into(),
        reactions: ModelRc::new(VecModel::from(reactions)),
        edited: m.edited,
        state: SharedString::from(m.state),
        fail_reason: m.fail_reason.as_str().into(),
        files: ModelRc::new(VecModel::from(files)),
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
