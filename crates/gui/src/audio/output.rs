//! The seam to the sound device. The engine plays through an `Output` it gets from a factory:
//! the window's is `Device` (rodio on the default output device), everything else (every test,
//! the demo and the screenshots) is `Null`, which makes no sound and opens nothing.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rodio::{DeviceSinkBuilder, DeviceSinkError, MixerDeviceSink, Player, Source};

use super::track::Track;

/// Where a track is played. Lives on the player thread only (a device stream is not `Send` on
/// every platform), so the trait asks for no `Send`.
pub trait Output {
    /// Starts `track`, replacing any other.
    fn start(&mut self, track: Track);
    fn pause(&mut self);
    fn resume(&mut self);
    /// Stops and lets go of the track and what it holds.
    fn stop(&mut self);
    /// The device went away while playing.
    fn lost(&self) -> bool {
        false
    }
    /// `elapsed` of real time has passed. Only the null output uses it: it plays the track at
    /// that speed without a device.
    fn advance(&mut self, _elapsed: Duration) {}
}

/// Makes the output when the first sound is asked for. An error is the word for why there is
/// none ("NO AUDIO DEVICE - ...").
pub type Factory = Box<dyn Fn() -> Result<Box<dyn Output>, String> + Send>;

/// The default output device through rodio.
pub struct Device {
    // The sink must outlive the player.
    _sink: MixerDeviceSink,
    player: Option<Player>,
    lost: Arc<AtomicBool>,
}

impl Device {
    pub fn open() -> Result<Device, String> {
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        let mut sink = DeviceSinkBuilder::from_default_device()
            .map_err(open_error)?
            .with_error_callback(move |_| flag.store(true, Ordering::Release))
            .open_sink_or_fallback()
            .map_err(open_error)?;
        // The default says so on stderr when the sink is dropped; each play opens a new one.
        sink.log_on_drop(false);
        Ok(Device {
            _sink: sink,
            player: None,
            lost,
        })
    }

    /// A factory for the window: one device per play, dropped when it ends so an idle window
    /// holds no audio stream.
    pub fn factory() -> Factory {
        Box::new(|| Device::open().map(|d| Box::new(d) as Box<dyn Output>))
    }
}

fn open_error(e: DeviceSinkError) -> String {
    match e {
        DeviceSinkError::NoDevice => "NO AUDIO DEVICE - connect speakers or headphones".to_string(),
        _ => "AUDIO DEVICE BUSY - another app may have it, or it was unplugged".to_string(),
    }
}

impl Output for Device {
    fn start(&mut self, track: Track) {
        let player = Player::connect_new(self._sink.mixer());
        player.append(track);
        self.player = Some(player);
    }

    fn pause(&mut self) {
        if let Some(p) = &self.player {
            p.pause();
        }
    }

    fn resume(&mut self) {
        if let Some(p) = &self.player {
            p.play();
        }
    }

    fn stop(&mut self) {
        if let Some(p) = self.player.take() {
            p.stop();
        }
    }

    fn lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }
}

/// No device: plays a track by pulling its samples as time passes. What the tests, the demo and
/// the screenshots use.
#[derive(Default)]
pub struct Null {
    track: Option<Track>,
    paused: bool,
    /// Tracks held now, shared with whoever watches: a test checks it reads 0 after a stop.
    held: Arc<AtomicUsize>,
    lost: Arc<AtomicBool>,
    /// Never moves on: a screenshot of a note that is "playing" shows the place it was put at.
    frozen: bool,
}

impl Null {
    pub fn new() -> Null {
        Null::default()
    }

    /// A null output that reports into `held` (tracks held now: 0 or 1) and reads `lost` (set it
    /// to make the device "go away"), so a test can watch what the engine does with it.
    #[cfg(test)]
    pub fn probed(held: Arc<AtomicUsize>, lost: Arc<AtomicBool>) -> Null {
        Null {
            held,
            lost,
            ..Null::default()
        }
    }

    pub fn factory() -> Factory {
        Box::new(|| Ok(Box::new(Null::new()) as Box<dyn Output>))
    }

    /// A null output that plays nothing as time passes: for the screenshots.
    pub fn frozen_factory() -> Factory {
        Box::new(|| {
            Ok(Box::new(Null {
                frozen: true,
                ..Null::new()
            }) as Box<dyn Output>)
        })
    }

    fn drop_track(&mut self) {
        if self.track.take().is_some() {
            self.held.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

impl Output for Null {
    fn start(&mut self, track: Track) {
        self.drop_track();
        self.track = Some(track);
        self.held.fetch_add(1, Ordering::AcqRel);
        self.paused = false;
    }

    fn pause(&mut self) {
        self.paused = true;
    }

    fn resume(&mut self) {
        self.paused = false;
    }

    fn stop(&mut self) {
        self.drop_track();
    }

    fn lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    fn advance(&mut self, elapsed: Duration) {
        if self.paused || self.frozen {
            return;
        }
        let Some(t) = self.track.as_mut() else {
            return;
        };
        let want = (elapsed.as_secs_f64()
            * f64::from(t.sample_rate().get())
            * f64::from(t.channels().get())) as usize;
        for _ in 0..want {
            if t.next().is_none() {
                break;
            }
        }
    }
}
