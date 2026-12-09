//! Turning a file into something playable, with no device involved.
//!
//! Two paths. A voice note is Opus in an OGG container, which the rodio decoders do not read:
//! `ropus` decodes it and `ogg` reads the container, and the whole note is held as 16-bit mono
//! PCM (a note is short, and the time-stretch for 1.5x and 2x wants a buffer). Every other file
//! streams through rodio's decoder (MP3, M4A/AAC, FLAC, Ogg Vorbis, WAV) and is never held whole.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use ogg::PacketReader;
use ropus::{Channels, DecodeMode, Decoder};

/// Opus always decodes at 48 kHz here.
pub const OPUS_RATE: u32 = 48_000;
/// Longest note held whole: 10 minutes of mono 16-bit (about 58 MB). A longer Opus file is
/// refused with a plain word rather than held.
pub const PCM_MAX_SECS: u64 = 600;
/// The most samples one Opus packet holds per channel (120 ms).
const PACKET_MAX: usize = 5760;

/// A decoded voice note: mono, 16-bit.
#[derive(Debug, Clone, PartialEq)]
pub struct Pcm {
    pub rate: u32,
    pub samples: Vec<i16>,
}

impl Pcm {
    pub fn len_ms(&self) -> u64 {
        self.samples.len() as u64 * 1000 / u64::from(self.rate.max(1))
    }
}

/// What a file turned into.
#[derive(Debug)]
pub enum Opened {
    /// Opus in OGG, decoded whole.
    Voice(Pcm),
    /// Anything else the rodio decoders read: played straight from the file.
    Stream,
}

/// Why a file cannot be played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Not a file the decoders read, or damaged.
    Unreadable,
    /// An Opus file over `PCM_MAX_SECS`.
    TooLong,
}

/// True when the file starts as Opus in OGG: `OggS`, and the first packet is `OpusHead`.
pub fn is_opus_ogg(path: &Path) -> bool {
    let mut head = [0u8; 36];
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    // An Ogg page is 27 bytes of header, a segment table (one segment for the one-packet first
    // page every Opus file starts with), then the packet.
    f.read_exact(&mut head).is_ok() && &head[..4] == b"OggS" && &head[28..36] == b"OpusHead"
}

/// Looks at `path` and decodes it when it is a voice note. A file the rodio decoders will read
/// is not decoded here: the track opens it itself.
pub fn open(path: &Path) -> Result<Opened, Refused> {
    if is_opus_ogg(path) {
        return decode_opus(path).map(Opened::Voice);
    }
    // Opened once here so a damaged file fails now, before a device is touched.
    let f = File::open(path).map_err(|_| Refused::Unreadable)?;
    rodio::Decoder::try_from(f).map_err(|_| Refused::Unreadable)?;
    Ok(Opened::Stream)
}

/// Decodes Opus in OGG to mono 16-bit at 48 kHz. The start is trimmed by the header's pre-skip
/// (the encoder's lookahead) and the end by the last page's granule position, so a note has
/// exactly the samples that were recorded. Stereo is mixed down.
pub fn decode_opus(path: &Path) -> Result<Pcm, Refused> {
    decode_opus_within(path, PCM_MAX_SECS)
}

/// `decode_opus` with a note of more than `max_secs` refused.
pub(super) fn decode_opus_within(path: &Path, max_secs: u64) -> Result<Pcm, Refused> {
    let file = File::open(path).map_err(|_| Refused::Unreadable)?;
    let mut reader = PacketReader::new(BufReader::new(file));
    let head = reader
        .read_packet()
        .map_err(|_| Refused::Unreadable)?
        .ok_or(Refused::Unreadable)?;
    if head.data.len() < 19 || &head.data[..8] != b"OpusHead" {
        return Err(Refused::Unreadable);
    }
    let channels = usize::from(head.data[9]);
    let pre_skip = usize::from(u16::from_le_bytes([head.data[10], head.data[11]]));
    // The volume the file asks to be played at, in 1/256 dB (0 for what phones record).
    let gain = i16::from_le_bytes([head.data[16], head.data[17]]);
    // Mapping family 0 is mono or stereo; anything else (surround) is not a voice note.
    if !(1..=2).contains(&channels) || head.data[18] != 0 {
        return Err(Refused::Unreadable);
    }
    let tags = reader
        .read_packet()
        .map_err(|_| Refused::Unreadable)?
        .ok_or(Refused::Unreadable)?;
    if &tags.data[..tags.data.len().min(8)] != b"OpusTags" {
        return Err(Refused::Unreadable);
    }
    let mut decoder = Decoder::new(
        OPUS_RATE,
        if channels == 1 {
            Channels::Mono
        } else {
            Channels::Stereo
        },
    )
    .map_err(|_| Refused::Unreadable)?;
    if gain != 0 {
        decoder
            .set_gain(i32::from(gain))
            .map_err(|_| Refused::Unreadable)?;
    }
    let cap = (max_secs * u64::from(OPUS_RATE)) as usize;
    let mut samples: Vec<i16> = Vec::new();
    let mut buf = vec![0i16; PACKET_MAX * channels];
    let mut last_granule = u64::MAX;
    while let Some(p) = reader.read_packet().map_err(|_| Refused::Unreadable)? {
        last_granule = p.absgp_page();
        if p.data.is_empty() {
            continue;
        }
        let n = decoder
            .decode(&p.data, &mut buf, DecodeMode::Normal)
            .map_err(|_| Refused::Unreadable)?;
        if channels == 1 {
            samples.extend_from_slice(&buf[..n]);
        } else {
            samples.extend(
                buf[..n * 2]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|f| ((i32::from(f[0]) + i32::from(f[1])) / 2) as i16),
            );
        }
        // The last packet may run past the end (its granule trims it), so a note of exactly the
        // cap decodes one packet over it; the trimmed note is held to the cap below.
        if samples.len() > cap + pre_skip + PACKET_MAX {
            return Err(Refused::TooLong);
        }
    }
    if samples.len() <= pre_skip {
        return Err(Refused::Unreadable);
    }
    samples.drain(..pre_skip);
    // The last granule counts every sample including the pre-skip; a stream cut short has none.
    if last_granule != u64::MAX {
        let total = usize::try_from(last_granule).unwrap_or(usize::MAX);
        if total >= pre_skip {
            samples.truncate(total - pre_skip);
        }
    }
    if samples.len() > cap {
        return Err(Refused::TooLong);
    }
    Ok(Pcm {
        rate: OPUS_RATE,
        samples,
    })
}
