//! The seam to the microphone, the way `output` is the seam to the speakers. The recorder reads
//! from an `Input` its factory makes: the window's is `Mic` (rodio on the default input device),
//! everything else (every test, the demo and the screenshots) is `Tone` or a test's own fake,
//! which open no device.

use std::time::{Duration, Instant};

use rodio::microphone::{Microphone, MicrophoneBuilder};
use rodio::Source;

/// Why no input could be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The machine has no input device.
    NoDevice,
    /// There is one and it would not open: another app holds it, or the system blocks it.
    /// Windows reports a blocked microphone as a plain backend error, not a permission one.
    Blocked,
}

/// The input went away while recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lost;

/// Where a recording's samples come from. Lives on the recorder thread only.
pub trait Input {
    /// Samples per second per channel.
    fn rate(&self) -> u32;
    fn channels(&self) -> u16;
    /// Adds what has arrived since the last call to `out` (interleaved, -1 to 1). Never waits.
    fn read(&mut self, out: &mut Vec<f32>) -> Result<(), Lost>;
}

/// Makes the input when a recording starts.
pub type Factory = Box<dyn Fn() -> Result<Box<dyn Input>, OpenError> + Send>;

/// No sample for this long and the device is taken as gone: a working one delivers every few
/// milliseconds.
const SILENCE_LIMIT: Duration = Duration::from_secs(2);

/// The default input device through rodio.
pub struct Mic {
    mic: Microphone,
    rate: u32,
    channels: u16,
    quiet_since: Instant,
}

impl Mic {
    pub fn open() -> Result<Mic, OpenError> {
        let mic = MicrophoneBuilder::new()
            .default_device()
            // rodio does not export its error type, so the no-device case is read off its name.
            .map_err(|e| {
                if format!("{e:?}") == "NoDevice" {
                    OpenError::NoDevice
                } else {
                    OpenError::Blocked
                }
            })?
            .default_config()
            .map_err(|_| OpenError::Blocked)?
            .open_stream()
            .map_err(|_| OpenError::Blocked)?;
        Ok(Mic {
            rate: mic.sample_rate().get(),
            channels: mic.channels().get(),
            mic,
            quiet_since: Instant::now(),
        })
    }

    pub fn factory() -> Factory {
        Box::new(|| Mic::open().map(|m| Box::new(m) as Box<dyn Input>))
    }
}

impl Input for Mic {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<(), Lost> {
        // The source waits for a sample when there is none, so only what is ready is taken.
        // rodio's buffer holds 100 ms and the recorder drains it every 10 ms: only a thread held
        // up for longer than that loses sound (a bigger buffer would mean cpal directly).
        let ready = self.mic.size_hint().0;
        for _ in 0..ready {
            match self.mic.next() {
                Some(s) => out.push(s),
                None => return Err(Lost),
            }
        }
        if ready > 0 {
            self.quiet_since = Instant::now();
            Ok(())
        } else if self.quiet_since.elapsed() > SILENCE_LIMIT {
            Err(Lost)
        } else {
            Ok(())
        }
    }
}

/// A quiet tone with a little variation, made as time passes: what the demo and the screenshots
/// record from. Stereo 44.1 kHz, so the demo goes through the same mixing and resampling a real
/// microphone does.
pub struct Tone {
    started: Instant,
    given: u64,
}

const TONE_RATE: u32 = 44_100;

impl Tone {
    pub fn new() -> Tone {
        Tone {
            started: Instant::now(),
            given: 0,
        }
    }

    pub fn factory() -> Factory {
        Box::new(|| Ok(Box::new(Tone::new()) as Box<dyn Input>))
    }

    /// The sample at frame `n`: a 220 Hz tone whose loudness swells and falls about every 1.3 s.
    pub fn at(n: u64) -> f32 {
        let t = n as f32 / TONE_RATE as f32;
        let swell = 0.55 + 0.45 * (t * 4.8).sin();
        0.2 * swell * (t * 220.0 * std::f32::consts::TAU).sin()
    }
}

impl Default for Tone {
    fn default() -> Tone {
        Tone::new()
    }
}

impl Input for Tone {
    fn rate(&self) -> u32 {
        TONE_RATE
    }

    fn channels(&self) -> u16 {
        2
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<(), Lost> {
        let due = (self.started.elapsed().as_secs_f64() * f64::from(TONE_RATE)) as u64;
        while self.given < due {
            let s = Tone::at(self.given);
            out.push(s);
            out.push(s);
            self.given += 1;
        }
        Ok(())
    }
}
