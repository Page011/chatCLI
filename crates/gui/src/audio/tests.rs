//! Decoding, seeking, speed and the engine, all on fixtures and the null output: no test here
//! opens a sound device or makes a sound.

use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ogg::writing::PacketWriteEndInfo;
use ogg::PacketWriter;
use ropus::{Application, Bitrate, Channels, Encoder};

use super::decode::{decode_opus, is_opus_ogg, Pcm, OPUS_RATE};
use super::output::Null;
use super::player::{Cmd, Engine, Fail, State};
use super::track::{Shared, Track};
use super::{clock, next_speed, speed_word};

const FRAME: usize = 960;
const SERIAL: u32 = 0x5EED_0001;
const TONE_HZ: f64 = 440.0;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("audio")
        .join(name)
}

/// A scratch folder for files a test makes.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("chatcli-gui-audio-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sine(rate: u32, samples: usize, hz: f64) -> Vec<i16> {
    (0..samples)
        .map(|i| {
            let t = i as f64 / f64::from(rate);
            (0.4 * (2.0 * std::f64::consts::PI * hz * t).sin() * 32767.0) as i16
        })
        .collect()
}

/// The pitch of a tone, from how often it crosses zero.
fn pitch_hz(samples: &[f32], rate: u32) -> f64 {
    let crossings = samples
        .windows(2)
        .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
        .count();
    crossings as f64 / 2.0 / (samples.len() as f64 / f64::from(rate))
}

fn open(name: &str, speed: u8) -> (Track, Arc<Shared>) {
    let shared = Shared::new(speed);
    let track = Track::open(&fixture(name), shared.clone()).unwrap_or_else(|e| {
        panic!("{name}: {e:?}");
    });
    (track, shared)
}

fn secs(samples: usize, track: &Track) -> f64 {
    use rodio::Source;
    samples as f64 / (f64::from(track.sample_rate().get()) * f64::from(track.channels().get()))
}

/// Opus in OGG the way a recorder writes it: the pre-skip in the header, the end trimmed by the
/// last granule position.
fn encode_ogg_opus(pcm: &[i16], bitrate: u32) -> Vec<u8> {
    let mut enc = Encoder::builder(OPUS_RATE, Channels::Mono, Application::Voip)
        .bitrate(Bitrate::Bits(bitrate))
        .complexity(10)
        .build()
        .unwrap();
    let pre_skip = enc.lookahead() as u16;
    let mut head = b"OpusHead".to_vec();
    head.extend_from_slice(&[1, 1]);
    head.extend_from_slice(&pre_skip.to_le_bytes());
    head.extend_from_slice(&OPUS_RATE.to_le_bytes());
    head.extend_from_slice(&[0, 0, 0]);
    let mut tags = b"OpusTags".to_vec();
    let vendor = b"fixture";
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0u32.to_le_bytes());
    let mut bytes: Vec<u8> = Vec::new();
    {
        let mut w = PacketWriter::new(BufWriter::new(&mut bytes));
        w.write_packet(head, SERIAL, PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        w.write_packet(tags, SERIAL, PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        // The encoder delays its output by the pre-skip: feed that many zeros after the sound
        // so none of it is cut off, and say in the last granule where the sound really ends.
        let mut padded = pcm.to_vec();
        padded.extend(std::iter::repeat_n(0, usize::from(pre_skip)));
        let frames = padded.len().div_ceil(FRAME);
        let mut frame = vec![0i16; FRAME];
        let mut out = vec![0u8; 1500];
        for i in 0..frames {
            let (a, b) = (i * FRAME, ((i + 1) * FRAME).min(padded.len()));
            frame.fill(0);
            frame[..b - a].copy_from_slice(&padded[a..b]);
            let n = enc.encode(&frame, &mut out).unwrap();
            let last = i == frames - 1;
            let granule = if last {
                pcm.len() + usize::from(pre_skip)
            } else {
                (i + 1) * FRAME
            };
            let end = if last {
                PacketWriteEndInfo::EndStream
            } else {
                PacketWriteEndInfo::NormalPacket
            };
            w.write_packet(out[..n].to_vec(), SERIAL, end, granule as u64)
                .unwrap();
        }
    }
    bytes
}

/// Remakes `tests/audio/tone_ropus.opus` (one second) and `demo_voice.opus` (twenty seconds, for
/// the demo): `cargo test -p chatcli-gui make_opus_fixture -- --ignored`.
#[test]
#[ignore = "writes fixture files"]
fn make_opus_fixture() {
    let one = encode_ogg_opus(&sine(OPUS_RATE, OPUS_RATE as usize, TONE_HZ), 24_000);
    std::fs::write(fixture("tone_ropus.opus"), one).unwrap();
    let twenty = encode_ogg_opus(&sine(OPUS_RATE, OPUS_RATE as usize * 20, TONE_HZ), 6_000);
    std::fs::write(fixture("demo_voice.opus"), twenty).unwrap();
}

#[test]
fn every_format_decodes_to_the_tone() {
    for name in [
        "tone.wav",
        "tone.flac",
        "tone.mp3",
        "tone.m4a",
        "tone_vorbis.ogg",
    ] {
        let (mut track, _) = open(name, 10);
        assert!(!track.is_voice(), "{name} streams");
        let rate = {
            use rodio::Source;
            track.sample_rate().get()
        };
        let all: Vec<f32> = track.by_ref().collect();
        let seconds = secs(all.len(), &track);
        assert!(
            (0.9..1.2).contains(&seconds),
            "{name}: {seconds} s of sound"
        );
        // The middle half, away from the ends of a lossy file.
        let mid = &all[all.len() / 4..all.len() * 3 / 4];
        let hz = pitch_hz(mid, rate);
        assert!((hz - TONE_HZ).abs() < 12.0, "{name}: {hz} Hz");
    }
}

#[test]
fn opus_from_two_encoders_decodes_to_the_tone() {
    // tone_libopus.opus is libopus's; tone_ropus.opus is ropus's own.
    for name in ["tone_libopus.opus", "tone_ropus.opus"] {
        assert!(is_opus_ogg(&fixture(name)), "{name} is Opus in OGG");
        let pcm = decode_opus(&fixture(name)).unwrap();
        assert_eq!(pcm.rate, OPUS_RATE);
        assert!(
            pcm.samples.len().abs_diff(OPUS_RATE as usize) < 480,
            "{name}: {} samples",
            pcm.samples.len()
        );
        let f: Vec<f32> = pcm.samples.iter().map(|s| f32::from(*s)).collect();
        let hz = pitch_hz(&f[f.len() / 4..f.len() * 3 / 4], OPUS_RATE);
        assert!((hz - TONE_HZ).abs() < 6.0, "{name}: {hz} Hz");
    }
    assert!(
        !is_opus_ogg(&fixture("tone_vorbis.ogg")),
        "Vorbis is not Opus"
    );
    assert!(!is_opus_ogg(&fixture("tone.wav")));
}

#[test]
fn an_opus_round_trip_keeps_the_exact_sample_count() {
    let dir = scratch("roundtrip");
    // Lengths either side of a frame, and a few frames: the end of every one must survive.
    for len in [1usize, 959, 960, 961, 4800, 48_123] {
        let pcm = sine(OPUS_RATE, len, TONE_HZ);
        let path = dir.join(format!("{len}.opus"));
        std::fs::write(&path, encode_ogg_opus(&pcm, 24_000)).unwrap();
        let back = decode_opus(&path).unwrap();
        assert_eq!(back.samples.len(), len, "{len} samples in, same out");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_that_is_not_audio_is_refused() {
    let dir = scratch("bad");
    let junk = dir.join("junk.mp3");
    std::fs::write(&junk, b"this is not an mp3 at all, nor anything else").unwrap();
    assert!(Track::open(&junk, Shared::new(10)).is_err());
    // An Opus header with nothing behind it.
    let cut = dir.join("cut.opus");
    let whole = std::fs::read(fixture("tone_ropus.opus")).unwrap();
    std::fs::write(&cut, &whole[..40]).unwrap();
    assert!(Track::open(&cut, Shared::new(10)).is_err());
    assert!(Track::open(&dir.join("none.wav"), Shared::new(10)).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// What is left to play after a seek to `target_ms`, in ms, against the whole file's length.
fn after_seek(name: &str, target_ms: u64) -> (f64, f64, u64) {
    let (mut whole, _) = open(name, 10);
    let total = secs(whole.by_ref().count(), &whole) * 1000.0;
    let (mut track, shared) = open(name, 10);
    shared.seek(target_ms);
    let shown = shared.pos_ms();
    let left = secs(track.by_ref().count(), &track) * 1000.0;
    (total, left, shown)
}

#[test]
fn a_seek_lands_within_fifty_milliseconds_in_every_format() {
    for name in [
        "tone.wav",
        "tone.flac",
        "tone.mp3",
        "tone.m4a",
        "tone_vorbis.ogg",
        "tone_libopus.opus",
        "tone_ropus.opus",
    ] {
        let (total, left, shown) = after_seek(name, 500);
        let want = total - 500.0;
        assert!(
            (left - want).abs() <= 50.0,
            "{name}: {left} ms left, wanted {want}"
        );
        assert_eq!(shown, 500, "{name}: the window shows the new place at once");
    }
}

#[test]
fn a_seek_in_the_middle_of_playing_counts_from_there() {
    let (mut track, shared) = open("tone.flac", 10);
    for _ in 0..1000 {
        track.next();
    }
    shared.seek(700);
    // The track looks at its controls every 10 ms of sound.
    for _ in 0..200 {
        track.next();
    }
    let at = shared.pos_ms();
    assert!((700..760).contains(&at), "position {at}");
    shared.seek(10_000);
    assert!(
        track.by_ref().count() < 100,
        "past the end plays to the end"
    );
    assert!(shared.ended());
}

fn voice(seconds: usize, speed: u8) -> (Track, Arc<Shared>) {
    let shared = Shared::new(speed);
    let pcm = Pcm {
        rate: OPUS_RATE,
        samples: sine(OPUS_RATE, OPUS_RATE as usize * seconds, TONE_HZ),
    };
    (Track::voice(pcm, shared.clone()), shared)
}

#[test]
fn a_faster_note_is_shorter_by_the_speed_and_keeps_its_pitch() {
    for (speed, factor) in [(10u8, 1.0f64), (15, 1.5), (20, 2.0)] {
        let (track, _) = voice(10, speed);
        let all: Vec<f32> = track.collect();
        let seconds = all.len() as f64 / f64::from(OPUS_RATE);
        let want = 10.0 / factor;
        assert!(
            (seconds - want).abs() / want < 0.02,
            "{speed}: {seconds} s, wanted {want}"
        );
        let hz = pitch_hz(&all[all.len() / 4..all.len() * 3 / 4], OPUS_RATE);
        assert!((hz - TONE_HZ).abs() < 6.0, "{speed}: {hz} Hz");
    }
}

#[test]
fn changing_speed_and_seeking_a_stretched_note_keep_the_place() {
    let (mut track, shared) = voice(10, 10);
    // Two seconds at normal speed, then 1.5x.
    for _ in 0..OPUS_RATE * 2 {
        track.next();
    }
    shared.set_speed(15);
    for _ in 0..OPUS_RATE / 10 {
        track.next();
    }
    let at = shared.pos_ms();
    assert!(
        (2000..2300).contains(&at),
        "the place carries over the change: {at} ms"
    );
    // A seek resets the stretch: from 5 s at 1.5x, 5 s of note is 3.33 s of sound.
    shared.seek(5000);
    let rest = track.count() as f64 / f64::from(OPUS_RATE);
    assert!((rest - 5.0 / 1.5).abs() < 0.15, "{rest} s");
}

fn engine() -> (
    Engine,
    Arc<AtomicUsize>,
    Arc<std::sync::atomic::AtomicBool>,
    Arc<AtomicUsize>,
) {
    let held = Arc::new(AtomicUsize::new(0));
    let lost = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let opened = Arc::new(AtomicUsize::new(0));
    let (h, l, o) = (held.clone(), lost.clone(), opened.clone());
    let e = Engine::new(Box::new(move || {
        o.fetch_add(1, Ordering::AcqRel);
        Ok(Box::new(Null::probed(h.clone(), l.clone())) as Box<dyn super::output::Output>)
    }));
    (e, held, lost, opened)
}

fn play(e: &mut Engine, serial: u64, name: &str) {
    e.handle(Cmd::Play {
        serial,
        path: fixture(name),
        speed: 10,
    });
}

#[test]
fn the_engine_plays_pauses_seeks_ends_and_lets_go() {
    let (mut e, held, _, _) = engine();
    play(&mut e, 7, "tone_ropus.opus");
    assert_eq!(e.snapshot().state, State::Playing);
    assert_eq!((e.snapshot().serial, e.snapshot().voice), (7, true));
    assert_eq!(e.snapshot().len_ms, 1000);
    assert_eq!(held.load(Ordering::Acquire), 1);

    e.step(Duration::from_millis(300));
    let at = e.snapshot().pos_ms;
    assert!((270..=330).contains(&at), "after 300 ms: {at}");

    e.handle(Cmd::Pause);
    assert_eq!(e.snapshot().state, State::Paused);
    e.step(Duration::from_millis(300));
    assert_eq!(e.snapshot().pos_ms, at, "a paused note does not move");
    e.handle(Cmd::Resume);
    assert_eq!(e.snapshot().state, State::Playing);

    e.handle(Cmd::Seek(800));
    assert_eq!(e.snapshot().pos_ms, 800);
    e.step(Duration::from_millis(100));
    let at = e.snapshot().pos_ms;
    assert!((880..=920).contains(&at), "800 + 100: {at}");

    e.step(Duration::from_millis(500));
    assert_eq!(e.snapshot().state, State::Ended);
    assert_eq!(e.snapshot().pos_ms, 1000);
    assert_eq!(
        held.load(Ordering::Acquire),
        0,
        "the note is let go at its end"
    );
    assert!(!e.busy());
}

#[test]
fn playing_another_stops_the_first_and_stop_lets_go() {
    let (mut e, held, _, opened) = engine();
    play(&mut e, 1, "tone.wav");
    e.step(Duration::from_millis(100));
    play(&mut e, 2, "tone.flac");
    assert_eq!(
        e.snapshot().serial,
        2,
        "the answer is about the second play"
    );
    assert_eq!(held.load(Ordering::Acquire), 1, "one thing plays at a time");
    assert_eq!(opened.load(Ordering::Acquire), 2);
    e.handle(Cmd::Stop);
    assert_eq!(e.snapshot().state, State::Idle);
    assert_eq!(
        held.load(Ordering::Acquire),
        0,
        "only the playing item is held"
    );
}

#[test]
fn speed_changes_only_a_voice_note() {
    let (mut e, _, _, _) = engine();
    play(&mut e, 1, "tone_ropus.opus");
    e.handle(Cmd::Speed(20));
    assert_eq!(e.snapshot().speed, 20);
    play(&mut e, 2, "tone.mp3");
    e.handle(Cmd::Speed(20));
    assert_eq!((e.snapshot().speed, e.snapshot().voice), (10, false));
}

#[test]
fn a_file_that_cannot_be_decoded_fails_without_opening_a_device() {
    let dir = scratch("engine-bad");
    let junk = dir.join("junk.m4a");
    std::fs::write(&junk, b"not audio").unwrap();
    let (mut e, held, _, opened) = engine();
    e.handle(Cmd::Play {
        serial: 3,
        path: junk,
        speed: 10,
    });
    assert_eq!(e.snapshot().state, State::Failed(Fail::Decode));
    assert_eq!(e.snapshot().serial, 3);
    assert_eq!(
        opened.load(Ordering::Acquire),
        0,
        "no device for a bad file"
    );
    assert_eq!(held.load(Ordering::Acquire), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn no_device_is_a_plain_message_and_a_lost_device_stops_the_note() {
    let mut e = Engine::new(Box::new(|| {
        Err("NO AUDIO DEVICE - connect speakers or headphones".to_string())
    }));
    play(&mut e, 1, "tone.wav");
    assert_eq!(
        e.snapshot().state,
        State::Failed(Fail::NoDevice(
            "NO AUDIO DEVICE - connect speakers or headphones".to_string()
        ))
    );
    assert!(!e.busy());

    let (mut e, held, lost, _) = engine();
    play(&mut e, 1, "tone.wav");
    e.step(Duration::from_millis(100));
    lost.store(true, Ordering::Release);
    e.step(Duration::from_millis(100));
    assert_eq!(e.snapshot().state, State::Failed(Fail::Lost));
    assert_eq!(held.load(Ordering::Acquire), 0);
}

#[test]
fn the_thread_plays_a_note_through_the_null_output() {
    use super::player::Player;
    let player = Player::spawn(Null::factory());
    player.send(Cmd::Play {
        serial: 9,
        path: fixture("tone_ropus.opus"),
        speed: 20,
    });
    // At 2x a one second note ends in half a second of real time.
    let mut state = State::Idle;
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(20));
        let s = player.snapshot();
        if s.serial == 9 && matches!(s.state, State::Ended) {
            state = s.state;
            break;
        }
    }
    assert_eq!(state, State::Ended);
}

#[test]
fn the_thread_answers_only_once_it_has_taken_every_order() {
    use super::player::Player;
    let player = Player::spawn(Null::factory());
    player.send(Cmd::Play {
        serial: 4,
        path: fixture("tone_ropus.opus"),
        speed: 10,
    });
    player.send(Cmd::Pause);
    // Whatever was written before the pause was taken is never handed out. (Up to 5 s: the
    // thread decodes the note first, and a full test run keeps every core busy.)
    let mut seen = None;
    for _ in 0..1000 {
        if let Some(s) = player.current() {
            seen = Some(s);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let s = seen.expect("an answer");
    assert_eq!((s.serial, s.taken), (4, 2));
    assert_eq!(s.state, State::Paused);
}

#[test]
fn a_note_started_after_a_long_wait_starts_at_its_beginning() {
    use super::player::Player;
    let player = Player::spawn(Null::factory());
    let wait = |player: &Player, serial: u64, done: fn(&State) -> bool| {
        for _ in 0..1000 {
            let s = player.snapshot();
            if s.serial == serial && done(&s.state) {
                return s;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no answer for {serial}: {:?}", player.snapshot());
    };
    // A one second note at 2x ends in half a second, then the thread waits with nothing to do.
    player.send(Cmd::Play {
        serial: 1,
        path: fixture("tone_ropus.opus"),
        speed: 20,
    });
    wait(&player, 1, |s| *s == State::Ended);
    std::thread::sleep(Duration::from_millis(1500));
    // The wait is longer than the next note (one second at 1x): it must not be played through
    // at once.
    player.send(Cmd::Play {
        serial: 2,
        path: fixture("tone_ropus.opus"),
        speed: 10,
    });
    let first = wait(&player, 2, |_| true);
    assert_eq!(first.state, State::Playing, "{first:?}");
}

#[test]
fn speeds_cycle_and_clocks_read() {
    assert_eq!(next_speed(10), 15);
    assert_eq!(next_speed(15), 20);
    assert_eq!(next_speed(20), 10);
    assert_eq!(next_speed(7), 10, "an unknown speed starts the round again");
    assert_eq!(speed_word(15), "1.5x");
    assert_eq!(clock(7_400), "0:07");
    assert_eq!(clock(750_000), "12:30");
    assert_eq!(clock(3_723_000), "1:02:03");
}
