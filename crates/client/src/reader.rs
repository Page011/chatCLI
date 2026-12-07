//! When a chat counts as read, and when the backend is asked for it. A chat previewed from the
//! list is requested after the selection rests (`SETTLE_MS`) and read after `READ_AFTER_MS`, and
//! only while its pane is on screen: WhatsApp turns a read into read receipts the sender sees.
//! The front end decides which chat is open and whether its pane is visible, and passes both in.

use chatcli_core::model::Command;

use crate::state::NetData;

/// A previewed chat is requested from the backend only after the selection rests this long, so
/// holding Down through 50 chats sends none of them (a Teams open costs a Graph call).
pub const SETTLE_MS: i64 = 250;
/// A chat previewed this long counts as read.
pub const READ_AFTER_MS: i64 = 2_000;

/// What `Reader::fire` did.
#[derive(Debug, Default, PartialEq)]
pub struct Fired {
    /// For the backend, in order.
    pub commands: Vec<Command>,
    /// The preview just counted as read (read timer ran out with the pane on screen), whether or
    /// not anything was unread: the front end may now start what waited for it.
    pub counted: bool,
}

#[derive(Debug, Default)]
pub struct Reader {
    /// The open chat is only previewed: not counted as read until Enter, a send, or `READ_AFTER_MS`.
    pub previewing: bool,
    /// Chat to request from the backend, and when (clock ms): the settle timer.
    pub settle: Option<(String, i64)>,
    /// When a previewed chat counts as read (clock ms).
    pub read_due: Option<i64>,
    /// The chat the backend was last asked to open, so the same one is never asked twice in a row.
    pub requested: Option<String>,
}

impl Reader {
    /// A chat is put in the message pane from what is held. Starts the settle timer (unless the
    /// backend was just asked for this chat) and the read timer. No read timer while the pane is
    /// hidden: a narrow terminal shows only the list, and Enter (which marks read) is what brings
    /// the conversation up.
    pub fn show(&mut self, id: &str, now: i64, visible: bool) {
        self.previewing = true;
        self.read_due = visible.then_some(now + READ_AFTER_MS);
        self.settle =
            (self.requested.as_deref() != Some(id)).then(|| (id.to_string(), now + SETTLE_MS));
    }

    /// Enter or a click in the box: the open chat is the one being replied to. Stops both timers,
    /// asks the backend for it unless that already happened, and no longer counts as a preview.
    /// The caller marks the chat read.
    pub fn commit(&mut self, id: &str) -> Option<Command> {
        self.settle = None;
        self.read_due = None;
        self.previewing = false;
        if self.requested.as_deref() == Some(id) {
            return None;
        }
        self.requested = Some(id.to_string());
        Some(Command::OpenChat {
            chat_id: id.to_string(),
        })
    }

    /// The pane was emptied: nothing is pending for any chat.
    pub fn close(&mut self) {
        self.previewing = false;
        self.settle = None;
        self.read_due = None;
        self.requested = None;
    }

    /// A previewed chat's read timer runs only while its pane is on screen: stopped when the tab
    /// or the pane goes away (the chat stays unread), restarted from zero when it comes back.
    pub fn sync(&mut self, now: i64, open: Option<&str>, visible: bool) {
        if !self.previewing || open.is_none() {
            return;
        }
        if !visible {
            self.read_due = None;
        } else if self.read_due.is_none() {
            self.read_due = Some(now + READ_AFTER_MS);
        }
    }

    /// Earliest clock time (ms) a settle or read timer is due.
    pub fn next_deadline(&self) -> Option<i64> {
        [self.settle.as_ref().map(|s| s.1), self.read_due]
            .into_iter()
            .flatten()
            .min()
    }

    /// Back online (first connect or after a drop): the next Enter asks the backend for the chat
    /// again, which is the catch-up for anything missed meanwhile.
    pub fn on_online(&mut self) {
        self.requested = None;
    }

    /// Runs the timers that are due at `now`: requests a chat that has rested for `SETTLE_MS`
    /// (never twice in a row for one chat), and marks the open one read after `READ_AFTER_MS` of
    /// preview.
    pub fn fire(
        &mut self,
        now: i64,
        open: Option<&str>,
        visible: bool,
        data: &mut NetData,
    ) -> Fired {
        let mut fired = Fired::default();
        if self.settle.as_ref().is_some_and(|s| now >= s.1) {
            if let Some((id, _)) = self.settle.take() {
                self.requested = Some(id.clone());
                fired.commands.push(Command::OpenChat { chat_id: id });
            }
        }
        if self.read_due.is_some_and(|d| now >= d) {
            self.read_due = None;
            // Not on screen (other tab, narrow list): never read. The timer restarts when
            // the pane is shown again (`sync`).
            if let Some(id) = open.filter(|_| self.previewing && visible) {
                self.previewing = false;
                fired.counted = true;
                // Only when the chat has something unread: browsing read chats costs no call.
                if data.has_unread(id) {
                    fired.commands.push(data.mark_read(id));
                }
            }
        }
        fired
    }

    /// The open chat's list entry changed (`Event::Chats`, `Event::ChatUpdated`): when it is on
    /// screen, anything unread in it is read: the badge is zeroed and the returned command goes to
    /// the backend, once per update that carried an unread count.
    pub fn read_open_chat(
        &mut self,
        open: Option<&str>,
        visible: bool,
        data: &mut NetData,
    ) -> Option<Command> {
        let open = open?;
        // A previewed chat is read by Enter or the read timer, not by merely being on screen.
        if self.previewing || !data.has_unread(open) {
            return None;
        }
        if visible {
            Some(data.mark_read(open))
        } else {
            // Not on screen: back to a preview, read 2 s after the pane shows again.
            self.previewing = true;
            None
        }
    }

    /// A message from someone else arrived in the open chat `open`. Unless it is only previewed,
    /// it is read when it shows. Not on screen (other tab, narrow list): nothing was read, so it
    /// is treated as a preview, and counts as read 2 s after it shows again.
    pub fn read_arrival(
        &mut self,
        open: &str,
        visible: bool,
        data: &mut NetData,
    ) -> Option<Command> {
        if self.previewing {
            return None;
        }
        if visible {
            Some(data.mark_read(open))
        } else {
            self.previewing = true;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use chatcli_core::model::{ChatSummary, Network};

    use super::*;

    const T0: i64 = 1_800_000_000_000;

    fn data(unread: u32) -> NetData {
        let mut d = NetData::new(Network::Teams, T0);
        d.chats.push(ChatSummary {
            id: "a".into(),
            unread,
            ..ChatSummary::blank(Network::Teams)
        });
        d
    }

    fn open_a() -> Command {
        Command::OpenChat {
            chat_id: "a".into(),
        }
    }

    fn mark_a() -> Command {
        Command::MarkRead {
            chat_id: "a".into(),
        }
    }

    #[test]
    fn settle_fires_one_open_chat_after_250_ms() {
        let mut d = data(0);
        let mut r = Reader::default();
        r.show("a", T0, true);
        assert_eq!(r.next_deadline(), Some(T0 + SETTLE_MS));
        let early = r.fire(T0 + SETTLE_MS - 1, Some("a"), true, &mut d);
        assert!(early.commands.is_empty(), "too early");
        let due = r.fire(T0 + SETTLE_MS, Some("a"), true, &mut d);
        assert_eq!(due.commands, vec![open_a()]);
        assert_eq!(r.requested.as_deref(), Some("a"));
        assert!(r.settle.is_none(), "asked once");
        let again = r.fire(T0 + SETTLE_MS * 2, Some("a"), true, &mut d);
        assert!(again.commands.is_empty());
        // Previewing the chat that was just requested starts no new settle timer.
        r.show("a", T0 + 1_000, true);
        assert!(r.settle.is_none());
    }

    #[test]
    fn a_visible_preview_with_unread_is_marked_read_after_2_s() {
        let mut d = data(2);
        let mut r = Reader::default();
        r.show("a", T0, true);
        r.settle = None;
        let early = r.fire(T0 + READ_AFTER_MS - 1, Some("a"), true, &mut d);
        assert!(early.commands.is_empty());
        assert_eq!(d.chats[0].unread, 2, "previewing alone keeps the badge");
        let due = r.fire(T0 + READ_AFTER_MS, Some("a"), true, &mut d);
        assert_eq!(due.commands, vec![mark_a()]);
        assert!(due.counted);
        assert!(!r.previewing);
        assert_eq!(d.chats[0].unread, 0);
        assert!(r.read_due.is_none());
    }

    #[test]
    fn a_visible_preview_without_unread_sends_nothing() {
        let mut d = data(0);
        let mut r = Reader::default();
        r.show("a", T0, true);
        r.settle = None;
        let due = r.fire(T0 + READ_AFTER_MS, Some("a"), true, &mut d);
        assert!(due.commands.is_empty());
        assert!(due.counted, "it still counts as read");
        assert!(!r.previewing);
    }

    #[test]
    fn a_hidden_pane_never_marks_read_and_the_timer_restarts_from_zero() {
        let mut d = data(2);
        let mut r = Reader::default();
        r.show("a", T0, true);
        r.settle = None;
        // The pane goes away: the timer stops.
        r.sync(T0 + 500, Some("a"), false);
        assert_eq!(r.read_due, None);
        let hidden = r.fire(T0 + READ_AFTER_MS * 5, Some("a"), false, &mut d);
        assert!(hidden.commands.is_empty());
        assert!(!hidden.counted);
        assert_eq!(d.chats[0].unread, 2);
        assert!(r.previewing, "still a preview");
        // Shown again later: two seconds from now, not from the first show.
        let shown = T0 + 10_000;
        r.sync(shown, Some("a"), true);
        assert_eq!(r.read_due, Some(shown + READ_AFTER_MS));
        let early = r.fire(shown + READ_AFTER_MS - 1, Some("a"), true, &mut d);
        assert!(early.commands.is_empty());
        let due = r.fire(shown + READ_AFTER_MS, Some("a"), true, &mut d);
        assert_eq!(due.commands, vec![mark_a()]);
    }

    #[test]
    fn a_read_timer_that_fires_on_a_hidden_pane_is_dropped() {
        let mut d = data(2);
        let mut r = Reader::default();
        r.show("a", T0, true);
        r.settle = None;
        let due = r.fire(T0 + READ_AFTER_MS, Some("a"), false, &mut d);
        assert!(due.commands.is_empty());
        assert_eq!(r.read_due, None);
        assert!(r.previewing);
        assert_eq!(d.chats[0].unread, 2);
    }

    #[test]
    fn going_online_allows_the_same_chat_to_be_requested_again() {
        let mut r = Reader {
            requested: Some("a".into()),
            ..Reader::default()
        };
        r.on_online();
        r.show("a", T0, true);
        assert!(r.settle.is_some());
    }
}
