//! The WhatsApp pairing code as a picture: black modules on white with the four-module quiet zone
//! scanners need, each module a whole number of pixels so its edges stay sharp.

use qrcode::{Color, QrCode};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// Modules of white around the code.
const QUIET: usize = 4;
/// The picture is made as large as this many pixels allow, but never smaller than one pixel a
/// module.
const TARGET_PX: usize = 224;

/// Black-and-white pixels of `code` (None when the text cannot be a code): width, height and
/// RGBA bytes.
fn pixels(code: &str) -> Option<(u32, u32, Vec<u8>)> {
    let qr = QrCode::new(code.as_bytes()).ok()?;
    let side = qr.width();
    let total = side + 2 * QUIET;
    let scale = (TARGET_PX / total).max(1);
    let px = total * scale;
    let colors = qr.to_colors();
    let mut out = vec![255u8; px * px * 4];
    for y in 0..px {
        for x in 0..px {
            let (mx, my) = (x / scale, y / scale);
            let dark = mx >= QUIET
                && my >= QUIET
                && mx < QUIET + side
                && my < QUIET + side
                && colors[(my - QUIET) * side + (mx - QUIET)] == Color::Dark;
            if dark {
                let at = (y * px + x) * 4;
                out[at..at + 3].fill(0);
            }
        }
    }
    Some((px as u32, px as u32, out))
}

/// The code as an image, or an empty one when it cannot be drawn.
pub fn image(code: &str) -> Image {
    let Some((w, h, bytes)) = pixels(code) else {
        return Image::default();
    };
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&bytes, w, h);
    Image::from_rgba8(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "2@demo-sample-payload-not-a-real-link-code,AAAA,BBBB,CCCC";

    fn dark(bytes: &[u8], px: usize, x: usize, y: usize) -> bool {
        bytes[(y * px + x) * 4] == 0
    }

    #[test]
    fn the_code_is_black_on_white_with_a_quiet_zone() {
        let (w, h, bytes) = pixels(SAMPLE).expect("a code");
        assert_eq!(w, h);
        let px = w as usize;
        assert!(px <= TARGET_PX && px > 100, "{px}");
        assert!(bytes.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        let quiet = px * QUIET / (QrCode::new(SAMPLE).unwrap().width() + 2 * QUIET);
        for i in 0..quiet {
            for j in 0..px {
                assert!(
                    !dark(&bytes, px, i, j) && !dark(&bytes, px, j, i),
                    "{i},{j}"
                );
                assert!(!dark(&bytes, px, px - 1 - i, j) && !dark(&bytes, px, j, px - 1 - i));
            }
        }
        // Every code starts with a dark finder square in the top left corner.
        assert!(dark(&bytes, px, quiet + 1, quiet + 1));
        assert!(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] == p[1] && p[1] == p[2]));
    }

    #[test]
    fn modules_are_whole_pixels() {
        let (w, _, bytes) = pixels(SAMPLE).expect("a code");
        let px = w as usize;
        let side = QrCode::new(SAMPLE).unwrap().width();
        let scale = px / (side + 2 * QUIET);
        assert_eq!(scale * (side + 2 * QUIET), px);
        for my in 0..side {
            for mx in 0..side {
                let first = dark(&bytes, px, (QUIET + mx) * scale, (QUIET + my) * scale);
                for dy in 0..scale {
                    for dx in 0..scale {
                        let (x, y) = ((QUIET + mx) * scale + dx, (QUIET + my) * scale + dy);
                        assert_eq!(dark(&bytes, px, x, y), first);
                    }
                }
            }
        }
    }

    #[test]
    fn text_that_is_too_long_for_a_code_gives_an_empty_image() {
        assert!(pixels(&"x".repeat(10_000)).is_none());
        assert_eq!(image(&"x".repeat(10_000)).size().width, 0);
        assert!(image(SAMPLE).size().width > 0);
    }
}
