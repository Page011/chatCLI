//! The sample source the output pulls from. It owns what is playing, and it seeks and changes
//! speed on its own thread's say-so: the controls are atomics in `Shared`, read every few
//! hundred samples, so the output never has to be asked (a paused output stops pulling, and a
//! seek order waits there until it plays again).

use std::fs::File;
use std::num::{NonZeroU16, NonZeroU32};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rodio::Source;
use wsola::TimeStretch;

use super::decode::{self, Opened, Pcm, Refused};

/// The track looks at its controls and publishes its position this many times a second.
const POLLS_PER_SEC: u32 = 100;
/// Input fed to the time-stretch at a time (0.1 s at 48 kHz).
const FEED: usize = 4800;
const NONE: u64 = u64::MAX;

/// What the track and its owner share. The owner writes `seek` and `speed`; the track writes
/// `pos` and `ended`.
#[derive(Debug)]
pub struct Shared {
    /// Where to seek to, in ms of the note; `NONE` when no order waits.
    seek: AtomicU64,
    /// 10, 15 or 20: tenths of normal speed. Only a voice note honours it.
    speed: AtomicU64,
    /// Where playback is, in ms of the note (not of the sped-up sound).
    pos: AtomicU64,
    ended: AtomicBool,
}

impl Shared {
    pub fn new(speed: u8) -> Arc<Shared> {
        Arc::new(Shared {
            seek: AtomicU64::new(NONE),
            speed: AtomicU64::new(u64::from(speed)),
            pos: AtomicU64::new(0),
            ended: AtomicBool::new(false),
        })
    }

    pub fn seek(&self, ms: u64) {
        self.seek.store(ms.min(NONE - 1), Ordering::Release);
        // The window shows the new place at once, not when the track next looks.
        self.pos.store(ms, Ordering::Release);
    }

    pub fn set_speed(&self, speed: u8) {
        self.speed.store(u64::from(speed), Ordering::Release);
    }

    pub fn pos_ms(&self) -> u64 {
        self.pos.load(Ordering::Acquire)
    }

    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }
}

enum Body {
    /// A voice note: the whole note, and the stretch that speeds it.
    Voice(Box<Voice>),
    /// Straight from the file.
    Stream(Box<dyn Source + Send>),
}

struct Voice {
    pcm: Pcm,
    /// Next input sample to read (speed 1x) or feed (stretched).
    at: usize,
    stretch: TimeStretch,
    /// Stretched output waiting to be played, and how much of it is.
    out: Vec<f32>,
    out_at: usize,
    scratch: Vec<f32>,
    /// All input has been fed and the stretch told so.
    drained: bool,
}

pub struct Track {
    shared: Arc<Shared>,
    body: Body,
    rate: NonZeroU32,
    channels: NonZeroU16,
    /// The note's length, when known.
    total: Option<Duration>,
    /// The speed in use (tenths), and the note position and frame count at the last seek or
    /// speed change: where playback is = `base_ms` + `frames` at that speed.
    speed: u64,
    base_ms: u64,
    frames: u64,
    countdown: u32,
    /// Samples between two looks at the controls.
    every: u32,
    /// Samples handed out since the last whole frame.
    in_frame: u16,
}

impl Track {
    /// A track for `path`, playing as `shared` orders. Fails the way `decode::open` does.
    pub fn open(path: &Path, shared: Arc<Shared>) -> Result<Track, Refused> {
        match decode::open(path)? {
            Opened::Voice(pcm) => Ok(Track::voice(pcm, shared)),
            Opened::Stream => {
                let f = File::open(path).map_err(|_| Refused::Unreadable)?;
                let d = rodio::Decoder::try_from(f).map_err(|_| Refused::Unreadable)?;
                Ok(Track::stream(d, shared))
            }
        }
    }

    pub fn voice(pcm: Pcm, shared: Arc<Shared>) -> Track {
        let rate = NonZeroU32::new(pcm.rate.max(1)).unwrap_or(NonZeroU32::MIN);
        let channels = NonZeroU16::MIN;
        let stretch = TimeStretch::new(rate, channels).expect("a mono stretch");
        let total = Some(Duration::from_millis(pcm.len_ms()));
        let speed = shared.speed.load(Ordering::Acquire);
        let every = (rate.get() / POLLS_PER_SEC).max(1);
        let mut t = Track {
            shared,
            body: Body::Voice(Box::new(Voice {
                stretch,
                out: Vec::new(),
                out_at: 0,
                scratch: Vec::new(),
                drained: false,
                at: 0,
                pcm,
            })),
            rate,
            channels,
            total,
            speed,
            base_ms: 0,
            frames: 0,
            countdown: 0,
            every,
            in_frame: 0,
        };
        t.set_tempo();
        t
    }

    pub fn stream<S: Source + Send + 'static>(source: S, shared: Arc<Shared>) -> Track {
        let (rate, channels, total) = (
            source.sample_rate(),
            source.channels(),
            source.total_duration(),
        );
        let every = (rate.get() * u32::from(channels.get()) / POLLS_PER_SEC).max(1);
        Track {
            shared,
            body: Body::Stream(Box::new(source)),
            rate,
            channels,
            total,
            // A file that streams plays at its own speed.
            speed: 10,
            base_ms: 0,
            frames: 0,
            countdown: 0,
            every,
            in_frame: 0,
        }
    }

    /// The note's length in ms, when the decoder knows it.
    pub fn len_ms(&self) -> Option<u64> {
        self.total.map(|d| d.as_millis() as u64)
    }

    /// True for a note that can change speed.
    pub fn is_voice(&self) -> bool {
        matches!(self.body, Body::Voice(_))
    }

    fn set_tempo(&mut self) {
        if let Body::Voice(v) = &mut self.body {
            v.stretch.set_tempo(self.speed as f32 / 10.0);
        }
    }

    /// Where playback is, in ms of the note.
    fn position_ms(&self) -> u64 {
        let played = self.frames * 1000 * self.speed / (10 * u64::from(self.rate.get()));
        self.base_ms + played
    }

    /// Moves to `ms` of the note and starts counting from there.
    fn jump(&mut self, ms: u64) {
        let ms = self.total.map_or(ms, |t| ms.min(t.as_millis() as u64));
        match &mut self.body {
            Body::Voice(v) => {
                v.at = usize::try_from(ms * u64::from(self.rate.get()) / 1000)
                    .unwrap_or(usize::MAX)
                    .min(v.pcm.samples.len());
                v.stretch.reset();
                v.stretch.set_tempo(self.speed as f32 / 10.0);
                v.out.clear();
                v.out_at = 0;
                v.drained = false;
            }
            Body::Stream(s) => {
                // A failed seek leaves the stream where it was: keep counting from there.
                if s.try_seek(Duration::from_millis(ms)).is_err() {
                    return;
                }
            }
        }
        self.base_ms = ms;
        self.frames = 0;
    }

    fn poll(&mut self) {
        let seek = self.shared.seek.swap(NONE, Ordering::AcqRel);
        if seek != NONE {
            self.jump(seek);
        }
        let speed = self.shared.speed.load(Ordering::Acquire);
        if speed != self.speed && matches!(self.body, Body::Voice(_)) {
            let here = self.position_ms();
            self.speed = speed;
            self.set_tempo();
            self.jump(here);
        }
        self.shared.pos.store(self.position_ms(), Ordering::Release);
    }

    fn finish(&mut self) {
        let end = self
            .total
            .map_or_else(|| self.position_ms(), |t| t.as_millis() as u64);
        self.shared.pos.store(end, Ordering::Release);
        self.shared.ended.store(true, Ordering::Release);
    }
}

impl Voice {
    /// Fills `out` with stretched sound. False when the note has no more.
    fn refill(&mut self) -> bool {
        let need = self.stretch.min_output_buff_size();
        if self.scratch.len() < need * 4 {
            self.scratch.resize(need * 4, 0.0);
        }
        loop {
            if let Ok(n) = self.stretch.pull(&mut self.scratch) {
                if n > 0 {
                    self.out.clear();
                    self.out.extend_from_slice(&self.scratch[..n]);
                    self.out_at = 0;
                    return true;
                }
            }
            if self.at >= self.pcm.samples.len() {
                if self.drained {
                    return false;
                }
                self.stretch.set_draining();
                self.drained = true;
                continue;
            }
            let end = (self.at + FEED).min(self.pcm.samples.len());
            let chunk: Vec<f32> = self.pcm.samples[self.at..end]
                .iter()
                .map(|s| f32::from(*s) / 32768.0)
                .collect();
            self.stretch.push(&chunk);
            self.at = end;
        }
    }

    fn next(&mut self, stretched: bool) -> Option<f32> {
        if !stretched {
            let s = *self.pcm.samples.get(self.at)?;
            self.at += 1;
            return Some(f32::from(s) / 32768.0);
        }
        if self.out_at >= self.out.len() && !self.refill() {
            return None;
        }
        let s = self.out[self.out_at];
        self.out_at += 1;
        Some(s)
    }
}

impl Iterator for Track {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.countdown == 0 {
            self.countdown = self.every;
            self.poll();
        }
        self.countdown -= 1;
        let sample = match &mut self.body {
            Body::Voice(v) => v.next(self.speed != 10),
            Body::Stream(s) => s.next(),
        };
        match sample {
            Some(s) => {
                self.in_frame += 1;
                if self.in_frame == self.channels.get() {
                    self.in_frame = 0;
                    self.frames += 1;
                }
                Some(s)
            }
            None => {
                if !self.shared.ended() {
                    self.finish();
                }
                None
            }
        }
    }
}

impl Source for Track {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> NonZeroU16 {
        self.channels
    }

    fn sample_rate(&self) -> NonZeroU32 {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.total
    }
}
