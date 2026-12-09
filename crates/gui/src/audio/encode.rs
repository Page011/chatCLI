//! Turning what the microphone gave into a voice note: Opus in OGG, mono, 48 kHz, the shape
//! WhatsApp sends and `decode` reads back. Nothing here touches a device or the window.
//!
//! The note is encoded as it is recorded, 20 ms at a time, so ten minutes never sit in memory as
//! samples. Only a small level per 5 ms is kept, for the waveform the other side draws.

use std::io::{self, Write};

use ogg::{PacketWriteEndInfo, PacketWriter};
use ropus::{Application, Bitrate, Channels, Encoder};

/// The rate Opus runs at here, and the rate every note is resampled to.
pub const RATE: u32 = 48_000;
/// One Opus frame: 20 ms.
const FRAME: usize = 960;
/// About what a voice note needs: clear speech, a small file.
const BITRATE: u32 = 32_000;
/// Bytes the encoder may use for one frame (the most Opus allows is 1275).
const PACKET_MAX: usize = 1275;
/// A page is closed about once a second so a long note is written as it goes.
const PAGE_EVERY: u64 = 50;
/// Bars in the waveform.
pub const BARS: usize = 64;
/// Samples per level step the waveform is built from (5 ms).
const STEP: usize = 240;

/// What a finished note is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// Samples recorded, at 48 kHz.
    pub samples: u64,
    /// The length as WhatsApp shows it: whole seconds, rounded, at least 1.
    pub seconds: u32,
    /// `BARS` bytes, each 0 to 100.
    pub waveform: Vec<u8>,
    /// The loudest sample, 0 to 32768. Next to nothing here means the microphone gave silence.
    pub peak: u32,
}

impl Note {
    pub fn len_ms(&self) -> u64 {
        self.samples * 1000 / u64::from(RATE)
    }
}

/// Writes one voice note to `W` as it is fed.
pub struct VoiceWriter<W: Write> {
    out: PacketWriter<'static, W>,
    enc: Encoder,
    serial: u32,
    /// The encoder's lookahead: the decoder drops this many samples from the start.
    pre_skip: u32,
    /// Samples waiting for a whole frame.
    pending: Vec<i16>,
    samples: u64,
    frames: u64,
    /// The last packet is held back: it is the one that ends the stream.
    held: Option<(Vec<u8>, u64)>,
    levels: Levels,
}

fn other<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

impl<W: Write> VoiceWriter<W> {
    pub fn new(sink: W) -> io::Result<VoiceWriter<W>> {
        let enc = Encoder::builder(RATE, Channels::Mono, Application::Voip)
            .bitrate(Bitrate::Bits(BITRATE))
            .build()
            .map_err(other)?;
        let pre_skip = enc.lookahead();
        let serial = 0x6368_6174;
        let mut out = PacketWriter::new(sink);
        // Headers each on their own page, as the Opus mapping asks.
        let mut head = Vec::with_capacity(19);
        head.extend_from_slice(b"OpusHead");
        head.push(1);
        head.push(1);
        head.extend_from_slice(&(pre_skip as u16).to_le_bytes());
        head.extend_from_slice(&RATE.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);
        out.write_packet(head, serial, PacketWriteEndInfo::EndPage, 0)?;
        let vendor = b"chatcli";
        let mut tags = Vec::new();
        tags.extend_from_slice(b"OpusTags");
        tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        tags.extend_from_slice(vendor);
        tags.extend_from_slice(&0u32.to_le_bytes());
        out.write_packet(tags, serial, PacketWriteEndInfo::EndPage, 0)?;
        Ok(VoiceWriter {
            out,
            enc,
            serial,
            pre_skip,
            pending: Vec::with_capacity(FRAME),
            samples: 0,
            frames: 0,
            held: None,
            levels: Levels::default(),
        })
    }

    /// Samples recorded so far, at 48 kHz.
    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// Feeds mono 48 kHz samples.
    pub fn push(&mut self, pcm: &[i16]) -> io::Result<()> {
        self.levels.add(pcm);
        self.samples += pcm.len() as u64;
        self.feed(pcm)
    }

    fn feed(&mut self, mut pcm: &[i16]) -> io::Result<()> {
        while !pcm.is_empty() {
            let take = (FRAME - self.pending.len()).min(pcm.len());
            self.pending.extend_from_slice(&pcm[..take]);
            pcm = &pcm[take..];
            if self.pending.len() == FRAME {
                self.frame()?;
            }
        }
        Ok(())
    }

    fn frame(&mut self) -> io::Result<()> {
        let mut packet = [0u8; PACKET_MAX];
        let n = self.enc.encode(&self.pending, &mut packet).map_err(other)?;
        self.pending.clear();
        self.frames += 1;
        // Each packet carries the samples decoded once it is: the end is set when it is known.
        let granule = self.frames * FRAME as u64;
        if let Some((prev, at)) = self.held.replace((packet[..n].to_vec(), granule)) {
            let end = if (self.frames - 1).is_multiple_of(PAGE_EVERY) {
                PacketWriteEndInfo::EndPage
            } else {
                PacketWriteEndInfo::NormalPacket
            };
            self.out.write_packet(prev, self.serial, end, at)?;
        }
        Ok(())
    }

    /// Ends the note: the encoder is flushed with silence so the last real samples come out, and
    /// the last page says exactly how many samples there are (the decoder cuts the padding and
    /// the encoder's lookahead by it). Gives back the sink and what the note is.
    pub fn finish(mut self) -> io::Result<(W, Note)> {
        if self.samples == 0 {
            return Err(other("nothing was recorded"));
        }
        // The decoder's output runs `pre_skip` samples behind the input, so the input needs that
        // many more samples after the last real one for the last real one to come out.
        let total = self.samples + u64::from(self.pre_skip);
        let wanted = total.div_ceil(FRAME as u64) * FRAME as u64;
        let padding = wanted - self.samples;
        let zeros = vec![0i16; padding as usize];
        self.feed(&zeros)?;
        let Some((last, _)) = self.held.take() else {
            return Err(other("nothing was encoded"));
        };
        self.out
            .write_packet(last, self.serial, PacketWriteEndInfo::EndStream, total)?;
        let note = Note {
            samples: self.samples,
            seconds: seconds_of(self.samples),
            waveform: self.levels.waveform(),
            peak: self.levels.peak,
        };
        Ok((self.out.into_inner(), note))
    }
}

/// Whole seconds, rounded, never 0: WhatsApp shows 0:01 for anything shorter.
pub fn seconds_of(samples: u64) -> u32 {
    ((samples + u64::from(RATE) / 2) / u64::from(RATE)).max(1) as u32
}

/// The loudness of a note as it is recorded: the mean size of the samples in each 5 ms step.
#[derive(Default)]
struct Levels {
    means: Vec<u16>,
    sum: u64,
    n: usize,
    peak: u32,
}

impl Levels {
    fn add(&mut self, pcm: &[i16]) {
        for &s in pcm {
            let a = u32::from(s.unsigned_abs());
            self.peak = self.peak.max(a);
            self.sum += u64::from(a);
            self.n += 1;
            if self.n == STEP {
                self.close();
            }
        }
    }

    fn close(&mut self) {
        if self.n > 0 {
            self.means.push((self.sum / self.n as u64) as u16);
        }
        self.sum = 0;
        self.n = 0;
    }

    /// 64 bars: the mean of each of 64 equal parts of the note, the loudest scaled to 100. The
    /// scale follows what other WhatsApp clients send (0 to 100 per byte); it is not checked
    /// against a received note.
    fn waveform(&mut self) -> Vec<u8> {
        self.close();
        let steps = self.means.len();
        let bars: Vec<u32> = (0..BARS)
            .map(|b| {
                // A note under 64 steps long repeats a step across bars.
                let lo = b * steps / BARS;
                let hi = ((b + 1) * steps / BARS).max(lo + 1);
                let part = &self.means[lo..hi];
                part.iter().map(|m| u32::from(*m)).sum::<u32>() / part.len() as u32
            })
            .collect();
        let loudest = bars.iter().copied().max().unwrap_or(0);
        bars.iter()
            .map(|b| {
                if loudest == 0 {
                    0
                } else {
                    ((u64::from(*b) * 100 + u64::from(loudest) / 2) / u64::from(loudest)) as u8
                }
            })
            .collect()
    }
}

/// Mono samples from a device at any rate and channel count to 48 kHz, as it arrives. Channels
/// are averaged; the rate is changed by straight-line steps, which is enough for a voice (a
/// device above 48 kHz is not filtered first, so its highest tones fold down).
pub struct Resampler {
    channels: usize,
    /// Input samples per output sample.
    ratio: f64,
    /// Where the next output sample sits among the input mono samples, counted from `last`.
    pos: f64,
    last: f32,
    /// A part of a frame that came at the end of a chunk.
    carry: Vec<f32>,
    mono: Vec<f32>,
}

impl Resampler {
    pub fn new(rate: u32, channels: u16) -> Resampler {
        Resampler {
            channels: usize::from(channels.max(1)),
            ratio: f64::from(rate.max(1)) / f64::from(RATE),
            pos: 1.0,
            last: 0.0,
            carry: Vec::new(),
            mono: Vec::new(),
        }
    }

    /// Adds `input` (interleaved, -1 to 1) and gives the 48 kHz mono samples it makes.
    pub fn push(&mut self, input: &[f32], out: &mut Vec<i16>) {
        self.carry.extend_from_slice(input);
        let whole = self.carry.len() / self.channels * self.channels;
        self.mono.clear();
        self.mono.extend(
            self.carry[..whole]
                .chunks_exact(self.channels)
                .map(|f| f.iter().sum::<f32>() / self.channels as f32),
        );
        self.carry.drain(..whole);
        let n = self.mono.len();
        if n == 0 {
            return;
        }
        if (self.ratio - 1.0).abs() < f64::EPSILON {
            out.extend(self.mono.iter().map(|s| to_i16(*s)));
            return;
        }
        while self.pos < n as f64 {
            let i = self.pos as usize;
            let frac = (self.pos - i as f64) as f32;
            // Index 0 is the sample before this chunk.
            let at = |k: usize| if k == 0 { self.last } else { self.mono[k - 1] };
            let (a, b) = (at(i), at(i + 1));
            out.push(to_i16(a + (b - a) * frac));
            self.pos += self.ratio;
        }
        self.pos -= n as f64;
        self.last = self.mono[n - 1];
    }
}

fn to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0).round() as i16
}
