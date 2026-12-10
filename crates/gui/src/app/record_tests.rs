//! What the microphone button, Send and Cancel do, what the strip says, and how the recorder's
//! answers land. The recorder thread is never involved: the app's orders are read off
//! `take_record`, and the recorder's snapshots are made up.

use std::path::PathBuf;
use std::sync::Arc;

use chatcli_core::model::{
    Capabilities, ChatSummary, Command, Event, MediaKind, MessageState, Network, Status,
};
use chatcli_core::runtime::NoNotifier;
use chatcli_core::settings::Settings;

use super::GuiApp;
use crate::audio::is_voice;
use crate::audio::record::{Cmd, Done, Fail, Snapshot, State};

const T0: i64 = 1_800_000_000_000;
const WA: Network = Network::WhatsApp;

fn app_with(settings: Settings) -> GuiApp {
    let mut a = GuiApp::new(Arc::new(settings), None, Arc::new(NoNotifier), T0);
    for n in Network::ALL {
        a.handle_event(Event::Status(
            n,
            Status::Online {
                live: true,
                detail: None,
            },
        ));
        a.handle_event(Event::Capabilities {
            network: n,
            // Teams has no voice-note type: the backend leaves the capability off.
            caps: Capabilities {
                voice_note: n == WA,
                ..Capabilities::all()
            },
        });
        a.handle_event(Event::Chats(
            n,
            ["a", "b"]
                .map(|id| ChatSummary {
                    id: id.into(),
                    title: format!("Chat {id}"),
                    ..ChatSummary::blank(n)
                })
                .to_vec(),
        ));
    }
    a.set_active(WA);
    a.set_focus(true);
    a.open_chat(WA, "a");
    a
}

fn app() -> GuiApp {
    app_with(Settings::default())
}

fn rec_cmd(chat: &str, active: bool) -> (Network, Command) {
    (
        WA,
        Command::Recording {
            chat_id: chat.into(),
            active,
        },
    )
}

fn snap(serial: u64, state: State, ms: u64) -> Snapshot {
    Snapshot { serial, state, ms }
}

fn done(seconds: u32) -> State {
    State::Done(Done {
        path: PathBuf::from("paste-voice-test.ogg"),
        seconds,
        waveform: (0..64).collect(),
    })
}

fn started(a: &mut GuiApp) -> u64 {
    let out = a.record_start(WA);
    assert_eq!(out, vec![rec_cmd("a", true)]);
    let cmds = a.take_record();
    let [Cmd::Start { serial, path }] = &cmds[..] else {
        panic!("{cmds:?}")
    };
    let name = path.to_string_lossy();
    assert!(
        name.starts_with("paste-voice-") && path.parent().is_none_or(|p| p.as_os_str().is_empty()),
        "a bare name in the folder the clipboard pictures use: {name}"
    );
    *serial
}

fn notice(a: &GuiApp) -> String {
    a.notice().expect("a notice").text.clone()
}

#[test]
fn the_microphone_shows_only_with_an_empty_box_on_a_network_that_can() {
    let mut a = app();
    assert!(a.mic_offer(WA));
    a.draft_edited(WA, "h");
    assert!(!a.mic_offer(WA), "text in the box: Send is shown");
    a.draft_edited(WA, "");
    assert!(a.mic_offer(WA));
    // Teams: the capability is off, so no button and no recording.
    a.set_active(Network::Teams);
    a.open_chat(Network::Teams, "a");
    assert!(!a.mic_offer(Network::Teams));
    assert!(a.record_start(Network::Teams).is_empty());
    assert!(a.take_record().is_empty());
    // No chat open on WhatsApp: nothing to record into.
    let mut c = GuiApp::new(
        Arc::new(Settings::default()),
        None,
        Arc::new(NoNotifier),
        T0,
    );
    c.handle_event(Event::Capabilities {
        network: WA,
        caps: Capabilities::all(),
    });
    assert!(!c.mic_offer(WA));
}

#[test]
fn a_reply_or_files_waiting_in_the_box_hide_the_microphone() {
    let mut a = app();
    a.ns_mut(WA).targets.insert(
        "a".into(),
        super::message::Target::Edit {
            message_id: "m".into(),
            original: "x".into(),
            saved: String::new(),
        },
    );
    assert!(!a.mic_offer(WA));
    a.ns_mut(WA).targets.clear();
    assert!(a.mic_offer(WA));
}

#[test]
fn starting_tells_the_chat_and_shows_the_strip_with_the_time() {
    let mut a = app();
    let serial = started(&mut a);
    assert_eq!(a.recording_view().unwrap().clock, "0:00");
    assert!(!a.mic_offer(WA), "no second note while one is made");
    assert!(a.record_start(WA).is_empty());
    assert!(a.take_record().is_empty());
    assert!(a.record_waiting());
    a.record_snapshot(&snap(serial, State::Recording, 7_400));
    assert_eq!(a.recording_view().unwrap().clock, "0:07");
    // An answer about an earlier note is not this one's.
    a.record_snapshot(&snap(serial + 5, State::Recording, 59_000));
    assert_eq!(a.recording_view().unwrap().clock, "0:07");
}

#[test]
fn recording_is_said_again_every_five_seconds_while_it_goes_on() {
    let mut a = app();
    let serial = started(&mut a);
    a.tick(T0 + 4_000);
    assert!(a
        .record_snapshot(&snap(serial, State::Recording, 4_000))
        .is_empty());
    a.tick(T0 + 5_000);
    assert_eq!(
        a.record_snapshot(&snap(serial, State::Recording, 5_000)),
        vec![rec_cmd("a", true)]
    );
    a.tick(T0 + 6_000);
    assert!(a
        .record_snapshot(&snap(serial, State::Recording, 6_000))
        .is_empty());
}

#[test]
fn send_says_stopped_and_the_finished_note_goes_out_as_a_voice_note() {
    let mut a = app();
    let serial = started(&mut a);
    a.record_snapshot(&snap(serial, State::Recording, 6_900));
    let out = a.record_send();
    assert_eq!(out, vec![rec_cmd("a", false)]);
    assert_eq!(a.take_record(), vec![Cmd::Finish]);
    assert!(a.recording_view().is_none(), "the strip is gone");
    assert!(a.record_waiting(), "the note is still being finished");
    assert!(a.record_send().is_empty(), "Send twice sends once");
    assert!(a.record_cancel().is_empty(), "nothing to cancel any more");

    let out = a.record_snapshot(&snap(serial, done(7), 6_900));
    let [(
        WA,
        Command::SendVoice {
            chat_id,
            client_id,
            path,
            seconds,
            waveform,
        },
    )] = &out[..]
    else {
        panic!("{out:?}")
    };
    assert_eq!((chat_id.as_str(), *seconds, waveform.len()), ("a", 7, 64));
    assert_eq!(path, &PathBuf::from("paste-voice-test.ogg"));
    assert!(!a.record_waiting());
    // The chat shows it at once, pending, as a voice note.
    let held = &a.ns(WA).data.messages["a"];
    let m = held.iter().find(|m| &m.id == client_id).unwrap();
    assert_eq!((m.from_me, m.state.clone()), (true, MessageState::Pending));
    assert_eq!(m.attachments[0].kind, MediaKind::Audio);
    assert!(is_voice(&m.attachments[0]));
    // When the send is over the file goes, like a pasted picture.
    a.release_send(client_id);
    assert_eq!(a.take_trash(), vec![PathBuf::from("paste-voice-test.ogg")]);
    // A later answer for the same note does nothing.
    assert!(a.record_snapshot(&snap(serial, done(7), 6_900)).is_empty());
}

#[test]
fn cancel_drops_the_note_and_says_stopped() {
    let mut a = app();
    started(&mut a);
    let out = a.record_cancel();
    assert_eq!(out, vec![rec_cmd("a", false)]);
    assert_eq!(a.take_record(), vec![Cmd::Cancel]);
    assert!(a.recording_view().is_none());
    assert!(!a.record_waiting());
    assert!(a.mic_offer(WA), "the microphone is back");
    assert!(a.record_cancel().is_empty());
}

#[test]
fn leaving_the_chat_cancels_a_note_being_recorded() {
    // Another chat.
    let mut a = app();
    started(&mut a);
    let out = a.open_chat(WA, "b");
    assert!(out.contains(&rec_cmd("a", false)), "{out:?}");
    assert_eq!(a.take_record(), vec![Cmd::Cancel]);
    assert!(!a.record_waiting());
    // The other tab.
    let mut a = app();
    started(&mut a);
    a.set_active(Network::Teams);
    assert_eq!(a.take_rec_out(), vec![rec_cmd("a", false)]);
    assert_eq!(a.take_record(), vec![Cmd::Cancel]);
    assert!(a.take_rec_out().is_empty());
    // Settings.
    let mut a = app();
    started(&mut a);
    a.set_settings_open(true);
    assert_eq!(a.take_rec_out(), vec![rec_cmd("a", false)]);
    assert_eq!(a.take_record(), vec![Cmd::Cancel]);
    // A note already sent for finishing is not cancelled by leaving.
    let mut a = app();
    let serial = started(&mut a);
    a.record_send();
    a.take_record();
    a.open_chat(WA, "b");
    assert!(a.take_record().is_empty());
    let pin = a.pin_epoch;
    let out = a.record_snapshot(&snap(serial, done(3), 3_000));
    assert!(
        matches!(&out[..], [(WA, Command::SendVoice { chat_id, .. })] if chat_id == "a"),
        "it still goes to the chat it was made for: {out:?}"
    );
    assert_eq!(a.pin_epoch, pin, "chat b on screen is not scrolled");
    // Signed out (or the session failed) while recording: the chat is gone from the screen.
    let mut a = app();
    started(&mut a);
    a.handle_event(Event::Status(WA, Status::NeedsLogin { reason: None }));
    assert_eq!(a.take_record(), vec![Cmd::Cancel]);
    assert!(!a.record_waiting());
}

#[test]
fn the_cap_shows_the_limit_and_waits_for_send() {
    let mut a = app();
    let serial = started(&mut a);
    let out = a.record_snapshot(&snap(serial, State::Capped, 600_000));
    assert_eq!(
        out,
        vec![rec_cmd("a", false)],
        "the microphone is off: so is recording"
    );
    assert_eq!(a.recording_view().unwrap().clock, "10:00 LIMIT");
    assert!(a.record_waiting());
    a.now_ms += 6_000;
    assert!(
        a.record_snapshot(&snap(serial, State::Capped, 600_000))
            .is_empty(),
        "not said again while it waits"
    );
    let out = a.record_send();
    assert!(out.is_empty(), "said once already");
    assert_eq!(a.take_record(), vec![Cmd::Finish]);
    let out = a.record_snapshot(&snap(serial, done(600), 600_000));
    assert!(matches!(
        &out[..],
        [(WA, Command::SendVoice { seconds: 600, .. })]
    ));
}

#[test]
fn a_microphone_that_fails_sends_nothing_and_says_why_in_one_notice() {
    let cases = [
        (Fail::Blocked, "MICROPHONE BLOCKED OR SILENT"),
        (Fail::NoDevice, "NO MICROPHONE"),
        (Fail::Lost, "MICROPHONE LOST"),
        (Fail::Short, "TOO SHORT"),
        (Fail::Write, "RECORDING FAILED"),
    ];
    for (why, word) in cases {
        let mut a = app();
        let serial = started(&mut a);
        let out = a.record_snapshot(&snap(serial, State::Failed(why.clone()), 0));
        assert_eq!(out, vec![rec_cmd("a", false)], "{why:?}: only the stop");
        assert!(notice(&a).starts_with(word), "{why:?}: {}", notice(&a));
        assert!(a.recording_view().is_none());
        assert!(!a.record_waiting());
        assert!(a.mic_offer(WA));
    }
    // Silence found while finishing: the stop went out with Send, so only the notice follows.
    let mut a = app();
    let serial = started(&mut a);
    a.record_send();
    a.take_record();
    let out = a.record_snapshot(&snap(serial, State::Failed(Fail::Silent), 2_000));
    assert!(out.is_empty(), "{out:?}");
    assert!(notice(&a).starts_with("MICROPHONE BLOCKED OR SILENT"));
    assert!(a.ns(WA).data.messages.get("a").is_none_or(Vec::is_empty));
}

#[test]
fn with_send_typing_off_nothing_is_said_to_the_chat() {
    let mut s = Settings::default();
    s.whatsapp.send_typing = false;
    let mut a = app_with(s);
    let serial = {
        assert!(a.record_start(WA).is_empty());
        let cmds = a.take_record();
        let [Cmd::Start { serial, .. }] = &cmds[..] else {
            panic!("{cmds:?}")
        };
        *serial
    };
    a.tick(T0 + 6_000);
    assert!(a
        .record_snapshot(&snap(serial, State::Recording, 6_000))
        .is_empty());
    assert!(a.record_send().is_empty());
    assert_eq!(a.take_record(), vec![Cmd::Finish]);
}

#[test]
fn a_note_that_finishes_before_send_was_pressed_is_not_sent() {
    let mut a = app();
    let serial = started(&mut a);
    // Not a state a recorder gives, but the app must not send on it.
    assert!(a.record_snapshot(&snap(serial, done(3), 3_000)).is_empty());
    assert!(a.record_waiting());
}
