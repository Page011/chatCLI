//! Telling which files WhatsApp plays as a video, and reading what the message wants to know
//! about one (length, picture size) from the MP4 header boxes.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// A `moov` box bigger than this is not read: the file still goes out as a video, without the
/// length and size.
const MOOV_MAX: u64 = 8 << 20;
/// Top-level boxes looked at before giving up on finding `moov`.
const TOP_BOXES_MAX: usize = 64;

/// What the header says about a video; every part may be missing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct VideoInfo {
    pub seconds: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// The MIME type to send a file as when WhatsApp plays it as a video: the MP4 family by its
/// extension (`.mp4`, `.m4v`, `.mov`, `.3gp`) and an ISO base media `ftyp` box first in the
/// file. A `.mov` goes as `video/mp4`, as the official apps send it; `.3gp` keeps `video/3gpp`.
/// Anything else (`.mkv`, `.webm`, `.avi`, a renamed file) is None and goes as a document.
pub fn playable_mime(path: &Path) -> Option<&'static str> {
    let mime = match path
        .extension()?
        .to_string_lossy()
        .to_ascii_lowercase()
        .as_str()
    {
        "mp4" | "m4v" | "mov" => "video/mp4",
        "3gp" => "video/3gpp",
        _ => return None,
    };
    let mut head = [0u8; 8];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .ok()?;
    (&head[4..8] == b"ftyp").then_some(mime)
}

/// Reads the length and picture size from the file's `moov` box. A file that does not parse
/// gives an empty `VideoInfo`.
pub fn probe(path: &Path) -> VideoInfo {
    read_moov(path).map(|m| parse_moov(&m)).unwrap_or_default()
}

fn read_moov(path: &Path) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    let end = f.metadata().ok()?.len();
    let mut pos = 0u64;
    for _ in 0..TOP_BOXES_MAX {
        if pos + 8 > end {
            return None;
        }
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut h = [0u8; 16];
        let got = f.read(&mut h).ok()?;
        if got < 8 {
            return None;
        }
        let (size, header) = match u32::from_be_bytes(h[..4].try_into().ok()?) {
            0 => (end - pos, 8),
            1 if got >= 16 => (u64::from_be_bytes(h[8..16].try_into().ok()?), 16),
            1 => return None,
            n => (u64::from(n), 8),
        };
        if size < header {
            return None;
        }
        if &h[4..8] == b"moov" {
            let body = size - header;
            if body > MOOV_MAX || pos + size > end {
                return None;
            }
            f.seek(SeekFrom::Start(pos + header)).ok()?;
            let mut buf = vec![0u8; body as usize];
            f.read_exact(&mut buf).ok()?;
            return Some(buf);
        }
        pos += size;
    }
    None
}

/// The child boxes of a box body: (type, body). Stops at the first box that does not fit.
fn children(mut data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    while data.len() >= 8 {
        let size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
        let kind = [data[4], data[5], data[6], data[7]];
        if size < 8 || size > data.len() {
            break;
        }
        out.push((kind, &data[8..size]));
        data = &data[size..];
    }
    out
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// `moov` body to length and picture size: `mvhd` for the length, the first `tkhd` with a
/// picture size (an audio track has none) for the size.
fn parse_moov(moov: &[u8]) -> VideoInfo {
    let mut info = VideoInfo::default();
    for (kind, body) in children(moov) {
        match &kind {
            b"mvhd" => info.seconds = mvhd_seconds(body),
            b"trak" if info.width.is_none() => {
                for (k, b) in children(body) {
                    if &k == b"tkhd" {
                        if let Some((w, h)) = tkhd_size(b) {
                            info.width = Some(w);
                            info.height = Some(h);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    info
}

fn mvhd_seconds(b: &[u8]) -> Option<u32> {
    let (scale, duration, unknown) = match *b.first()? {
        0 => (be32(b, 12)?, u64::from(be32(b, 16)?), u64::from(u32::MAX)),
        1 => (be32(b, 20)?, be64(b, 24)?, u64::MAX),
        _ => return None,
    };
    // All ones is the format's own mark for a length not known yet (live and fragmented muxers),
    // and a fragmented file keeps its length in the fragments, so 0 here means unknown too.
    if duration == unknown || duration == 0 || scale == 0 {
        return None;
    }
    let scale = u64::from(scale);
    u32::try_from((duration + scale / 2) / scale).ok()
}

/// Width and height from a `tkhd` body, swapped when the track matrix turns the picture a
/// quarter turn (a phone held upright). None when the track has no picture.
fn tkhd_size(b: &[u8]) -> Option<(u32, u32)> {
    // From the version byte to the matrix: version 0 has 32-bit times and duration.
    let matrix = match *b.first()? {
        0 => 40,
        1 => 52,
        _ => return None,
    };
    let (a, bb) = (be32(b, matrix)?, be32(b, matrix + 4)?);
    let w = be32(b, matrix + 36)? >> 16;
    let h = be32(b, matrix + 40)? >> 16;
    if w == 0 || h == 0 {
        return None;
    }
    Some(if a == 0 && bb != 0 { (h, w) } else { (w, h) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    fn mvhd(scale: u32, duration: u32) -> Vec<u8> {
        let mut b = vec![0u8; 4 + 8];
        b.extend_from_slice(&scale.to_be_bytes());
        b.extend_from_slice(&duration.to_be_bytes());
        b.extend_from_slice(&[0u8; 80]);
        boxed(b"mvhd", &b)
    }

    fn tkhd(width: u32, height: u32, turned: bool) -> Vec<u8> {
        let mut b = vec![0u8; 40];
        let (a, c) = if turned { (0, 0x10000) } else { (0x10000, 0) };
        b.extend_from_slice(&u32::to_be_bytes(a));
        b.extend_from_slice(&u32::to_be_bytes(c));
        b.extend_from_slice(&[0u8; 28]);
        b.extend_from_slice(&(width << 16).to_be_bytes());
        b.extend_from_slice(&(height << 16).to_be_bytes());
        boxed(b"tkhd", &b)
    }

    fn mp4(moov_first: bool, track: Vec<u8>) -> Vec<u8> {
        let ftyp = boxed(b"ftyp", b"isom\0\0\x02\0isomiso2");
        let mdat = boxed(b"mdat", &[7u8; 100]);
        let mut moov_body = mvhd(1000, 12_400);
        moov_body.extend(boxed(b"trak", &track));
        let moov = boxed(b"moov", &moov_body);
        let mut v = ftyp;
        if moov_first {
            v.extend(moov);
            v.extend(mdat);
        } else {
            v.extend(mdat);
            v.extend(moov);
        }
        v
    }

    /// A file written for one test, removed again when it goes out of scope.
    struct TempFile(std::path::PathBuf);

    impl std::ops::Deref for TempFile {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn file(name: &str, bytes: &[u8]) -> TempFile {
        let p = std::env::temp_dir().join(format!("chatcli-video-{}-{name}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        TempFile(p)
    }

    #[test]
    fn header_gives_length_and_size_wherever_moov_sits() {
        for moov_first in [true, false] {
            let p = file(
                &format!("a{moov_first}.mp4"),
                &mp4(moov_first, tkhd(1920, 1080, false)),
            );
            assert_eq!(
                probe(&p),
                VideoInfo {
                    seconds: Some(12),
                    width: Some(1920),
                    height: Some(1080)
                }
            );
        }
    }

    #[test]
    fn a_zero_length_in_the_header_is_unknown() {
        let mut moov = mvhd(1000, 0);
        moov.extend(boxed(b"trak", &tkhd(640, 360, false)));
        let mut v = boxed(b"ftyp", b"isom\0\0\x02\0isomiso2");
        v.extend(boxed(b"moov", &moov));
        let info = probe(&file("fragmented.mp4", &v));
        assert_eq!(info.seconds, None);
        assert_eq!((info.width, info.height), (Some(640), Some(360)));

        let mut moov = mvhd(1000, u32::MAX);
        moov.extend(boxed(b"trak", &tkhd(640, 360, false)));
        let mut v = boxed(b"ftyp", b"isom\0\0\x02\0isomiso2");
        v.extend(boxed(b"moov", &moov));
        assert_eq!(probe(&file("live.mp4", &v)).seconds, None);
    }

    #[test]
    fn a_version_one_header_has_64_bit_lengths() {
        let v1 = |duration: u64| {
            let mut b = vec![1u8, 0, 0, 0];
            b.extend_from_slice(&[0u8; 16]);
            b.extend_from_slice(&1000u32.to_be_bytes());
            b.extend_from_slice(&duration.to_be_bytes());
            b
        };
        assert_eq!(mvhd_seconds(&v1(12_400)), Some(12));
        assert_eq!(mvhd_seconds(&v1(u64::MAX)), None, "all ones: not known yet");
        assert_eq!(mvhd_seconds(&v1(0)), None);
        // A clip shorter than half a second is a real length, not an unknown one.
        assert_eq!(mvhd_seconds(&v1(300)), Some(0));
    }

    #[test]
    fn a_turned_track_swaps_width_and_height() {
        let p = file("turned.mp4", &mp4(true, tkhd(1920, 1080, true)));
        let info = probe(&p);
        assert_eq!((info.width, info.height), (Some(1080), Some(1920)));
    }

    #[test]
    fn a_header_that_does_not_parse_gives_nothing() {
        let mut cut = mp4(false, tkhd(640, 360, false));
        cut.truncate(cut.len() - 20);
        assert_eq!(probe(&file("cut.mp4", &cut)), VideoInfo::default());
        assert_eq!(
            probe(&file("junk.mp4", b"not a video")),
            VideoInfo::default()
        );
        assert_eq!(probe(Path::new("missing.mp4")), VideoInfo::default());
    }

    #[test]
    fn only_the_mp4_family_with_an_ftyp_box_is_a_video() {
        let good = mp4(true, tkhd(2, 2, false));
        for (name, mime) in [
            ("p.mp4", "video/mp4"),
            ("p.M4V", "video/mp4"),
            ("p.mov", "video/mp4"),
            ("p.3gp", "video/3gpp"),
        ] {
            assert_eq!(playable_mime(&file(name, &good)), Some(mime), "{name}");
        }
        for name in ["p.mkv", "p.webm", "p.avi", "p.txt"] {
            assert_eq!(playable_mime(&file(name, &good)), None, "{name}");
        }
        // The extension alone is not enough.
        assert_eq!(playable_mime(&file("fake.mp4", b"RIFF....AVI LIST")), None);
        assert_eq!(playable_mime(&file("short.mp4", b"abc")), None);
    }
}
