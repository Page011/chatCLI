//! Recording and encoding a voice note, on generated input: no test here opens a microphone.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ogg::PacketReader;

use super::decode::{decode_opus, decode_opus_within, is_opus_ogg, Refused, PCM_MAX_SECS};
use super::encode::{seconds_of, Resampler, VoiceWriter, BARS, RATE};
use super::input::{Factory, Input, Lost, OpenError, Tone};
use super::record::{Cmd, Done, Engine, Fail, Recorder, State, CAP_SECS};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("chatcli-gui-rec-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sine(samples: usize, amp: f64) -> Vec<i16> {
    (0..samples)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            (amp * (2.0 * std::f64::consts::PI * 440.0 * t).sin() * 32767.0) as i16
        })
        .collect()
}

fn rms(s: &[i16]) -> f64 {
    (s.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / s.len() as f64).sqrt()
}

/// Encodes `pcm` in chunks of `chunk` samples and returns the file's bytes and the note.
fn encode(pcm: &[i16], chunk: usize) -> (Vec<u8>, super::encode::Note) {
    let mut w = VoiceWriter::new(Vec::new()).unwrap();
    for part in pcm.chunks(chunk) {
        w.push(part).unwrap();
    }
    w.finish().unwrap()
}

// ---- the encoder ----

#[test]
fn a_three_second_tone_comes_back_with_exactly_its_samples() {
    let dir = scratch("tone");
    let pcm = sine(3 * RATE as usize, 0.4);
    // Chunks that never line up with a frame.
    let (bytes, note) = encode(&pcm, 1000);
    assert_eq!((note.samples, note.seconds), (144_000, 3));
    let path = dir.join("note.ogg");
    std::fs::write(&path, &bytes).unwrap();
    assert!(is_opus_ogg(&path));
    let back = decode_opus(&path).unwrap();
    assert_eq!(back.rate, RATE);
    assert_eq!(back.samples.len(), pcm.len());
    // Neither end is cut: the tone is still there in the first and the last 50 ms.
    let (first, last) = (
        &back.samples[..2400],
        &back.samples[back.samples.len() - 2400..],
    );
    let want = rms(&pcm[..2400]);
    assert!(rms(first) > want * 0.5, "start {} of {want}", rms(first));
    assert!(rms(last) > want * 0.5, "end {} of {want}", rms(last));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn every_length_decodes_to_its_own_sample_count() {
    let dir = scratch("lengths");
    for n in [1usize, 959, 960, 961, 4_800, 48_000, 100_003] {
        let pcm = sine(n, 0.3);
        let (bytes, note) = encode(&pcm, 777);
        assert_eq!(note.samples, n as u64);
        let path = dir.join(format!("n{n}.ogg"));
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(decode_opus(&path).unwrap().samples.len(), n, "{n} samples");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_headers_and_the_last_page_say_what_the_note_is() {
    let pcm = sine(RATE as usize, 0.4);
    let (bytes, _) = encode(&pcm, 960);
    let mut r = PacketReader::new(std::io::Cursor::new(bytes));
    let head = r.read_packet().unwrap().unwrap();
    assert_eq!(&head.data[..8], b"OpusHead");
    assert_eq!((head.data[8], head.data[9]), (1, 1), "version 1, mono");
    let pre_skip = u64::from(u16::from_le_bytes([head.data[10], head.data[11]]));
    assert_eq!(pre_skip, 312, "the encoder's lookahead");
    assert_eq!(
        u32::from_le_bytes(head.data[12..16].try_into().unwrap()),
        RATE
    );
    assert_eq!(head.data[18], 0, "mapping family 0");
    assert!(head.last_in_page(), "the head is alone on its page");
    let tags = r.read_packet().unwrap().unwrap();
    assert_eq!(&tags.data[..8], b"OpusTags");
    assert!(tags.last_in_page());
    let mut last = None;
    let mut packets = 0;
    while let Some(p) = r.read_packet().unwrap() {
        packets += 1;
        last = Some(p);
    }
    let last = last.unwrap();
    assert!(last.last_in_stream());
    assert_eq!(last.absgp_page(), u64::from(RATE) + pre_skip);
    // One second is 50 frames, and the lookahead needs one more.
    assert_eq!(packets, 51);
}

#[test]
fn a_note_is_whole_seconds_rounded_and_never_zero() {
    assert_eq!(seconds_of(1), 1);
    assert_eq!(seconds_of(u64::from(RATE) / 2 - 1), 1);
    assert_eq!(seconds_of(u64::from(RATE) * 3), 3);
    assert_eq!(seconds_of(u64::from(RATE) * 3 + u64::from(RATE) / 2), 4);
    assert_eq!(seconds_of(u64::from(RATE) * 600), 600);
}

#[test]
fn an_empty_note_is_an_error() {
    let w = VoiceWriter::new(Vec::new()).unwrap();
    assert!(w.finish().is_err());
}

// ---- the waveform ----

#[test]
fn the_waveform_is_64_bytes_with_the_loudest_at_100() {
    // Louder every half second.
    let mut pcm = Vec::new();
    for k in 1..=6 {
        pcm.extend(sine(RATE as usize / 2, 0.05 * f64::from(k)));
    }
    let (_, note) = encode(&pcm, 960);
    assert_eq!(note.waveform.len(), BARS);
    assert_eq!(*note.waveform.iter().max().unwrap(), 100);
    assert!(note.waveform.iter().all(|b| *b <= 100));
    let (a, b) = (note.waveform[2], note.waveform[61]);
    assert!(a < 40 && b > 90, "quiet start {a}, loud end {b}");
    assert!(
        note.waveform.windows(2).all(|w| w[0] <= w[1] + 2),
        "{:?}",
        note.waveform
    );
}

#[test]
fn a_very_short_note_still_has_64_bars() {
    let (_, note) = encode(&sine(500, 0.3), 500);
    assert_eq!(note.waveform.len(), BARS);
    assert_eq!(*note.waveform.iter().max().unwrap(), 100);
}

#[test]
fn silence_has_a_flat_waveform_and_no_peak() {
    let (_, note) = encode(&vec![0i16; RATE as usize], 960);
    assert_eq!(note.waveform, vec![0u8; BARS]);
    assert_eq!(note.peak, 0);
    let (_, tone) = encode(&sine(RATE as usize, 0.5), 960);
    assert!(tone.peak > 10_000);
}

// ---- mixing and resampling ----

#[test]
fn a_cd_rate_stereo_input_becomes_48k_mono_of_the_same_length_and_pitch() {
    let rate = 44_100u32;
    let one_sec: Vec<f32> = (0..rate as usize)
        .flat_map(|i| {
            let s = (2.0 * std::f32::consts::PI * 220.0 * i as f32 / rate as f32).sin() * 0.5;
            [s, s]
        })
        .collect();
    let mut r = Resampler::new(rate, 2);
    let mut out = Vec::new();
    // An odd chunk size splits frames across calls.
    for part in one_sec.chunks(1001) {
        r.push(part, &mut out);
    }
    assert!(
        (i64::from(RATE) - out.len() as i64).abs() <= 2,
        "{} samples",
        out.len()
    );
    let crossings = out.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
    let hz = crossings as f64 / 2.0 / (out.len() as f64 / f64::from(RATE));
    assert!((hz - 220.0).abs() < 3.0, "{hz} Hz");
    assert!(rms(&out) > 0.3 * 32767.0 * 0.5);
}

#[test]
fn a_48k_mono_input_passes_through_unchanged() {
    let mut r = Resampler::new(RATE, 1);
    let mut out = Vec::new();
    r.push(&[0.0, 0.5, -0.5], &mut out);
    assert_eq!(out, vec![0, 16384, -16384]);
}

// ---- the engine, on a fake input ----

/// An input that gives `frames` frames of a tone (or zeros) per read.
struct Script {
    rate: u32,
    channels: u16,
    frames: usize,
    zeros: bool,
    /// Fails on this read.
    lost_at: Option<usize>,
    reads: usize,
    at: u64,
    live: Arc<AtomicUsize>,
}

impl Script {
    fn new(frames: usize, live: &Arc<AtomicUsize>) -> Script {
        live.fetch_add(1, Ordering::AcqRel);
        Script {
            rate: RATE,
            channels: 1,
            frames,
            zeros: false,
            lost_at: None,
            reads: 0,
            at: 0,
            live: live.clone(),
        }
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Input for Script {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<(), Lost> {
        self.reads += 1;
        if self.lost_at == Some(self.reads) {
            return Err(Lost);
        }
        for _ in 0..self.frames {
            let t = self.at as f32 / self.rate as f32;
            let s = if self.zeros {
                0.0
            } else {
                0.3 * (2.0 * std::f32::consts::PI * 220.0 * t).sin()
            };
            for _ in 0..self.channels {
                out.push(s);
            }
            self.at += 1;
        }
        Ok(())
    }
}

fn factory(make: impl Fn() -> Script + Send + 'static) -> Factory {
    Box::new(move || Ok(Box::new(make()) as Box<dyn Input>))
}

fn start(e: &mut Engine, dir: &std::path::Path) -> PathBuf {
    let path = dir.join("rec.ogg");
    e.handle(Cmd::Start {
        serial: 7,
        path: path.clone(),
    });
    path
}

#[test]
fn a_recording_finishes_as_a_note_that_decodes_to_its_length() {
    let dir = scratch("engine");
    let live = Arc::new(AtomicUsize::new(0));
    let l = live.clone();
    let mut e = Engine::new(factory(move || Script::new(4800, &l)));
    let path = start(&mut e, &dir);
    assert_eq!(e.snapshot().state, State::Recording);
    assert!(e.busy());
    for _ in 0..19 {
        e.step();
    }
    assert_eq!((e.snapshot().ms, e.snapshot().serial), (1900, 7));
    // Send takes what the input has ready: the twentieth read.
    e.handle(Cmd::Finish);
    let State::Done(Done {
        path: done,
        seconds,
        waveform,
    }) = e.snapshot().state.clone()
    else {
        panic!("{:?}", e.snapshot());
    };
    assert_eq!((done, seconds, waveform.len()), (path.clone(), 2, BARS));
    assert!(!e.busy());
    assert_eq!(live.load(Ordering::Acquire), 0, "the input is let go");
    assert_eq!(decode_opus(&path).unwrap().samples.len(), 96_000);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_cap_stops_a_recording_and_waits_for_send_or_cancel() {
    // The real cap is the player's limit.
    assert_eq!(CAP_SECS, PCM_MAX_SECS);
    let dir = scratch("cap");
    let live = Arc::new(AtomicUsize::new(0));
    let l = live.clone();
    // A 2 s cap and a second of input per read: no slow encode of ten minutes.
    let mut e = Engine::with_cap(factory(move || Script::new(48_000, &l)), 2 * 48_000);
    let path = start(&mut e, &dir);
    e.step();
    assert_eq!(e.snapshot().state, State::Recording);
    e.step();
    assert_eq!(
        (e.snapshot().state.clone(), e.snapshot().ms),
        (State::Capped, 2000)
    );
    assert_eq!(
        live.load(Ordering::Acquire),
        0,
        "the microphone is let go at the cap"
    );
    e.step();
    e.step();
    assert_eq!(e.snapshot().ms, 2000, "nothing more is recorded");
    assert!(e.busy(), "it waits for Send or Cancel");
    e.handle(Cmd::Finish);
    assert!(matches!(
        e.snapshot().state,
        State::Done(Done { seconds: 2, .. })
    ));
    assert_eq!(decode_opus(&path).unwrap().samples.len(), 96_000);
    let _ = std::fs::remove_dir_all(dir);
}

/// A note of `samples` 48 kHz mono samples of a 440 Hz tone, written to `path`.
fn write_note(path: &std::path::Path, samples: usize) {
    let pcm: Vec<i16> = (0..samples)
        .map(|i| ((i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 8_000.0) as i16)
        .collect();
    let mut w = VoiceWriter::new(Vec::new()).unwrap();
    w.push(&pcm).unwrap();
    let (bytes, _) = w.finish().unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_note_of_exactly_the_cap_plays_and_one_sample_more_does_not() {
    let dir = scratch("full");
    // A cap of one second stands in for the ten minutes.
    let full = dir.join("full.opus");
    write_note(&full, 48_000);
    let pcm = decode_opus_within(&full, 1).expect("a full note plays");
    assert_eq!(pcm.samples.len(), 48_000);
    let over = dir.join("over.opus");
    write_note(&over, 48_001);
    assert_eq!(
        decode_opus_within(&over, 1).map(|p| p.samples.len()),
        Err(Refused::TooLong)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_header_gain_sets_the_volume() {
    use ogg::writing::PacketWriteEndInfo;
    use ogg::PacketWriter;
    let dir = scratch("gain");
    let plain = dir.join("plain.opus");
    write_note(&plain, 48_000);
    // The same note with -6 dB in its header (in 1/256 dB, little-endian at bytes 16 and 17).
    let quiet = dir.join("quiet.opus");
    {
        let mut reader = PacketReader::new(std::fs::File::open(&plain).unwrap());
        let mut writer = PacketWriter::new(std::fs::File::create(&quiet).unwrap());
        let mut first = true;
        while let Some(p) = reader.read_packet().unwrap() {
            let mut data = p.data.clone();
            if first {
                data[16..18].copy_from_slice(&(-1536i16).to_le_bytes());
                first = false;
            }
            let end = if p.last_in_stream() {
                PacketWriteEndInfo::EndStream
            } else if p.last_in_page() {
                PacketWriteEndInfo::EndPage
            } else {
                PacketWriteEndInfo::NormalPacket
            };
            writer
                .write_packet(data, p.stream_serial(), end, p.absgp_page())
                .unwrap();
        }
    }
    let peak = |path: &std::path::Path| {
        decode_opus(path)
            .unwrap()
            .samples
            .iter()
            .map(|s| i32::from(*s).abs())
            .max()
            .unwrap() as f32
    };
    let ratio = peak(&quiet) / peak(&plain);
    assert!((0.45..0.55).contains(&ratio), "-6 dB is half: {ratio}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cancel_deletes_the_file_and_lets_the_input_go() {
    let dir = scratch("cancel");
    let live = Arc::new(AtomicUsize::new(0));
    let l = live.clone();
    let mut e = Engine::new(factory(move || Script::new(4800, &l)));
    let path = start(&mut e, &dir);
    e.step();
    assert!(path.exists());
    e.handle(Cmd::Cancel);
    assert_eq!(e.snapshot().state, State::Idle);
    assert!(!path.exists());
    assert_eq!(live.load(Ordering::Acquire), 0);
    assert!(!e.busy());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_microphone_that_will_not_open_fails_with_the_reason_and_writes_nothing() {
    let dir = scratch("open");
    for (err, want) in [
        (OpenError::Blocked, Fail::Blocked),
        (OpenError::NoDevice, Fail::NoDevice),
    ] {
        let mut e = Engine::new(Box::new(move || Err(err.clone())));
        let path = start(&mut e, &dir);
        assert_eq!(e.snapshot().state, State::Failed(want));
        assert_eq!(e.snapshot().serial, 7);
        assert!(!path.exists());
        assert!(!e.busy());
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_recording_of_nothing_but_zeros_is_silent_and_nothing_is_kept() {
    let dir = scratch("zeros");
    let live = Arc::new(AtomicUsize::new(0));
    let l = live.clone();
    let mut e = Engine::new(factory(move || {
        let mut s = Script::new(4800, &l);
        s.zeros = true;
        s
    }));
    let path = start(&mut e, &dir);
    for _ in 0..10 {
        e.step();
    }
    assert_eq!(e.snapshot().state, State::Recording);
    e.handle(Cmd::Finish);
    assert_eq!(e.snapshot().state, State::Failed(Fail::Silent));
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn send_takes_what_the_input_already_has() {
    let dir = scratch("drain");
    let live = Arc::new(AtomicUsize::new(0));
    let l = live.clone();
    // Under half a second written, more than that waiting: Send comes before the next read.
    let mut e = Engine::new(factory(move || Script::new(20_000, &l)));
    let path = start(&mut e, &dir);
    e.step();
    e.handle(Cmd::Finish);
    assert!(
        matches!(e.snapshot().state, State::Done(_)),
        "{:?}",
        e.snapshot()
    );
    assert_eq!(decode_opus(&path).unwrap().samples.len(), 40_000);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_slip_under_half_a_second_is_not_a_note() {
    let dir = scratch("short");
    let live = Arc::new(AtomicUsize::new(0));
    let l = live.clone();
    let mut e = Engine::new(factory(move || Script::new(2400, &l)));
    let path = start(&mut e, &dir);
    e.step();
    e.handle(Cmd::Finish);
    assert_eq!(e.snapshot().state, State::Failed(Fail::Short));
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_input_that_goes_away_ends_the_recording_and_deletes_it() {
    let dir = scratch("lost");
    let live = Arc::new(AtomicUsize::new(0));
    let l = live.clone();
    let mut e = Engine::new(factory(move || {
        let mut s = Script::new(4800, &l);
        s.lost_at = Some(3);
        s
    }));
    let path = start(&mut e, &dir);
    for _ in 0..5 {
        e.step();
    }
    assert_eq!(e.snapshot().state, State::Failed(Fail::Lost));
    assert!(!path.exists());
    assert!(!e.busy());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_file_that_cannot_be_made_fails_as_a_write_error() {
    let dir = scratch("nowrite");
    let live = Arc::new(AtomicUsize::new(0));
    let l = live.clone();
    let mut e = Engine::new(factory(move || Script::new(4800, &l)));
    e.handle(Cmd::Start {
        serial: 1,
        path: dir.join("no-such-folder").join("rec.ogg"),
    });
    assert_eq!(e.snapshot().state, State::Failed(Fail::Write));
    assert_eq!(live.load(Ordering::Acquire), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_stereo_44k_input_is_mixed_and_resampled_into_the_note() {
    let dir = scratch("mix");
    let live = Arc::new(AtomicUsize::new(0));
    let l = live.clone();
    let mut e = Engine::new(factory(move || {
        let mut s = Script::new(4410, &l);
        s.rate = 44_100;
        s.channels = 2;
        s
    }));
    let path = start(&mut e, &dir);
    for _ in 0..9 {
        e.step();
    }
    // The tenth read comes with Send.
    e.handle(Cmd::Finish);
    assert!(matches!(e.snapshot().state, State::Done(_)));
    let samples = decode_opus(&path).unwrap().samples.len() as i64;
    assert!((samples - 48_000).abs() <= 2, "{samples}");
    let _ = std::fs::remove_dir_all(dir);
}

// ---- the thread ----

fn wait_for(rec: &Recorder, what: &str, ok: impl Fn(&super::record::Snapshot) -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if ok(&rec.snapshot()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{what}: {:?}", rec.snapshot());
}

#[test]
fn the_thread_records_the_demo_tone_and_hands_back_a_note() {
    let dir = scratch("thread");
    let rec = Recorder::spawn(Tone::factory());
    let path = dir.join("rec.ogg");
    rec.send(Cmd::Start {
        serial: 3,
        path: path.clone(),
    });
    wait_for(&rec, "recording", |s| s.serial == 3 && s.ms >= 600);
    rec.send(Cmd::Finish);
    wait_for(&rec, "done", |s| matches!(s.state, State::Done(_)));
    let samples = decode_opus(&path).unwrap().samples.len() as u64;
    assert!(samples >= 600 * 48, "{samples}");
    // A second note after the first, on the same thread; cancelled, it leaves nothing.
    let second = dir.join("second.ogg");
    rec.send(Cmd::Start {
        serial: 4,
        path: second.clone(),
    });
    wait_for(&rec, "second", |s| s.serial == 4 && s.ms >= 100);
    rec.send(Cmd::Cancel);
    wait_for(&rec, "idle", |s| s.state == State::Idle);
    assert!(!second.exists());
    let _ = std::fs::remove_dir_all(dir);
}
