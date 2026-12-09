//! The clipboard: copying a message's text, and attaching a picture that was copied. Everything
//! goes through a small trait so the rules are tested on a fake and never on the real clipboard.

use std::path::{Path, PathBuf};

use chatcli_core::media::MAX_PIXELS;

/// A picture on the clipboard: RGBA pixels, row by row.
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub bytes: Vec<u8>,
}

pub trait Clipboard {
    /// The text on the clipboard, None when there is none.
    fn text(&mut self) -> Option<String>;
    /// The picture on the clipboard, None when there is none.
    fn image(&mut self) -> Option<Rgba>;
    fn set_text(&mut self, text: &str) -> Result<(), String>;
}

/// The system clipboard, opened on first use. It stays open: on Linux the copied text is served
/// by this handle, so dropping it would take the text away.
#[derive(Default)]
pub struct System {
    board: Option<arboard::Clipboard>,
}

impl System {
    fn open(&mut self) -> Result<&mut arboard::Clipboard, String> {
        if self.board.is_none() {
            self.board = Some(
                arboard::Clipboard::new()
                    .map_err(|e| format!("cannot reach the clipboard ({e})"))?,
            );
        }
        self.board
            .as_mut()
            .ok_or_else(|| "cannot reach the clipboard".to_string())
    }
}

impl Clipboard for System {
    fn text(&mut self) -> Option<String> {
        self.open().ok()?.get_text().ok()
    }

    fn image(&mut self) -> Option<Rgba> {
        let img = self.open().ok()?.get_image().ok()?;
        Some(rgba_of(
            u32::try_from(img.width).ok()?,
            u32::try_from(img.height).ok()?,
            img.bytes,
        ))
    }

    fn set_text(&mut self, text: &str) -> Result<(), String> {
        self.open()?
            .set_text(text)
            .map_err(|e| format!("could not copy ({e})"))
    }
}

/// The picture as `Rgba`. One over the size limit keeps no pixels: it is refused from its
/// width and height, so the copy of a huge clipboard picture is never made.
fn rgba_of(w: u32, h: u32, bytes: std::borrow::Cow<'_, [u8]>) -> Rgba {
    let bytes = if u64::from(w) * u64::from(h) > MAX_PIXELS {
        Vec::new()
    } else {
        bytes.into_owned()
    };
    Rgba { w, h, bytes }
}

/// Ctrl+V: the copied picture to attach. None when there is nothing to attach: the clipboard
/// holds text (an ordinary paste, which the message box does itself), or holds no picture. A
/// picture over 25 megapixels is refused.
///
/// Call it on the window's thread, before the message box's own paste. The clipboard must never
/// be read from two threads at once: on Windows the clipboard hook the system loads into the
/// process (wtdccm.dll) corrupts the heap when two GetClipboardData calls overlap, and the
/// process dies with no panic to log. A worker reading here while the box pasted did exactly that.
pub fn copied_picture(clip: &mut dyn Clipboard) -> Result<Option<Rgba>, String> {
    if clip.text().is_some_and(|t| !t.trim().is_empty()) {
        return Ok(None);
    }
    let Some(img) = clip.image() else {
        return Ok(None);
    };
    if u64::from(img.w) * u64::from(img.h) > MAX_PIXELS {
        return Err("IMAGE TOO LARGE - pick a picture under 25 megapixels".to_string());
    }
    Ok(Some(img))
}

/// Saves a copied picture as a PNG named `paste-<ms>.png` in `dir` and returns where. Only the
/// file system is touched, so a worker can do it.
pub fn save_picture(img: Rgba, dir: &Path, now_ms: i64) -> Result<PathBuf, String> {
    let rgba = image::RgbaImage::from_raw(img.w, img.h, img.bytes).ok_or_else(|| {
        "The clipboard picture is not readable: attach a file instead.".to_string()
    })?;
    let path = dir.join(format!("paste-{now_ms}.png"));
    rgba.save_with_format(&path, image::ImageFormat::Png)
        .map_err(|e| {
            format!("Could not save the clipboard picture ({e}): check the data folder.")
        })?;
    Ok(path)
}

/// Deletes a clipboard picture the window is done with. Only a file the paste made (its name
/// starts `paste-`, directly in `dir`) is ever deleted, whatever is asked for.
pub fn remove_pasted(path: &Path, dir: &Path) -> bool {
    let ours = path.parent() == Some(dir)
        && path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("paste-"));
    ours && std::fs::remove_file(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        text: Option<String>,
        image: Option<(u32, u32)>,
    }

    impl Clipboard for Fake {
        fn text(&mut self) -> Option<String> {
            self.text.clone()
        }

        fn image(&mut self) -> Option<Rgba> {
            self.image.map(|(w, h)| Rgba {
                w,
                h,
                // A refused size never needs its pixels.
                bytes: vec![
                    200;
                    if w * h > 1_000_000 {
                        0
                    } else {
                        (w * h * 4) as usize
                    }
                ],
            })
        }

        fn set_text(&mut self, _text: &str) -> Result<(), String> {
            Ok(())
        }
    }

    fn temp(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("chatcli-gui-clip-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_copied_picture_is_saved_as_a_png_in_the_folder() {
        let dir = temp("save");
        let mut c = Fake {
            image: Some((4, 3)),
            ..Fake::default()
        };
        let picture = copied_picture(&mut c).unwrap().expect("a picture");
        let path = save_picture(picture, &dir, 1234).unwrap();
        assert_eq!(path, dir.join("paste-1234.png"));
        let back = image::open(&path).unwrap();
        assert_eq!((back.width(), back.height()), (4, 3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_on_the_clipboard_is_an_ordinary_paste_even_with_a_picture_beside_it() {
        let mut c = Fake {
            text: Some("cells".into()),
            image: Some((4, 3)),
        };
        assert!(copied_picture(&mut c).unwrap().is_none());
        // Blank text does not count as text.
        c.text = Some("  \n".into());
        assert!(copied_picture(&mut c).unwrap().is_some());
        // Nothing at all: nothing to attach, and no error.
        let mut empty = Fake::default();
        assert!(copied_picture(&mut empty).unwrap().is_none());
    }

    #[test]
    fn a_picture_over_25_megapixels_is_refused_before_anything_is_written() {
        let mut c = Fake {
            text: None,
            image: Some((5001, 5000)),
        };
        let err = copied_picture(&mut c).err().expect("refused");
        assert!(err.starts_with("IMAGE TOO LARGE"), "{err}");
    }

    #[test]
    fn a_huge_clipboard_picture_is_not_copied_and_a_normal_one_is() {
        let pixels = vec![7u8; 16];
        let big = rgba_of(5001, 5000, std::borrow::Cow::Borrowed(&pixels));
        assert_eq!((big.w, big.h, big.bytes.len()), (5001, 5000, 0));
        let ok = rgba_of(2, 2, std::borrow::Cow::Borrowed(&pixels));
        assert_eq!(ok.bytes, pixels);
    }

    #[test]
    fn only_paste_files_directly_in_the_folder_are_ever_deleted() {
        let dir = temp("trash");
        let other = dir.join("elsewhere");
        std::fs::create_dir_all(&other).unwrap();
        let mine = dir.join("paste-1.png");
        let not_mine = dir.join("holiday.png");
        let outside = other.join("paste-2.png");
        for p in [&mine, &not_mine, &outside] {
            std::fs::write(p, b"x").unwrap();
        }
        assert!(remove_pasted(&mine, &dir));
        assert!(!remove_pasted(&not_mine, &dir), "another name stays");
        assert!(!remove_pasted(&outside, &dir), "another folder stays");
        assert!(!mine.exists() && not_mine.exists() && outside.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
