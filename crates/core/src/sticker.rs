//! Making a picture fit as a sticker. WhatsApp wants a 512 x 512 WebP, small; Teams has no
//! stickers, so there the picture goes inline and small. Pure and blocking: the backends run it
//! on a worker thread. A picture that cannot be made a valid sticker is refused with a reason
//! that starts `STICKER REFUSED`, and nothing is sent.

use std::io::Cursor;
use std::path::Path;

use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageBuffer, ImageFormat, Rgba, RgbaImage};

use crate::media::{open_picture, PreparedImage};
use crate::Result;

/// A WhatsApp sticker is this many pixels on each side.
pub const STICKER_PX: u32 = 512;
/// The phones show a sticker over this size broken, so it is never sent.
pub const STICKER_MAX_BYTES: usize = 100 * 1024;
/// A Teams sticker goes inline at most this many pixels on its long side.
pub const INLINE_PX: u32 = 160;

/// The inner sizes tried, largest first, until the lossless result fits the limit.
const STEPS: [u32; 7] = [512, 448, 384, 320, 256, 192, 128];

/// The reason text for a picture that cannot be a sticker.
fn refused(why: &str) -> String {
    format!("STICKER REFUSED - {why}")
}

/// What the picture opener's sentence says, in the sticker notice's words.
fn reason(e: &str) -> String {
    if e == "FILE NOT FOUND" {
        refused("file not found")
    } else if e.starts_with("IMAGE TOO LARGE") {
        refused("picture over 25 megapixels")
    } else if e.starts_with("That file is not") {
        refused("not a PNG, JPEG, GIF or WebP picture")
    } else {
        refused(e.trim_end_matches('.'))
    }
}

/// `w` by `h` scaled so its long side is `side`, the shape kept.
fn scaled(w: u32, h: u32, side: u32) -> (u32, u32) {
    let long = u64::from(w.max(h).max(1));
    let part = |n: u32| ((u64::from(n) * u64::from(side) + long / 2) / long).max(1) as u32;
    (part(w), part(h))
}

/// A picture with its colours weighted by their alpha, 16 bits per channel: 8 bits lose most of
/// the colour of faint pixels.
type Premultiplied = ImageBuffer<Rgba<u16>, Vec<u16>>;

fn premultiplied(img: &RgbaImage) -> Premultiplied {
    ImageBuffer::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let a = u32::from(p[3]) * 257;
        let c = |i: usize| ((u32::from(p[i]) * 257 * a + 32_767) / 65_535) as u16;
        Rgba([c(0), c(1), c(2), a as u16])
    })
}

/// `img` resized with its colours weighted by their alpha, so the black of fully transparent
/// pixels never leaks into the visible edge.
fn resize_alpha(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if img.dimensions() == (w, h) {
        return cleared(img);
    }
    resize_premultiplied(&premultiplied(img), w, h)
}

/// `img` as it is, except that a fully transparent pixel keeps no colour: what an editor left
/// under it never leaves the PC, and it does not cost bytes.
fn cleared(img: &RgbaImage) -> RgbaImage {
    let mut out = img.clone();
    for p in out.pixels_mut().filter(|p| p[3] == 0) {
        *p = Rgba([0, 0, 0, 0]);
    }
    out
}

/// `pre` resized to `w` by `h`, its colours back to plain ones.
fn resize_premultiplied(pre: &Premultiplied, w: u32, h: u32) -> RgbaImage {
    let out = imageops::resize(pre, w, h, FilterType::Lanczos3);
    RgbaImage::from_fn(w, h, |x, y| {
        let p = out.get_pixel(x, y);
        let a = u32::from(p[3]);
        if a == 0 {
            return Rgba([0, 0, 0, 0]);
        }
        let c = |i: usize| ((u32::from(p[i]) * 65_535 + a / 2) / a / 257).min(255) as u8;
        Rgba([c(0), c(1), c(2), ((a + 128) / 257).min(255) as u8])
    })
}

/// The picture at `inner` pixels on its long side, centred on a transparent square canvas.
/// `pre` is `img` premultiplied, made once for every size tried.
fn on_canvas(img: &RgbaImage, pre: &Premultiplied, inner: u32) -> RgbaImage {
    let (w, h) = scaled(img.width(), img.height(), inner);
    let small = if img.dimensions() == (w, h) {
        cleared(img)
    } else {
        resize_premultiplied(pre, w, h)
    };
    let mut canvas = RgbaImage::new(STICKER_PX, STICKER_PX);
    imageops::replace(
        &mut canvas,
        &small,
        i64::from((STICKER_PX - w) / 2),
        i64::from((STICKER_PX - h) / 2),
    );
    canvas
}

/// The 512 x 512 lossless WebP of `img`, stepped down in size until it is at most `max_bytes`.
/// None when even the smallest step is over.
fn fit_webp(img: &RgbaImage, max_bytes: usize) -> Result<Option<Vec<u8>>> {
    let pre = premultiplied(img);
    for inner in STEPS {
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(on_canvas(img, &pre, inner))
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::WebP)
            .map_err(|e| refused(&format!("could not encode the picture ({e})")))?;
        if bytes.len() <= max_bytes {
            return Ok(Some(bytes));
        }
    }
    Ok(None)
}

/// A picture as the sticker WhatsApp takes: WebP, 512 x 512, the shape kept with transparent
/// padding, at most `STICKER_MAX_BYTES`. A GIF or WebP gives its first frame; EXIF is dropped.
pub fn prepare_whatsapp(path: &Path) -> Result<PreparedImage> {
    prepare_whatsapp_within(path, STICKER_MAX_BYTES)
}

/// `prepare_whatsapp` with the byte limit given (the tests use a small one).
pub fn prepare_whatsapp_within(path: &Path, max_bytes: usize) -> Result<PreparedImage> {
    let (img, _) = open_picture(path).map_err(|e| reason(&e))?;
    match fit_webp(&img.to_rgba8(), max_bytes)? {
        Some(bytes) => Ok(PreparedImage {
            bytes,
            mime: "image/webp",
            width: STICKER_PX,
            height: STICKER_PX,
        }),
        None => Err(refused(
            "too detailed to fit 100 KB, pick a simpler picture",
        )),
    }
}

/// A picture for Teams: a PNG at most `INLINE_PX` on its long side, the shape kept, never
/// enlarged.
pub fn prepare_inline(path: &Path) -> Result<PreparedImage> {
    let (img, _) = open_picture(path).map_err(|e| reason(&e))?;
    let img = img.to_rgba8();
    let (w, h) = if img.width().max(img.height()) > INLINE_PX {
        scaled(img.width(), img.height(), INLINE_PX)
    } else {
        (img.width(), img.height())
    };
    let small = resize_alpha(&img, w, h);
    let mut bytes = Vec::new();
    DynamicImage::ImageRgba8(small)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .map_err(|e| refused(&format!("could not encode the picture ({e})")))?;
    Ok(PreparedImage {
        bytes,
        mime: "image/png",
        width: w,
        height: h,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("chatcli-sticker-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A photo-like picture: smooth colour fields with a little noise.
    fn photo(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let n = ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) % 5) as u8;
            Rgba([
                (40.0 + 180.0 * fx) as u8 + n,
                (60.0 + 120.0 * fy) as u8 + n,
                (200.0 - 100.0 * fx * fy) as u8 + n,
                255,
            ])
        })
    }

    /// Every pixel different: lossless cannot squeeze it.
    fn noise(w: u32, h: u32) -> RgbaImage {
        let mut seed = 0x9e37_79b9_u32;
        RgbaImage::from_fn(w, h, |_, _| {
            let mut next = || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed >> 8) as u8
            };
            Rgba([next(), next(), next(), 255])
        })
    }

    fn save(dir: &Path, name: &str, img: &RgbaImage) -> std::path::PathBuf {
        let path = dir.join(name);
        DynamicImage::ImageRgba8(img.clone())
            .save_with_format(&path, ImageFormat::Png)
            .unwrap();
        path
    }

    /// The box of pixels that are not transparent.
    fn painted(img: &RgbaImage) -> (u32, u32) {
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        for (x, y, p) in img.enumerate_pixels() {
            if p[3] > 0 {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
        (x1 - x0 + 1, y1 - y0 + 1)
    }

    #[test]
    fn a_large_photo_comes_out_512_square_under_100_kb_with_its_shape_and_transparent_padding() {
        let dir = temp("photo");
        let path = save(&dir, "big.png", &photo(2000, 1500));
        let got = prepare_whatsapp(&path).expect("a photo fits");
        println!("photo sticker: {} bytes", got.bytes.len());
        assert_eq!((got.width, got.height, got.mime), (512, 512, "image/webp"));
        assert!(got.bytes.len() <= STICKER_MAX_BYTES, "{}", got.bytes.len());
        assert_eq!(&got.bytes[..4], b"RIFF");
        assert_eq!(&got.bytes[8..12], b"WEBP");
        let back = image::load_from_memory_with_format(&got.bytes, ImageFormat::WebP)
            .unwrap()
            .to_rgba8();
        assert_eq!(back.dimensions(), (512, 512));
        // 4:3 kept: the painted part is wider than tall by about a third, the rest is clear.
        let (w, h) = painted(&back);
        assert!(
            w > h && (w as f32 / h as f32 - 4.0 / 3.0).abs() < 0.05,
            "{w}x{h}"
        );
        assert_eq!(back.get_pixel(0, 0)[3], 0, "corner is transparent");
        assert_eq!(back.get_pixel(256, 0)[3], 0, "top edge is padding");
        assert_eq!(
            back.get_pixel(256, 256)[3],
            255,
            "the middle is the picture"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_small_picture_is_scaled_up_and_a_tall_one_keeps_its_shape() {
        let dir = temp("shapes");
        let small = save(
            &dir,
            "small.png",
            &RgbaImage::from_pixel(64, 64, Rgba([10, 200, 30, 255])),
        );
        let got = prepare_whatsapp(&small).unwrap();
        let back = image::load_from_memory(&got.bytes).unwrap().to_rgba8();
        assert_eq!(painted(&back), (512, 512), "a square fills the sticker");
        let tall = save(
            &dir,
            "tall.png",
            &RgbaImage::from_pixel(300, 600, Rgba([200, 20, 30, 255])),
        );
        let got = prepare_whatsapp(&tall).unwrap();
        let back = image::load_from_memory(&got.bytes).unwrap().to_rgba8();
        let (w, h) = painted(&back);
        assert!(h >= 510 && (w as f32 - 256.0).abs() <= 2.0, "{w}x{h}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_over_the_limit_is_shrunk_and_one_that_cannot_fit_is_refused() {
        let dir = temp("limit");
        let path = save(&dir, "noise.png", &noise(600, 600));
        // Every step costs about 3 bytes a pixel: the full size is far over 100 KB, so the
        // picture is stepped down until it fits.
        let got = prepare_whatsapp(&path).expect("noise fits once it is small enough");
        println!("noise sticker: {} bytes", got.bytes.len());
        assert!(got.bytes.len() <= STICKER_MAX_BYTES);
        let back = image::load_from_memory(&got.bytes).unwrap().to_rgba8();
        assert_eq!(back.dimensions(), (512, 512));
        assert!(painted(&back).0 < 512, "it was shrunk inside the canvas");
        // A limit nothing can meet: refused, with the notice's word first.
        let e = prepare_whatsapp_within(&path, 200).unwrap_err();
        assert!(e.starts_with("STICKER REFUSED - "), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_a_picture_is_refused_by_name() {
        let dir = temp("refuse");
        let text = dir.join("notes.png");
        std::fs::write(&text, b"not a picture").unwrap();
        let e = prepare_whatsapp(&text).unwrap_err();
        assert_eq!(e, "STICKER REFUSED - not a PNG, JPEG, GIF or WebP picture");
        let e = prepare_whatsapp(&dir.join("gone.png")).unwrap_err();
        assert_eq!(e, "STICKER REFUSED - file not found");
        assert!(prepare_inline(&text)
            .unwrap_err()
            .starts_with("STICKER REFUSED"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_gif_gives_its_first_frame_as_a_sticker() {
        let dir = temp("gif");
        let path = dir.join("one.gif");
        DynamicImage::ImageRgba8(photo(40, 30))
            .save_with_format(&path, ImageFormat::Gif)
            .unwrap();
        let got = prepare_whatsapp(&path).unwrap();
        assert_eq!((got.width, got.height), (512, 512));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edge_beside_transparency_keeps_its_colour_when_resized() {
        // Left half opaque red, right half fully transparent black.
        let img = RgbaImage::from_fn(200, 200, |x, _| {
            if x < 100 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 0, 0, 0])
            }
        });
        let small = resize_alpha(&img, 50, 50);
        for (_, _, p) in small.enumerate_pixels() {
            if p[3] > 0 {
                assert!(p[0] >= 250 && p[1] <= 5 && p[2] <= 5, "{p:?}");
            }
        }
        let dir = temp("edge");
        let path = save(&dir, "edge.png", &img);
        let got = prepare_inline(&path).unwrap();
        let back = image::load_from_memory(&got.bytes).unwrap().to_rgba8();
        assert!(back.pixels().all(|p| p[3] == 0 || p[0] >= 250));
        let got = prepare_whatsapp(&path).unwrap();
        let back = image::load_from_memory(&got.bytes).unwrap().to_rgba8();
        assert!(
            back.pixels().all(|p| p[3] < 8 || p[0] >= 240),
            "whatsapp edge"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn faint_pixels_keep_their_colour_when_the_size_stays_and_when_it_changes() {
        let img = RgbaImage::from_fn(20, 20, |x, y| Rgba([100, 50, 20, ((x + y) * 6) as u8]));
        // The same size keeps every visible pixel as it is; a fully transparent one (here the
        // top-left corner) keeps no colour.
        let want = RgbaImage::from_fn(20, 20, |x, y| match (x, y) {
            (0, 0) => Rgba([0, 0, 0, 0]),
            _ => *img.get_pixel(x, y),
        });
        assert_eq!(resize_alpha(&img, 20, 20), want);
        let dir = temp("faint");
        let path = save(&dir, "faint.png", &img);
        let got = prepare_inline(&path).unwrap();
        let back = image::load_from_memory(&got.bytes).unwrap().to_rgba8();
        assert_eq!(back, want);
        let flat = RgbaImage::from_pixel(200, 200, Rgba([100, 50, 20, 8]));
        let small = resize_alpha(&flat, 50, 50);
        for p in small.pixels() {
            assert!(
                p[3] == 8
                    && p[0].abs_diff(100) <= 2
                    && p[1].abs_diff(50) <= 2
                    && p[2].abs_diff(20) <= 2,
                "{p:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_teams_copy_is_at_most_160_on_its_long_side_and_never_enlarged() {
        let dir = temp("inline");
        let big = save(&dir, "big.png", &photo(1200, 600));
        let got = prepare_inline(&big).unwrap();
        assert_eq!((got.width, got.height, got.mime), (160, 80, "image/png"));
        let back = image::load_from_memory(&got.bytes).unwrap();
        assert_eq!((back.width(), back.height()), (160, 80));
        let tiny = save(&dir, "tiny.png", &photo(20, 10));
        let got = prepare_inline(&tiny).unwrap();
        assert_eq!((got.width, got.height), (20, 10));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
