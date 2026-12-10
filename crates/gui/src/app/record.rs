//! Recording a voice note: what the window shows while one is made, and what a click on the
//! microphone, Send or Cancel does. The app holds the state and queues commands for the
//! recorder thread (`take_record`); the driver sends them and hands back the recorder's
//! snapshot (`record_snapshot`). Nothing here touches a microphone.
//!
//! Chat state: while a note is recorded the other side is told "recording" (WhatsApp, with
//! `[whatsapp] send_typing` on), again every 5 s, and told it stopped when the note is sent,
//! cancelled or lost. Leaving the chat (another chat, the other tab, settings) cancels a note
//! that is still being recorded: a recording with no strip on screen is a microphone left on.

use std::path::PathBuf;

use chatcli_client::typing;
use chatcli_core::model::{Attachment, ChatMessage, Command, MediaKind, MessageState, Network};

use super::{GuiApp, Out};
use crate::audio;
use crate::audio::record::{self, Cmd, Fail, Snapshot, State};

/// What the recording strip shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecView {
    /// `0:07`, or `10:00 LIMIT` once the cap stopped it.
    pub clock: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The microphone is open and the clock runs.
    Recording,
    /// The cap was reached: waiting for Send or Cancel.
    Capped,
    /// Send was pressed: the file is being finished. The strip is gone; the note goes out when
    /// the recorder says it is done.
    Finishing,
}

/// The note being made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rec {
    network: Network,
    chat: String,
    serial: u64,
    phase: Phase,
    ms: u64,
    /// When "recording" last went out, and whether it did at all.
    presence_at: Option<i64>,
}

/// The text a voice note has in the chat: the one an incoming voice note gets.
const MARKER: &str = "[voice message]";

fn failure_words(why: &Fail) -> &'static str {
    match why {
        Fail::NoDevice => "NO MICROPHONE - connect one and try again",
        Fail::Blocked | Fail::Silent => {
            if cfg!(windows) {
                "MICROPHONE BLOCKED OR SILENT - allow it in Settings > Privacy > Microphone"
            } else if cfg!(target_os = "macos") {
                "MICROPHONE BLOCKED OR SILENT - allow it in System Settings > Privacy & Security > Microphone"
            } else {
                "MICROPHONE BLOCKED OR SILENT - check the system's microphone settings"
            }
        }
        Fail::Lost => "MICROPHONE LOST - recording stopped, nothing sent",
        Fail::Short => "TOO SHORT - nothing sent",
        Fail::Write => "RECORDING FAILED - the note could not be saved, check the disk",
    }
}

impl GuiApp {
    /// Orders for the recorder thread, in the order they were given.
    pub fn take_record(&mut self) -> Vec<Cmd> {
        std::mem::take(&mut self.rec_cmds)
    }

    /// Chat-state commands the app queued on a path that returns nothing (the tab changed,
    /// settings opened). The driver sends them with what the call itself returned.
    pub fn take_rec_out(&mut self) -> Out {
        std::mem::take(&mut self.rec_out)
    }

    /// A note is being recorded or finished: the driver keeps asking the recorder.
    pub fn record_waiting(&self) -> bool {
        self.rec.is_some()
    }

    /// The microphone button shows: the network can send voice notes, a chat is open and its
    /// message box holds nothing (no text, no files, no reply or edit waiting), and no note is
    /// being made.
    pub fn mic_offer(&self, n: Network) -> bool {
        let ns = self.ns(n);
        let Some(chat) = ns.open.as_deref() else {
            return false;
        };
        ns.data.caps.voice_note
            && self.rec.is_none()
            && ns.draft().is_empty()
            && ns.cards.get(chat).is_none_or(Vec::is_empty)
            && !ns.targets.contains_key(chat)
    }

    /// The strip that replaces the message box: only in the chat being recorded.
    pub fn recording_view(&self) -> Option<RecView> {
        let rec = self.rec.as_ref()?;
        let shown = rec.phase != Phase::Finishing
            && rec.network == self.active
            && self.ns(rec.network).open.as_deref() == Some(rec.chat.as_str())
            && !self.settings_open;
        shown.then(|| RecView {
            clock: if rec.phase == Phase::Capped {
                format!("{} LIMIT", audio::clock(rec.ms))
            } else {
                audio::clock(rec.ms)
            },
        })
    }

    /// "Recording" to the other side (or not): only WhatsApp, only with `send_typing` on, the
    /// same switch as typing. The backend checks it too.
    fn rec_presence(&self, n: Network, chat: &str, active: bool) -> Option<(Network, Command)> {
        (n == Network::WhatsApp && self.settings.whatsapp.send_typing).then(|| {
            (
                n,
                Command::Recording {
                    chat_id: chat.to_string(),
                    active,
                },
            )
        })
    }

    /// The microphone button: a note starts in the open chat.
    pub fn record_start(&mut self, n: Network) -> Out {
        if n != self.active || !self.mic_offer(n) {
            return Vec::new();
        }
        let Some(chat) = self.ns(n).open.clone() else {
            return Vec::new();
        };
        // The speakers would be heard by the microphone.
        self.audio_stop();
        self.rec_serial += 1;
        let serial = self.rec_serial;
        // Only a name: the driver puts the file with the other temporary ones.
        self.rec_cmds.push(Cmd::Start {
            serial,
            path: PathBuf::from(format!("paste-voice-{}-{serial}.ogg", self.now_ms)),
        });
        let presence = self.rec_presence(n, &chat, true);
        self.rec = Some(Rec {
            network: n,
            chat,
            serial,
            phase: Phase::Recording,
            ms: 0,
            presence_at: presence.is_some().then_some(self.now_ms),
        });
        presence.into_iter().collect()
    }

    /// Send, or Enter: the note is finished and goes out when the recorder has it.
    pub fn record_send(&mut self) -> Out {
        let Some(rec) = self.rec.as_mut() else {
            return Vec::new();
        };
        if rec.phase == Phase::Finishing {
            return Vec::new();
        }
        rec.phase = Phase::Finishing;
        self.rec_cmds.push(Cmd::Finish);
        self.focus_epoch += 1;
        self.rec_presence_off()
    }

    /// Cancel, or Esc: the note is dropped and its file deleted.
    pub fn record_cancel(&mut self) -> Out {
        // A note being finished is on its way: the strip is gone and there is nothing to cancel.
        if self
            .rec
            .as_ref()
            .is_some_and(|r| r.phase != Phase::Finishing)
        {
            self.record_drop();
            self.focus_epoch += 1;
        }
        std::mem::take(&mut self.rec_out)
    }

    /// Ends a note that is still being recorded because the window left its chat.
    pub(super) fn record_leave(&mut self) {
        if self
            .rec
            .as_ref()
            .is_some_and(|r| r.phase != Phase::Finishing)
        {
            self.record_drop();
        }
    }

    /// The network's session ended (signed out, or it failed): a note still being recorded there
    /// stops.
    pub(super) fn record_network_gone(&mut self, n: Network) {
        if self.rec.as_ref().is_some_and(|r| r.network == n) {
            self.record_leave();
        }
    }

    /// Stops the note without sending it. The chat-state command waits in `rec_out`.
    fn record_drop(&mut self) {
        if self.rec.is_none() {
            return;
        }
        self.rec_cmds.push(Cmd::Cancel);
        let off = self.rec_presence_off();
        self.rec = None;
        self.rec_out.extend(off);
    }

    /// "Stopped recording", if it was ever said.
    fn rec_presence_off(&mut self) -> Out {
        let Some(rec) = self.rec.as_mut() else {
            return Vec::new();
        };
        if rec.presence_at.take().is_none() {
            return Vec::new();
        }
        let (n, chat) = (rec.network, rec.chat.clone());
        self.rec_presence(n, &chat, false).into_iter().collect()
    }

    /// The recorder's answer, polled by the driver. An answer about an earlier note is ignored.
    pub fn record_snapshot(&mut self, snap: &Snapshot) -> Out {
        let now = self.now_ms;
        let Some(rec) = self.rec.as_mut() else {
            return Vec::new();
        };
        if rec.serial != snap.serial {
            return Vec::new();
        }
        let (n, chat) = (rec.network, rec.chat.clone());
        match &snap.state {
            State::Idle => {}
            State::Recording | State::Capped => {
                rec.ms = snap.ms;
                if snap.state == State::Capped && rec.phase == Phase::Recording {
                    rec.phase = Phase::Capped;
                    // The microphone is off: the other side stops seeing "recording".
                    return self.rec_presence_off();
                }
                // The other side lets "recording" lapse after a few seconds: say it again.
                if rec.phase == Phase::Recording
                    && rec
                        .presence_at
                        .is_some_and(|at| typing::may_send_composing(Some(at), now))
                {
                    rec.presence_at = Some(now);
                    return self.rec_presence(n, &chat, true).into_iter().collect();
                }
            }
            State::Done(done) => {
                if rec.phase != Phase::Finishing {
                    return Vec::new();
                }
                self.rec = None;
                return self.deliver_voice(n, &chat, done);
            }
            State::Failed(why) => {
                let off = self.rec_presence_off();
                self.rec = None;
                self.push_notice(n, failure_words(why), true);
                return off;
            }
        }
        Vec::new()
    }

    /// The note is made: a pending message in the chat and the command that sends it.
    fn deliver_voice(&mut self, n: Network, chat: &str, done: &record::Done) -> Out {
        self.next_client += 1;
        let client_id = format!("local-{}-{}", self.now_ms, self.next_client);
        let msg = ChatMessage {
            network: n,
            chat_id: chat.to_string(),
            id: client_id.clone(),
            ts: self.now_ms,
            sender: "You".to_string(),
            from_me: true,
            text: MARKER.to_string(),
            state: MessageState::Pending,
            attachments: vec![Attachment {
                kind: MediaKind::Audio,
                name: None,
                mime: Some("audio/ogg; codecs=opus".to_string()),
                size: std::fs::metadata(&done.path).ok().map(|m| m.len()),
                fetch_ref: Default::default(),
                open_url: None,
            }],
            ..ChatMessage::blank(n)
        };
        let ns = self.ns_mut(n);
        chatcli_client::history::upsert_message(
            ns.data.messages.entry(chat.to_string()).or_default(),
            msg,
        );
        ns.fresh = Some(client_id.clone());
        ns.msgs_rev += 1;
        // The file goes when the send is over, like a pasted picture.
        self.temp_for.insert(client_id.clone(), done.path.clone());
        // Down to the note, unless another chat is on screen by now.
        if self.active == n && self.ns(n).open.as_deref() == Some(chat) {
            self.pin_epoch += 1;
        }
        vec![(
            n,
            Command::SendVoice {
                chat_id: chat.to_string(),
                client_id,
                path: done.path.clone(),
                seconds: done.seconds,
                waveform: done.waveform.clone(),
            },
        )]
    }
}
