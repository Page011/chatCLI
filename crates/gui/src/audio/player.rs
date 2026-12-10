//! One thread that plays one thing at a time. `Engine` is the logic (commands in, a `Snapshot`
//! out, no thread, no clock of its own), so it runs in a test on the null output; `Player` is
//! the thread around it, and what the window talks to.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::decode::Refused;
use super::output::{Factory, Output};
use super::track::{Shared, Track};

/// How often the thread looks at the track and refreshes the snapshot while something plays.
const LOOK: Duration = Duration::from_millis(100);

/// What the window may ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// Play `path`, replacing whatever plays. `serial` says which play this is: the snapshot
    /// carries it back, so an answer about an earlier play is never taken for this one.
    Play {
        serial: u64,
        path: PathBuf,
        speed: u8,
    },
    Pause,
    Resume,
    /// Move to this many ms into the note.
    Seek(u64),
    /// 10, 15 or 20.
    Speed(u8),
    Stop,
}

/// Why a play did not (or no longer does) happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// The file cannot be decoded.
    Decode,
    /// It is a note too long to hold.
    TooLong,
    /// No device to play on, in the words to show.
    NoDevice(String),
    /// The device went away while playing.
    Lost,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Nothing plays.
    Idle,
    Playing,
    Paused,
    /// The note played to its end.
    Ended,
    Failed(Fail),
}

/// What the window reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub serial: u64,
    pub state: State,
    pub pos_ms: u64,
    /// 0 when the decoder does not know.
    pub len_ms: u64,
    /// The speed in use (tenths): 10 for a file that streams, whatever was asked.
    pub speed: u8,
    /// The note is a voice note: it can change speed.
    pub voice: bool,
    /// How many orders the thread had taken when this was written.
    pub taken: u64,
}

impl Snapshot {
    fn idle() -> Snapshot {
        Snapshot {
            serial: 0,
            state: State::Idle,
            pos_ms: 0,
            len_ms: 0,
            speed: 10,
            voice: false,
            taken: 0,
        }
    }
}

struct Active {
    shared: Arc<Shared>,
}

pub struct Engine {
    factory: Factory,
    output: Option<Box<dyn Output>>,
    active: Option<Active>,
    snap: Snapshot,
}

impl Engine {
    pub fn new(factory: Factory) -> Engine {
        Engine {
            factory,
            output: None,
            active: None,
            snap: Snapshot::idle(),
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snap
    }

    /// True while something plays or waits paused: the thread keeps looking.
    pub fn busy(&self) -> bool {
        self.active.is_some()
    }

    /// Lets go of the track, and the device with it.
    fn release(&mut self) {
        if let Some(mut o) = self.output.take() {
            o.stop();
        }
        self.active = None;
    }

    fn fail(&mut self, why: Fail) {
        self.release();
        self.snap.state = State::Failed(why);
    }

    pub fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Play {
                serial,
                path,
                speed,
            } => self.play(serial, &path, speed),
            Cmd::Pause => {
                if let (Some(o), State::Playing) = (self.output.as_mut(), &self.snap.state) {
                    o.pause();
                    self.snap.state = State::Paused;
                }
            }
            Cmd::Resume => {
                if let (Some(o), State::Paused) = (self.output.as_mut(), &self.snap.state) {
                    o.resume();
                    self.snap.state = State::Playing;
                }
            }
            Cmd::Seek(ms) => {
                if let Some(a) = &self.active {
                    let ms = if self.snap.len_ms > 0 {
                        ms.min(self.snap.len_ms)
                    } else {
                        ms
                    };
                    a.shared.seek(ms);
                    self.snap.pos_ms = ms;
                }
            }
            Cmd::Speed(speed) => {
                if let Some(a) = &self.active {
                    if self.snap.voice {
                        a.shared.set_speed(speed);
                        self.snap.speed = speed;
                    }
                }
            }
            Cmd::Stop => {
                self.release();
                self.snap = Snapshot {
                    serial: self.snap.serial,
                    ..Snapshot::idle()
                };
            }
        }
    }

    fn play(&mut self, serial: u64, path: &std::path::Path, speed: u8) {
        self.release();
        self.snap = Snapshot {
            serial,
            ..Snapshot::idle()
        };
        let shared = Shared::new(speed);
        // Decoding first: a file that cannot be played says so without a device being opened.
        let track = match Track::open(path, shared.clone()) {
            Ok(t) => t,
            Err(Refused::TooLong) => return self.fail(Fail::TooLong),
            Err(Refused::Unreadable) => return self.fail(Fail::Decode),
        };
        let mut output = match (self.factory)() {
            Ok(o) => o,
            Err(words) => return self.fail(Fail::NoDevice(words)),
        };
        self.snap.len_ms = track.len_ms().unwrap_or(0);
        self.snap.voice = track.is_voice();
        self.snap.speed = if track.is_voice() { speed } else { 10 };
        output.start(track);
        self.output = Some(output);
        self.active = Some(Active { shared });
        self.snap.state = State::Playing;
    }

    /// Time passes: the output is told (a null output plays by it), then the snapshot is read
    /// off the track: where it is, whether it ended, whether the device is gone.
    pub fn step(&mut self, elapsed: Duration) {
        let Some(shared) = self.active.as_ref().map(|a| a.shared.clone()) else {
            return;
        };
        if let Some(o) = self.output.as_mut() {
            o.advance(elapsed);
            if o.lost() {
                return self.fail(Fail::Lost);
            }
        }
        self.snap.pos_ms = shared.pos_ms();
        if shared.ended() {
            self.release();
            self.snap.state = State::Ended;
        }
    }
}

/// The thread, and the window's end of it.
pub struct Player {
    tx: mpsc::Sender<Cmd>,
    snap: Arc<Mutex<Snapshot>>,
    /// Orders sent, so a snapshot written before the thread took the last one is known.
    sent: AtomicU64,
}

impl Player {
    pub fn spawn(factory: Factory) -> Player {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let snap = Arc::new(Mutex::new(Snapshot::idle()));
        let shared = snap.clone();
        let spawned = std::thread::Builder::new()
            .name("chatcli-audio".into())
            .spawn(move || run(Engine::new(factory), &rx, &shared));
        if spawned.is_err() {
            chatcli_core::log::error("gui", "the audio thread did not start");
        }
        Player {
            tx,
            snap,
            sent: AtomicU64::new(0),
        }
    }

    /// Orders the thread. A thread that has gone (it never starts, or panicked) answers every
    /// play with a failed snapshot, so a click is never silently dropped.
    pub fn send(&self, cmd: Cmd) {
        let sent = self.sent.fetch_add(1, Ordering::SeqCst) + 1;
        if let Err(e) = self.tx.send(cmd) {
            if let Cmd::Play { serial, .. } = e.0 {
                if let Ok(mut s) = self.snap.lock() {
                    *s = Snapshot {
                        serial,
                        state: State::Failed(Fail::NoDevice(
                            "AUDIO STOPPED - restart chatcli".to_string(),
                        )),
                        taken: sent,
                        ..Snapshot::idle()
                    };
                }
            } else if let Ok(mut s) = self.snap.lock() {
                // Nobody will take it: the snapshot is as current as it gets.
                s.taken = sent;
            }
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snap
            .lock()
            .map_or_else(|_| Snapshot::idle(), |s| s.clone())
    }

    /// The snapshot, unless the thread has not taken every order sent yet: one written before a
    /// pause would show the note playing again after the window already shows it paused.
    pub fn current(&self) -> Option<Snapshot> {
        let s = self.snapshot();
        (s.taken >= self.sent.load(Ordering::SeqCst)).then_some(s)
    }
}

fn run(mut engine: Engine, rx: &mpsc::Receiver<Cmd>, out: &Mutex<Snapshot>) {
    let mut last = Instant::now();
    let mut taken = 0;
    loop {
        // Idle, the thread sleeps until told; playing, it wakes to look.
        let got = if engine.busy() {
            rx.recv_timeout(LOOK)
        } else {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        // The time waited belongs to what played before the order came, not to a note the order
        // starts.
        let now = Instant::now();
        engine.step(now - last);
        last = now;
        match got {
            Ok(cmd) => {
                engine.handle(cmd);
                taken += 1;
                // Nor does the time a new note took to decode.
                last = Instant::now();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if let Ok(mut s) = out.lock() {
            *s = Snapshot {
                taken,
                ..engine.snapshot().clone()
            };
        }
    }
    engine.release();
}
