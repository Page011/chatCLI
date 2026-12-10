//! Audio in messages: what plays, where, and what a click on a card does. The app holds the
//! state and queues commands for the player thread (`take_audio`); the driver sends them and
//! hands back the player's snapshot (`audio_snapshot`). Nothing here touches a device.

use chatcli_core::media::is_blocked;
use chatcli_core::model::{Attachment, ChatMessage, MediaKind, Network};

use super::{GuiApp, Out};
use crate::audio::{self, Cmd, Fail, Snapshot, State};
use crate::pics::{Fetch, MediaKey, Now, NowState, Then};

/// The strip shown over other chats while something plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarView {
    /// "Sender in Chat", or the chat alone when they are the same.
    pub who: String,
    /// "0:12 / 0:31", or the words for a download in progress.
    pub clock: String,
    pub playing: bool,
}

impl GuiApp {
    /// Orders for the player thread, in the order they were given.
    pub fn take_audio(&mut self) -> Vec<Cmd> {
        std::mem::take(&mut self.audio_cmds)
    }

    /// The network that holds what plays, and what plays.
    fn now_of(&self) -> Option<(Network, &Now)> {
        Network::ALL
            .into_iter()
            .find_map(|n| self.ns(n).media.now.as_ref().map(|now| (n, now)))
    }

    /// Something plays, is paused or waits for its download: the driver keeps asking the player.
    pub fn audio_waiting(&self) -> bool {
        self.now_of().is_some()
    }

    /// Stops whatever plays or waits for a download, and forgets it.
    fn audio_drop(&mut self) {
        let Some((n, key)) = self.now_of().map(|(n, now)| (n, now.key.clone())) else {
            return;
        };
        self.ns_mut(n).media.now = None;
        self.audio_cmds.push(Cmd::Stop);
        self.audio_changed(n, &key.chat);
    }

    /// The window shows what plays on the card of a message: its rows are built again.
    fn audio_changed(&mut self, n: Network, chat: &str) {
        if self.ns(n).open.as_deref() == Some(chat) {
            self.ns_mut(n).msgs_rev += 1;
        }
    }

    fn audio_attachment(&self, n: Network, key: &MediaKey) -> Option<(ChatMessage, Attachment)> {
        let m = self
            .ns(n)
            .data
            .messages
            .get(&key.chat)?
            .iter()
            .find(|m| m.id == key.msg)?;
        let a = m.attachments.get(key.idx as usize)?;
        (a.kind == MediaKind::Audio).then(|| (m.clone(), a.clone()))
    }

    /// A press on the play button of attachment `idx` of message `msg_id` in the open chat.
    pub fn audio_toggle(&mut self, n: Network, msg_id: &str, idx: usize) -> Out {
        let Some(chat) = self.ns(n).open.clone() else {
            return Vec::new();
        };
        let key = MediaKey {
            chat,
            msg: msg_id.to_string(),
            idx: u32::try_from(idx).unwrap_or(u32::MAX),
        };
        self.audio_toggle_key(n, key)
    }

    fn audio_toggle_key(&mut self, n: Network, key: MediaKey) -> Out {
        if let Some((on, now)) = self.now_of() {
            if on == n && now.key == key {
                let cmd = match now.state {
                    NowState::Playing => Cmd::Pause,
                    NowState::Paused => Cmd::Resume,
                    // Still downloading: a second press changes nothing.
                    NowState::Fetching => return Vec::new(),
                };
                self.audio_cmds.push(cmd);
                if let Some(now) = self.ns_mut(n).media.now.as_mut() {
                    now.state = if now.state == NowState::Playing {
                        NowState::Paused
                    } else {
                        NowState::Playing
                    };
                }
                self.audio_changed(n, &key.chat);
                return Vec::new();
            }
        }
        let Some((msg, att)) = self.audio_attachment(n, &key) else {
            return Vec::new();
        };
        if is_blocked(att.name.as_deref(), att.mime.as_deref()) {
            self.push_notice(n, "BLOCKED: executable", true);
            return Vec::new();
        }
        // One thing plays at a time: the first stops the moment another is asked for.
        self.audio_drop();
        let who = who_line(&self.chat_title(n, &key.chat), &msg.sender);
        let now = Now {
            key: key.clone(),
            serial: 0,
            state: NowState::Fetching,
            pos_ms: 0,
            len_ms: 0,
            voice: audio::is_voice(&att),
            who,
            ts: msg.ts,
        };
        let fetch = self
            .ns(n)
            .media
            .get(&key)
            .map(|i| i.fetch.clone())
            .unwrap_or_default();
        self.ns_mut(n).media.entry(key.clone()).cannot_play = false;
        match fetch {
            Fetch::Ready(p) if p.is_file() => {
                self.ns_mut(n).media.now = Some(now);
                self.audio_start(n, &key, p);
                Vec::new()
            }
            Fetch::Downloading(_) => {
                self.ns_mut(n).media.entry(key.clone()).fetch = Fetch::Downloading(Then::Play);
                self.ns_mut(n).media.now = Some(now);
                self.audio_changed(n, &key.chat);
                Vec::new()
            }
            _ => {
                self.ns_mut(n).media.now = Some(now);
                let out = self.begin_fetch(n, key.clone(), &att, Then::Play);
                if out.is_empty() {
                    // Nothing could be asked for (the notice says why): nothing waits.
                    self.ns_mut(n).media.now = None;
                }
                self.audio_changed(n, &key.chat);
                out
            }
        }
    }

    fn chat_title(&self, n: Network, chat: &str) -> String {
        self.ns(n)
            .data
            .chats
            .iter()
            .find(|c| c.id == chat)
            .map(|c| c.title.clone())
            .unwrap_or_default()
    }

    /// The file is here and wanted: the player is told.
    fn audio_start(&mut self, n: Network, key: &MediaKey, path: std::path::PathBuf) {
        self.audio_serial += 1;
        let serial = self.audio_serial;
        let speed = self.ns(n).media.speed;
        if let Some(now) = self.ns_mut(n).media.now.as_mut() {
            now.serial = serial;
            now.state = NowState::Playing;
        }
        self.audio_cmds.push(Cmd::Play {
            serial,
            path,
            speed,
        });
        self.audio_changed(n, &key.chat);
    }

    /// A download asked for by a play press arrived: it plays if it is still wanted.
    pub(super) fn audio_fetched(&mut self, n: Network, key: &MediaKey, path: std::path::PathBuf) {
        let wanted = self
            .ns(n)
            .media
            .now
            .as_ref()
            .is_some_and(|now| now.key == *key && now.state == NowState::Fetching);
        if wanted {
            self.audio_start(n, key, path);
        }
    }

    /// The download of what was to play failed: nothing waits any more.
    pub(super) fn audio_fetch_failed(&mut self, n: Network, key: &MediaKey) {
        if self
            .ns(n)
            .media
            .now
            .as_ref()
            .is_some_and(|now| now.key == *key)
        {
            self.ns_mut(n).media.now = None;
            self.audio_changed(n, &key.chat);
        }
    }

    /// A press on the seek bar at `frac` (0 to 1) of attachment `idx`. Only the one that plays
    /// has a bar to press.
    pub fn audio_seek(&mut self, n: Network, msg_id: &str, idx: usize, frac: f32) {
        let Some((on, now)) = self.now_of() else {
            return;
        };
        let open = self.ns(n).open.as_deref() == Some(now.key.chat.as_str());
        if on != n
            || !open
            || now.key.msg != msg_id
            || now.key.idx as usize != idx
            || now.len_ms == 0
        {
            return;
        }
        let ms = (f64::from(frac.clamp(0.0, 1.0)) * now.len_ms as f64) as u64;
        let chat = now.key.chat.clone();
        self.audio_cmds.push(Cmd::Seek(ms));
        if let Some(now) = self.ns_mut(n).media.now.as_mut() {
            now.pos_ms = ms;
        }
        self.audio_changed(n, &chat);
    }

    /// Shift+Left and Shift+Right on the selected message: its audio, when it is the one playing,
    /// moves back or on by `delta_ms`, within the note.
    pub fn audio_nudge(&mut self, n: Network, msg_id: &str, delta_ms: i64) {
        let Some((on, now)) = self.now_of() else {
            return;
        };
        // A message id is only unique within its chat: the selected one must be in the chat that
        // plays.
        let open = self.ns(n).open.as_deref() == Some(now.key.chat.as_str());
        if on != n || !open || now.key.msg != msg_id || now.len_ms == 0 {
            return;
        }
        let ms = now.pos_ms.saturating_add_signed(delta_ms).min(now.len_ms);
        let chat = now.key.chat.clone();
        self.audio_cmds.push(Cmd::Seek(ms));
        if let Some(now) = self.ns_mut(n).media.now.as_mut() {
            now.pos_ms = ms;
        }
        self.audio_changed(n, &chat);
    }

    /// A press on the speed button: 1x, 1.5x, 2x, round. The speed stays for the next note.
    pub fn audio_speed(&mut self, n: Network) {
        let speed = audio::next_speed(self.ns(n).media.speed);
        self.audio_set_speed(n, speed);
    }

    /// Sets the voice note speed (10, 15 or 20) and tells the player when one plays.
    pub fn audio_set_speed(&mut self, n: Network, speed: u8) {
        self.ns_mut(n).media.speed = speed;
        if self.now_of().is_some_and(|(on, now)| on == n && now.voice) {
            self.audio_cmds.push(Cmd::Speed(speed));
        }
        // Every voice card shows the speed, whichever plays.
        self.ns_mut(n).msgs_rev += 1;
    }

    /// The button and the strip: the one `audio_act` word for each press on a card.
    pub fn audio_act(
        &mut self,
        n: Network,
        msg_id: &str,
        idx: usize,
        what: &str,
        value: f32,
    ) -> Out {
        match what {
            "toggle" => return self.audio_toggle(n, msg_id, idx),
            "seek" => self.audio_seek(n, msg_id, idx, value),
            "speed" => self.audio_speed(n),
            _ => {}
        }
        Vec::new()
    }

    /// Space on the selected message: its first audio plays or pauses.
    pub fn audio_toggle_selected(&mut self, n: Network) -> Out {
        let Some(id) = self.selected(n).map(str::to_string) else {
            return Vec::new();
        };
        let idx = self.message(n, &id).and_then(|m| {
            m.attachments
                .iter()
                .position(|a| a.kind == MediaKind::Audio)
        });
        match idx {
            Some(i) => self.audio_toggle(n, &id, i),
            None => {
                self.push_notice(n, "No audio in this message.", false);
                Vec::new()
            }
        }
    }

    /// The strip, wherever the playing message's own card is not on hand: another chat or
    /// network, or its chat with that message no longer held (a search jumped far from it).
    pub fn audio_bar(&self) -> Option<BarView> {
        let (n, now) = self.now_of()?;
        let ns = self.ns(n);
        let card_held = ns.open.as_deref() == Some(now.key.chat.as_str())
            && ns
                .data
                .messages
                .get(&now.key.chat)
                .is_some_and(|ms| ms.iter().any(|m| m.id == now.key.msg));
        if self.active == n && card_held {
            return None;
        }
        let clock = match now.state {
            NowState::Fetching => "Downloading...".to_string(),
            _ if now.len_ms > 0 => format!(
                "{} / {}",
                audio::clock(now.pos_ms),
                audio::clock(now.len_ms)
            ),
            _ => audio::clock(now.pos_ms),
        };
        Some(BarView {
            who: now.who.clone(),
            clock,
            playing: now.state == NowState::Playing,
        })
    }

    /// Play or pause from the strip.
    pub fn audio_bar_toggle(&mut self) -> Out {
        match self.now_of().map(|(n, now)| (n, now.key.clone())) {
            Some((n, key)) => self.audio_toggle_key(n, key),
            None => Vec::new(),
        }
    }

    /// Stop from the strip.
    pub fn audio_stop(&mut self) {
        self.audio_drop();
    }

    /// A click on the strip: the chat opens (on its network) with the message selected.
    pub fn audio_show(&mut self) -> Out {
        let Some((n, key, ts)) = self.now_of().map(|(n, now)| (n, now.key.clone(), now.ts)) else {
            return Vec::new();
        };
        self.set_active(n);
        let out = self.open_chat(n, &key.chat);
        self.select_message_at(n, &key.msg, ts);
        out
    }

    /// The player's answer, polled by the driver. An answer about an earlier play is ignored.
    pub fn audio_snapshot(&mut self, snap: &Snapshot) -> Out {
        let Some((n, now)) = self.now_of() else {
            return Vec::new();
        };
        if now.serial != snap.serial || now.state == NowState::Fetching {
            return Vec::new();
        }
        let (key, voice) = (now.key.clone(), now.voice);
        match &snap.state {
            State::Idle => {}
            State::Playing | State::Paused => {
                let state = if snap.state == State::Playing {
                    NowState::Playing
                } else {
                    NowState::Paused
                };
                let before = self.ns(n).media.now.clone();
                if let Some(now) = self.ns_mut(n).media.now.as_mut() {
                    now.state = state;
                    now.pos_ms = snap.pos_ms;
                    now.len_ms = snap.len_ms;
                    now.voice = snap.voice;
                }
                if self.ns(n).media.now != before {
                    self.audio_changed(n, &key.chat);
                }
            }
            State::Ended => {
                self.ns_mut(n).media.now = None;
                self.audio_changed(n, &key.chat);
                if voice && self.settings.media.auto_play_voice {
                    return self.audio_next_voice(n, &key);
                }
            }
            State::Failed(why) => {
                self.ns_mut(n).media.now = None;
                match why {
                    Fail::Decode => self.ns_mut(n).media.entry(key.clone()).cannot_play = true,
                    Fail::TooLong => {
                        self.ns_mut(n).media.entry(key.clone()).cannot_play = true;
                        self.push_notice(n, "TOO LONG - open it in the default app", true);
                    }
                    Fail::NoDevice(words) => self.push_notice(n, words, true),
                    Fail::Lost => {
                        self.push_notice(n, "AUDIO DEVICE LOST - playback stopped", true);
                    }
                }
                self.audio_changed(n, &key.chat);
            }
        }
        Vec::new()
    }

    /// "Play next voice note automatically": the next voice note after `key` in its chat. It stops
    /// at a gap (a search jumped far back): the messages in it were never read, so the next note
    /// held past it may not be the next one sent.
    fn audio_next_voice(&mut self, n: Network, key: &MediaKey) -> Out {
        let data = &self.ns(n).data;
        let next = data.messages.get(&key.chat).and_then(|ms| {
            let at = ms.iter().position(|m| m.id == key.msg)?;
            let end = data
                .gaps
                .get(&key.chat)
                .and_then(|(_, gap)| ms.iter().position(|m| m.id == *gap))
                .filter(|&g| g >= at)
                .map_or(ms.len(), |g| g + 1);
            ms[at + 1..end].iter().find_map(|m| {
                m.attachments
                    .iter()
                    .position(audio::is_voice)
                    .map(|i| MediaKey {
                        chat: key.chat.clone(),
                        msg: m.id.clone(),
                        idx: i as u32,
                    })
            })
        });
        match next {
            Some(k) => self.audio_toggle_key(n, k),
            None => Vec::new(),
        }
    }
}

/// "Sender in Chat" for the strip, or one name when they are the same (a direct chat).
fn who_line(chat: &str, sender: &str) -> String {
    match (chat.is_empty(), sender.is_empty() || sender == chat) {
        (true, _) => sender.to_string(),
        (false, true) => chat.to_string(),
        (false, false) => format!("{sender} in {chat}"),
    }
}
