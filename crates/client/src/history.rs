//! Cleaning what the networks send, and keeping held message lists in order: a batch of history
//! merged over what is held, one live message inserted by id.

use chatcli_core::model::{ChatMessage, ChatSummary, MessageState};

use crate::older::{sort_messages, unconfirmed};
use crate::text::{clean_line, clean_msg};

pub fn clean_chat(c: &mut ChatSummary) {
    c.title = clean_line(&c.title);
    c.last_preview = clean_line(&c.last_preview);
}

pub fn clean_message(m: &mut ChatMessage) {
    m.sender = clean_line(&m.sender);
    m.text = clean_msg(&m.text);
    if let MessageState::Failed(reason) = &m.state {
        m.state = MessageState::Failed(clean_line(reason));
    }
    if let Some(q) = m.reply_to.as_mut() {
        q.sender = clean_line(&q.sender);
        q.preview = clean_line(&q.preview);
    }
    for r in &mut m.reactions {
        r.emoji = clean_line(&r.emoji);
    }
    for p in &mut m.mentions {
        p.name = clean_line(&p.name);
    }
    // A file name is the sender's text: one clean line, whatever it holds.
    for a in &mut m.attachments {
        a.name = a.name.as_deref().map(clean_line);
        a.mime = a.mime.as_deref().map(clean_line);
    }
}

/// History from the backend replaces what the TUI holds from its oldest message onward (an
/// empty batch replaces nothing). Kept: older messages (loaded through `OlderMessages`), and local sends the backend has not
/// answered yet (Pending, or Failed with no copy in the batch), so reopening a chat never
/// drops a message or its NOT SENT reason.
pub fn merge_history(held: Vec<ChatMessage>, batch: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let oldest = batch.first().map(|m| (m.ts, m.id.clone()));
    let in_batch: std::collections::HashSet<String> = batch.iter().map(|m| m.id.clone()).collect();
    let mut out: Vec<ChatMessage> = held
        .into_iter()
        .filter(|m| {
            if in_batch.contains(&m.id) {
                return false;
            }
            let unresolved = unconfirmed(m);
            let older = oldest
                .as_ref()
                .is_none_or(|(ts, id)| (m.ts, m.id.as_str()) < (*ts, id.as_str()));
            unresolved || older
        })
        .collect();
    out.extend(batch);
    sort_messages(&mut out);
    out
}

/// Insert or replace by id, keeping the list ordered by time.
pub fn upsert_message(list: &mut Vec<ChatMessage>, m: ChatMessage) {
    match list.iter_mut().find(|x| x.id == m.id) {
        Some(slot) => *slot = m,
        None => list.push(m),
    }
    sort_messages(list);
}

/// `(ts, id)` of a message, the order the store and the gap use.
pub fn key(m: &ChatMessage) -> (i64, &str) {
    (m.ts, m.id.as_str())
}

/// The first confirmed message of `list` after `from`: where a stretch read from the store
/// ends. Unconfirmed sends have no place in the store's order.
pub fn first_after<'a>(
    list: impl Iterator<Item = &'a ChatMessage>,
    from: (i64, &str),
) -> Option<(i64, String)> {
    list.filter(|m| !unconfirmed(m) && key(m) > from)
        .map(key)
        .min()
        .map(|(t, i)| (t, i.to_string()))
}
