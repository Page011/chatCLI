//! What a click on an audio card does, what the strip says, and how the player's answers land.
//! The player thread is never involved: the app's orders are read off `take_audio`, and the
//! player's snapshots are made up.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chatcli_client::keymap::{Context, KeyChord, KeyCode, KeyModifiers};
use chatcli_core::model::{
    Attachment, Capabilities, ChatMessage, ChatSummary, Command, Event, FetchRef, MediaKind,
    MessageState, Network, Status,
};
use chatcli_core::runtime::NoNotifier;
use chatcli_core::settings::Settings;

use super::GuiApp;
use crate::audio::{Cmd, Fail, Snapshot, State};
use crate::clock::{Clock, Fmt};
use crate::view::{self, BodyCache, FileView, Kind, Look};

const T0: i64 = 1_800_000_000_000;
const WA: Network = Network::WhatsApp;

fn app_with(settings: Settings, dir: &Path) -> GuiApp {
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
        ["a", "b"]
            .map(|id| ChatSummary {
                id: id.into(),
                title: format!("Chat {id}"),
                ..ChatSummary::blank(WA)
            })
            .to_vec(),
    ));
    a.set_focus(true);
    a.open_chat(WA, "a");
    a.media_root = Some(dir.to_path_buf());
    a
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("chatcli-gui-play-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn voice(id: &str, ts: i64) -> ChatMessage {
    ChatMessage {
        id: id.into(),
        chat_id: "a".into(),
        sender: "Alex".into(),
        sender_id: "alex".into(),
        ts,
        text: "[voice message]".into(),
        state: MessageState::Sent,
        attachments: vec![Attachment {
            kind: MediaKind::Audio,
            name: None,
            mime: Some("audio/ogg; codecs=opus".into()),
            size: Some(20_000),
            fetch_ref: FetchRef::new("r"),
            open_url: None,
        }],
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

/// The file a download would have left in the cache.
fn arrive(a: &mut GuiApp, dir: &Path, msg: &str) -> PathBuf {
    let path = dir.join(format!("{msg}.ogg"));
    std::fs::write(&path, b"x").unwrap();
    a.handle_event(Event::MediaReady {
        network: WA,
        chat_id: "a".into(),
        message_id: msg.into(),
        index: 0,
        path: path.clone(),
    });
    path
}

fn snap(serial: u64, state: State, pos: u64) -> Snapshot {
    Snapshot {
        serial,
        state,
        pos_ms: pos,
        len_ms: 30_000,
        speed: 10,
        voice: true,
        taken: 0,
    }
}

fn plays(cmds: &[Cmd]) -> Vec<(u64, String)> {
    cmds.iter()
        .filter_map(|c| match c {
            Cmd::Play { serial, path, .. } => Some((
                *serial,
                path.file_stem().unwrap().to_string_lossy().into_owned(),
            )),
            _ => None,
        })
        .collect()
}

fn notice(a: &GuiApp) -> Option<String> {
    a.notice().map(|n| n.text.clone())
}

/// The first file card of message `id` in chat "a", as the window would draw it.
fn card(a: &GuiApp, id: &str) -> FileView {
    let ns = a.ns(WA);
    let clock = Clock {
        now_ms: T0,
        tz: chrono::FixedOffset::east_opt(0),
    };
    let look = Look {
        clock: &clock,
        fmt: Fmt::default(),
        media: &ns.media,
        inline: true,
        max_bytes: 25 << 20,
    };
    view::message_items(&ns.data, "a", None, None, &mut BodyCache::default(), &look)
        .into_iter()
        .find(|m| m.kind == Kind::Msg && m.id == id)
        .and_then(|m| m.files.into_iter().next())
        .expect("a card")
}

#[test]
fn the_first_play_asks_for_the_download_and_plays_when_it_arrives() {
    let d = dir("first");
    let mut a = app_with(Settings::default(), &d);
    hold(&mut a, vec![voice("v1", T0)]);
    let out = a.audio_toggle(WA, "v1", 0);
    assert!(matches!(
        out.as_slice(),
        [(WA, Command::FetchMedia { message_id, .. })] if message_id == "v1"
    ));
    assert!(a.take_audio().is_empty(), "nothing plays before it is here");
    assert_eq!(card(&a, "v1").audio.map(|x| x.play), Some("loading"));

    let path = arrive(&mut a, &d, "v1");
    let cmds = a.take_audio();
    assert_eq!(plays(&cmds), vec![(1, "v1".to_string())]);
    assert!(matches!(&cmds[0], Cmd::Play { path: p, speed: 10, .. } if *p == path));
    let v = card(&a, "v1").audio.expect("an audio card");
    assert_eq!((v.play, v.voice, v.speed), ("playing", true, "1x"));

    // A second press pauses, a third plays again.
    a.audio_toggle(WA, "v1", 0);
    a.audio_toggle(WA, "v1", 0);
    assert_eq!(a.take_audio(), vec![Cmd::Pause, Cmd::Resume]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_download_nobody_waits_for_any_more_does_not_play() {
    let d = dir("stale");
    let mut a = app_with(Settings::default(), &d);
    hold(&mut a, vec![voice("v1", T0), voice("v2", T0 + 1)]);
    a.audio_toggle(WA, "v1", 0);
    a.audio_stop();
    arrive(&mut a, &d, "v1");
    assert!(plays(&a.take_audio()).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn one_thing_plays_at_a_time() {
    let d = dir("one");
    let mut a = app_with(Settings::default(), &d);
    hold(&mut a, vec![voice("v1", T0), voice("v2", T0 + 1)]);
    a.audio_toggle(WA, "v1", 0);
    arrive(&mut a, &d, "v1");
    a.audio_toggle(WA, "v2", 0);
    arrive(&mut a, &d, "v2");
    let cmds = a.take_audio();
    let kinds: Vec<&str> = cmds
        .iter()
        .map(|c| match c {
            Cmd::Play { .. } => "play",
            Cmd::Stop => "stop",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["play", "stop", "play"], "the first stops first");
    assert_eq!(plays(&cmds), vec![(1, "v1".into()), (2, "v2".into())]);
    assert_eq!(card(&a, "v1").audio.unwrap().play, "idle");
    assert_eq!(card(&a, "v2").audio.unwrap().play, "playing");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_voice_note_with_no_type_gets_its_speed_button_once_the_player_reads_it() {
    let d = dir("untyped");
    let mut a = app_with(Settings::default(), &d);
    let mut m = voice("v1", T0);
    m.attachments[0].mime = None;
    m.attachments[0].name = Some("recording.ogg".into());
    hold(&mut a, vec![m]);
    assert!(
        !card(&a, "v1").audio.unwrap().voice,
        "an .ogg could be music"
    );
    a.audio_toggle(WA, "v1", 0);
    arrive(&mut a, &d, "v1");
    a.audio_snapshot(&snap(1, State::Playing, 1_000));
    assert!(
        card(&a, "v1").audio.unwrap().voice,
        "the player found Opus in it"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn leaving_the_chat_keeps_it_playing_and_the_strip_shows_where() {
    let d = dir("strip");
    let mut a = app_with(Settings::default(), &d);
    hold(&mut a, vec![voice("v1", T0)]);
    a.audio_toggle(WA, "v1", 0);
    arrive(&mut a, &d, "v1");
    a.take_audio();
    assert_eq!(a.audio_bar(), None, "its own chat shows the card instead");

    a.open_chat(WA, "b");
    assert!(a.take_audio().is_empty(), "no command: it keeps playing");
    a.audio_snapshot(&snap(1, State::Playing, 7_000));
    let bar = a.audio_bar().expect("a strip");
    assert_eq!(bar.who, "Alex in Chat a");
    assert_eq!(bar.clock, "0:07 / 0:30");
    assert!(bar.playing);

    a.audio_bar_toggle();
    assert_eq!(a.take_audio(), vec![Cmd::Pause]);
    assert!(!a.audio_bar().unwrap().playing);

    // A click on the strip finds the message again.
    a.audio_show();
    assert_eq!(a.ns(WA).open.as_deref(), Some("a"));
    assert_eq!(a.selected(WA), Some("v1"));
    assert_eq!(a.audio_bar(), None);
    // A search far back can leave its chat without the playing message: the strip shows.
    a.ns_mut(WA)
        .data
        .messages
        .get_mut("a")
        .expect("held")
        .retain(|m| m.id != "v1");
    assert!(a.audio_bar().is_some(), "no card to pause it from");

    a.open_chat(WA, "b");
    a.audio_stop();
    assert_eq!(a.take_audio(), vec![Cmd::Stop]);
    assert_eq!(a.audio_bar(), None);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_file_that_cannot_be_decoded_says_so_and_offers_the_app() {
    let d = dir("bad");
    let mut a = app_with(Settings::default(), &d);
    hold(&mut a, vec![voice("v1", T0)]);
    a.audio_toggle(WA, "v1", 0);
    arrive(&mut a, &d, "v1");
    a.audio_snapshot(&snap(1, State::Failed(Fail::Decode), 0));
    let c = card(&a, "v1");
    assert_eq!(c.state, "failed");
    assert_eq!(c.note, "FAILED - cannot play");
    assert_eq!(c.audio.as_ref().map(|x| x.play), Some("failed"));
    assert!(!a.audio_waiting());
    // The open button is the card's ordinary click: the file goes to the default app.
    a.file_clicked(WA, "v1", 0);
    assert_eq!(a.take_open_files().len(), 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn no_device_is_one_plain_line_and_the_card_stays_playable() {
    let d = dir("nodev");
    let mut a = app_with(Settings::default(), &d);
    hold(&mut a, vec![voice("v1", T0)]);
    a.audio_toggle(WA, "v1", 0);
    arrive(&mut a, &d, "v1");
    let words = "NO AUDIO DEVICE - connect speakers or headphones";
    a.audio_snapshot(&snap(1, State::Failed(Fail::NoDevice(words.into())), 0));
    assert_eq!(notice(&a), Some(words.to_string()));
    assert_eq!(card(&a, "v1").audio.unwrap().play, "idle");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_device_lost_while_playing_stops_with_a_message() {
    let d = dir("lost");
    let mut a = app_with(Settings::default(), &d);
    hold(&mut a, vec![voice("v1", T0)]);
    a.audio_toggle(WA, "v1", 0);
    arrive(&mut a, &d, "v1");
    a.audio_snapshot(&snap(1, State::Failed(Fail::Lost), 4_000));
    assert!(notice(&a).unwrap().starts_with("AUDIO DEVICE LOST"));
    assert!(!a.audio_waiting());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_answer_about_an_earlier_play_is_ignored() {
    let d = dir("serial");
    let mut a = app_with(Settings::default(), &d);
    hold(&mut a, vec![voice("v1", T0), voice("v2", T0 + 1)]);
    a.audio_toggle(WA, "v1", 0);
    arrive(&mut a, &d, "v1");
    a.audio_toggle(WA, "v2", 0);
    arrive(&mut a, &d, "v2");
    // The player still reports the first one ending.
    a.audio_snapshot(&snap(1, State::Ended, 30_000));
    assert!(a.audio_waiting(), "the second keeps playing");
    assert_eq!(card(&a, "v2").audio.unwrap().play, "playing");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_seek_bar_moves_the_place_and_the_speed_button_cycles() {
    let d = dir("seek");
    let mut a = app_with(Settings::default(), &d);
    hold(&mut a, vec![voice("v1", T0), voice("v2", T0 + 1)]);
    a.audio_toggle(WA, "v1", 0);
    arrive(&mut a, &d, "v1");
    a.audio_snapshot(&snap(1, State::Playing, 1_000));
    a.take_audio();
    a.audio_act(WA, "v1", 0, "seek", 0.5);
    assert_eq!(a.take_audio(), vec![Cmd::Seek(15_000)]);
    let v = card(&a, "v1").audio.unwrap();
    assert_eq!(v.clock, "0:15 / 0:30");
    assert!((v.progress - 0.5).abs() < 0.001);

    for _ in 0..3 {
        a.audio_act(WA, "v1", 0, "speed", 0.0);
    }
    assert_eq!(
        a.take_audio(),
        vec![Cmd::Speed(15), Cmd::Speed(20), Cmd::Speed(10)]
    );
    assert_eq!(card(&a, "v1").audio.unwrap().speed, "1x");
    // A bar that is not the one playing does nothing.
    a.audio_act(WA, "v2", 0, "seek", 0.9);
    assert!(a.take_audio().is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn space_plays_the_selected_message_and_the_next_voice_note_follows_when_asked() {
    let d = dir("auto");
    let mut s = Settings::default();
    s.media.auto_play_voice = true;
    let mut a = app_with(s, &d);
    hold(&mut a, vec![voice("v1", T0), voice("v2", T0 + 1)]);
    assert!(a.select_message_at(WA, "v1", T0));
    let space = KeyChord::new(KeyCode::Char(' '), KeyModifiers::NONE);
    let out = a.key(Context::Select, space).expect("space is bound");
    assert!(matches!(out.as_slice(), [(WA, Command::FetchMedia { .. })]));
    arrive(&mut a, &d, "v1");
    assert_eq!(plays(&a.take_audio()), vec![(1, "v1".to_string())]);

    // v1 ends: v2 is asked for, then plays.
    let out = a.audio_snapshot(&snap(1, State::Ended, 30_000));
    assert!(matches!(
        out.as_slice(),
        [(WA, Command::FetchMedia { message_id, .. })] if message_id == "v2"
    ));
    arrive(&mut a, &d, "v2");
    assert_eq!(plays(&a.take_audio()), vec![(2, "v2".to_string())]);

    // A gap after v2 (a search jumped back): v3 past it may not be the next one sent.
    hold(&mut a, vec![voice("v3", T0 + 100)]);
    a.ns_mut(WA)
        .data
        .gaps
        .insert("a".into(), (T0 + 1, "v2".into()));
    let out = a.audio_snapshot(&snap(2, State::Ended, 30_000));
    assert!(out.is_empty() && !a.audio_waiting(), "stops at the gap");

    // With the setting off nothing follows.
    let d2 = dir("auto-off");
    let mut a = app_with(Settings::default(), &d2);
    hold(&mut a, vec![voice("v1", T0), voice("v2", T0 + 1)]);
    a.audio_toggle(WA, "v1", 0);
    arrive(&mut a, &d2, "v1");
    let out = a.audio_snapshot(&snap(1, State::Ended, 30_000));
    assert!(out.is_empty() && !a.audio_waiting());
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&d2);
}

#[test]
fn shift_left_and_right_move_the_selected_note_five_seconds() {
    let d = dir("nudge");
    let mut a = app_with(Settings::default(), &d);
    hold(&mut a, vec![voice("v1", T0), voice("v2", T0 + 1)]);
    a.audio_toggle(WA, "v1", 0);
    arrive(&mut a, &d, "v1");
    a.take_audio();
    a.audio_snapshot(&snap(1, State::Playing, 7_000));
    assert!(a.select_message_at(WA, "v1", T0));
    let press = |a: &mut GuiApp, code: KeyCode| {
        a.key(Context::Select, KeyChord::new(code, KeyModifiers::SHIFT))
            .expect("bound");
        a.take_audio()
    };
    assert_eq!(press(&mut a, KeyCode::Right), vec![Cmd::Seek(12_000)]);
    assert_eq!(press(&mut a, KeyCode::Left), vec![Cmd::Seek(7_000)]);
    assert_eq!(press(&mut a, KeyCode::Left), vec![Cmd::Seek(2_000)]);
    assert_eq!(
        press(&mut a, KeyCode::Left),
        vec![Cmd::Seek(0)],
        "not before the start"
    );
    a.audio_snapshot(&snap(1, State::Playing, 28_000));
    assert_eq!(
        press(&mut a, KeyCode::Right),
        vec![Cmd::Seek(30_000)],
        "nor past the end"
    );
    // Another message selected: its audio is not the one playing.
    assert!(a.select_message_at(WA, "v2", T0 + 1));
    assert!(press(&mut a, KeyCode::Right).is_empty());
    // The same id in another chat is another message.
    let mut other = voice("v1", T0);
    other.chat_id = "b".into();
    a.open_chat(WA, "b");
    a.handle_event(Event::Messages {
        network: WA,
        chat_id: "b".into(),
        messages: vec![other],
    });
    assert!(a.select_message_at(WA, "v1", T0));
    assert!(press(&mut a, KeyCode::Right).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_plain_audio_file_shows_no_speed_button_and_a_blocked_one_no_player() {
    let d = dir("kinds");
    let mut a = app_with(Settings::default(), &d);
    let mut mp3 = voice("m1", T0);
    mp3.attachments[0].mime = Some("audio/mpeg".into());
    mp3.attachments[0].name = Some("song.mp3".into());
    let mut exe = voice("m2", T0 + 1);
    exe.attachments[0].name = Some("run.exe".into());
    hold(&mut a, vec![mp3, exe]);
    let v = card(&a, "m1").audio.expect("a player card");
    assert!(!v.voice);
    assert!(v.clock.ends_with("KB"), "size before it plays: {}", v.clock);
    assert!(
        card(&a, "m2").audio.is_none(),
        "blocked keeps the plain card"
    );
    let _ = std::fs::remove_dir_all(&d);
}
