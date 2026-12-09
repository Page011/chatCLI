//! Playing audio inside the window: voice notes and audio files.
//!
//! Nothing here touches the window. `decode` turns a file into something playable, `track` is
//! the sample source the output pulls from (it handles seeking and speed itself), `output` is
//! the seam to the sound device, and `player` runs one thread that owns the device and answers
//! with a plain `Snapshot` the window reads a few times a second.
//!
//! Tests never open a device: they run the engine on `output::Null`.
//!
//! Recording a voice note is the other way round: `input` is the seam to the microphone,
//! `encode` turns what it gives into Opus in OGG, and `record` runs one thread that owns the
//! microphone and the file while a note is made.

pub mod decode;
pub mod encode;
pub mod input;
pub mod output;
pub mod player;
pub mod record;
pub mod track;

#[cfg(test)]
mod record_tests;
#[cfg(test)]
mod tests;

pub use player::{Cmd, Fail, Player, Snapshot, State};

/// A voice note: Opus, as WhatsApp records them. The only audio that changes speed.
pub fn is_voice(a: &chatcli_core::model::Attachment) -> bool {
    a.kind == chatcli_core::model::MediaKind::Audio
        && (a
            .mime
            .as_deref()
            .is_some_and(|m| m.to_ascii_lowercase().contains("opus"))
            || a.name
                .as_deref()
                .is_some_and(|n| n.to_ascii_lowercase().ends_with(".opus")))
}

/// Speeds are kept in tenths so they compare and cycle without float noise: 10, 15, 20.
pub const SPEEDS: [u8; 3] = [10, 15, 20];

/// The next speed after `now`, round the three.
pub fn next_speed(now: u8) -> u8 {
    let at = SPEEDS
        .iter()
        .position(|s| *s == now)
        .unwrap_or(SPEEDS.len() - 1);
    SPEEDS[(at + 1) % SPEEDS.len()]
}

/// The speed as the button writes it.
pub fn speed_word(speed: u8) -> &'static str {
    match speed {
        15 => "1.5x",
        20 => "2x",
        _ => "1x",
    }
}

/// `0:07`, `12:30`, `1:02:03`.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}
