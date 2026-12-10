//! One thread that records one voice note at a time. `Engine` is the logic (commands in, a
//! `Snapshot` out, no thread and no clock of its own), so it runs in a test on a fake input;
//! `Recorder` is the thread around it, and what the window talks to. The same shape as the
//! player.
//!
//! The note is encoded and written to its file as it is recorded (`encode`), so a long one holds
//! next to nothing in memory. Nothing is sent from here: the window gets a `Done` with the
//! file, its length and its waveform and decides.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::encode::{Note, Resampler, VoiceWriter, RATE};
use super::input::{Factory, Input, OpenError};

/// The longest note: the player holds a voice note whole up to this long.
pub const CAP_SECS: u64 = 600;
/// Shorter than this is a slip of the finger, not a note.
const MIN_SAMPLES: u64 = RATE as u64 / 2;
/// A loudest sample below this (of 32768) is silence: a microphone the system mutes gives zeros,
/// and a real one never sits this low.
const SILENT_PEAK: u32 = 8;
/// How often the thread looks at the input while it records.
const LOOK: Duration = Duration::from_millis(10);

/// What the window may ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// Record into `path`. `serial` says which recording this is: the snapshot carries it back,
    /// so an answer about an earlier one is never taken for this one.
    Start { serial: u64, path: PathBuf },
    /// Stop and finish the note (the answer is `State::Done` or `State::Failed`).
    Finish,
    /// Stop and delete the file.
    Cancel,
}

/// Why there is no note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    NoDevice,
    /// The microphone would not open: another app has it, or the system blocks it.
    Blocked,
    /// It opened and gave nothing but silence.
    Silent,
    /// It went away while recording.
    Lost,
    /// Under half a second.
    Short,
    /// The note could not be encoded or written.
    Write,
}

/// A finished note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub path: PathBuf,
    pub seconds: u32,
    pub waveform: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Idle,
    Recording,
    /// The cap was reached: no more is recorded and the thread waits for `Finish` or `Cancel`.
    Capped,
    Done(Done),
    Failed(Fail),
}

/// What the window reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub serial: u64,
    pub state: State,
    /// How much is recorded, in ms.
    pub ms: u64,
}

impl Snapshot {
    fn idle() -> Snapshot {
        Snapshot {
            serial: 0,
            state: State::Idle,
            ms: 0,
        }
    }
}

struct Run {
    /// None once the cap was reached: the microphone is let go.
    input: Option<Box<dyn Input>>,
    resampler: Resampler,
    writer: VoiceWriter<BufWriter<File>>,
    path: PathBuf,
    raw: Vec<f32>,
    mono: Vec<i16>,
}

pub struct Engine {
    factory: Factory,
    cap_samples: u64,
    run: Option<Run>,
    snap: Snapshot,
}

impl Engine {
    pub fn new(factory: Factory) -> Engine {
        Engine::with_cap(factory, CAP_SECS * u64::from(RATE))
    }

    /// An engine that stops after `cap_samples` (48 kHz) instead of 10 minutes.
    pub fn with_cap(factory: Factory, cap_samples: u64) -> Engine {
        Engine {
            factory,
            cap_samples,
            run: None,
            snap: Snapshot::idle(),
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snap
    }

    /// True while a note is being recorded or waits at the cap: the thread keeps looking.
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }

    pub fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Start { serial, path } => self.start(serial, &path),
            Cmd::Finish => self.finish(),
            Cmd::Cancel => {
                self.drop_run();
                self.snap = Snapshot {
                    serial: self.snap.serial,
                    ..Snapshot::idle()
                };
            }
        }
    }

    /// Lets go of the input and deletes what was written.
    fn drop_run(&mut self) {
        if let Some(run) = self.run.take() {
            let Run { path, writer, .. } = run;
            drop(writer);
            remove(&path);
        }
    }

    fn fail(&mut self, why: Fail) {
        self.drop_run();
        self.snap.state = State::Failed(why);
    }

    fn start(&mut self, serial: u64, path: &Path) {
        self.drop_run();
        self.snap = Snapshot {
            serial,
            ..Snapshot::idle()
        };
        let input = match (self.factory)() {
            Ok(i) => i,
            Err(OpenError::NoDevice) => return self.fail(Fail::NoDevice),
            Err(OpenError::Blocked) => return self.fail(Fail::Blocked),
        };
        let writer = File::create(path)
            .and_then(|f| VoiceWriter::new(BufWriter::new(f)))
            .map_err(|_| remove(path));
        let Ok(writer) = writer else {
            return self.fail(Fail::Write);
        };
        self.run = Some(Run {
            resampler: Resampler::new(input.rate(), input.channels()),
            input: Some(input),
            writer,
            path: path.to_path_buf(),
            raw: Vec::new(),
            mono: Vec::new(),
        });
        self.snap.state = State::Recording;
    }

    /// Takes what the input has, up to the cap.
    pub fn step(&mut self) {
        let cap = self.cap_samples;
        let Some(run) = self.run.as_mut() else {
            return;
        };
        let Some(input) = run.input.as_mut() else {
            return;
        };
        run.raw.clear();
        if input.read(&mut run.raw).is_err() {
            return self.fail(Fail::Lost);
        }
        run.mono.clear();
        run.resampler.push(&run.raw, &mut run.mono);
        let room = cap.saturating_sub(run.writer.samples()) as usize;
        let take = run.mono.len().min(room);
        if run.writer.push(&run.mono[..take]).is_err() {
            return self.fail(Fail::Write);
        }
        self.snap.ms = run.writer.samples() * 1000 / u64::from(RATE);
        if run.writer.samples() >= cap {
            // The microphone is let go at the cap; the note waits for Finish or Cancel.
            run.input = None;
            self.snap.state = State::Capped;
        }
    }

    fn finish(&mut self) {
        // What the input already has is part of the note: Send can come between two reads.
        self.step();
        let Some(run) = self.run.take() else {
            return;
        };
        let Run { writer, path, .. } = run;
        if writer.samples() < MIN_SAMPLES {
            drop(writer);
            remove(&path);
            self.snap.state = State::Failed(Fail::Short);
            return;
        }
        let ended = writer.finish().and_then(|(mut file, note)| {
            file.flush()?;
            Ok(note)
        });
        let note: Note = match ended {
            Ok(n) => n,
            Err(_) => {
                remove(&path);
                self.snap.state = State::Failed(Fail::Write);
                return;
            }
        };
        self.snap.ms = note.len_ms();
        if note.peak < SILENT_PEAK {
            remove(&path);
            self.snap.state = State::Failed(Fail::Silent);
            return;
        }
        self.snap.state = State::Done(Done {
            path,
            seconds: note.seconds,
            waveform: note.waveform,
        });
    }
}

fn remove(path: &Path) {
    let _ = fs::remove_file(path);
}

/// The thread, and the window's end of it.
pub struct Recorder {
    tx: mpsc::Sender<Cmd>,
    snap: Arc<Mutex<Snapshot>>,
}

impl Recorder {
    pub fn spawn(factory: Factory) -> Recorder {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let snap = Arc::new(Mutex::new(Snapshot::idle()));
        let shared = snap.clone();
        let spawned = std::thread::Builder::new()
            .name("chatcli-record".into())
            .spawn(move || run(Engine::new(factory), &rx, &shared));
        if spawned.is_err() {
            chatcli_core::log::error("gui", "the recording thread did not start");
        }
        Recorder { tx, snap }
    }

    /// Orders the thread. A thread that has gone answers a start with a failed snapshot, so a
    /// click is never silently dropped.
    pub fn send(&self, cmd: Cmd) {
        if let Err(e) = self.tx.send(cmd) {
            if let Cmd::Start { serial, .. } = e.0 {
                if let Ok(mut s) = self.snap.lock() {
                    *s = Snapshot {
                        serial,
                        state: State::Failed(Fail::Lost),
                        ms: 0,
                    };
                }
            }
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snap
            .lock()
            .map_or_else(|_| Snapshot::idle(), |s| s.clone())
    }
}

fn run(mut engine: Engine, rx: &mpsc::Receiver<Cmd>, out: &Mutex<Snapshot>) {
    loop {
        // Idle, the thread sleeps until told; recording, it wakes to look.
        let got = if engine.busy() {
            rx.recv_timeout(LOOK)
        } else {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match got {
            Ok(cmd) => engine.handle(cmd),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        engine.step();
        if let Ok(mut s) = out.lock() {
            *s = engine.snapshot().clone();
        }
    }
    // The window is gone: nothing half-recorded stays on the disk.
    engine.handle(Cmd::Cancel);
}
