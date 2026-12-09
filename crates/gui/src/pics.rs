//! Pictures and downloaded files in the window: what state each attachment is in, how a picture
//! is decoded and fitted, and the bounded caches that hold the decoded pixels. Plain data and
//! plain functions: the decoding runs on the worker thread the driver starts, and only pixels
//! (`SharedPixelBuffer`, which may cross threads) come back.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::path::{Path, PathBuf};

use chatcli_core::media::MAX_PIXELS;
use slint::{Rgba8Pixel, SharedPixelBuffer};

/// The largest a picture is drawn in a message, in logical pixels.
pub const THUMB_MAX_W: u32 = 360;
pub const THUMB_MAX_H: u32 = 280;
/// Profile photos are stored 96 pixels square and drawn smaller.
pub const AVATAR_PX: u32 = chatcli_core::media::AVATAR_PX;

/// Pictures kept per network. At the largest size a thumbnail is about 400 KB, so this holds
/// the memory near 20 MB however long the window runs.
pub const THUMBS_KEPT: usize = 48;
/// Profile photos kept per network (about 37 KB each).
const AVATARS_KEPT: usize = 256;
/// The side panel's Media tab draws small squares: pictures are read down to this size (about
/// 65 KB each) and this many are kept per network.
pub const CELL_PX: u32 = 128;
const CELLS_KEPT: usize = 200;

/// The same sentences the terminal app gives a picture it cannot show.
pub const TOO_LARGE: &str = "IMAGE TOO LARGE";
const NOT_A_PICTURE: &str = "PREVIEW FAILED - not a picture the viewer can read";

/// One attachment of one message in one chat.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MediaKey {
    pub chat: String,
    pub msg: String,
    pub idx: u32,
}

/// What to do when a download finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Nothing,
    /// Open it in its app.
    Open,
    /// Show its thumbnail.
    View,
    /// Play it (audio).
    Play,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Fetch {
    #[default]
    Idle,
    Downloading(Then),
    /// In the media cache.
    Ready(PathBuf),
    /// The backend could not fetch it. With `fallback`, the file has a web address the browser
    /// can be sent to (behind the usual link question).
    Failed {
        reason: String,
        fallback: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Hidden,
    /// The file is being decoded on the worker thread.
    Decoding,
    /// The thumbnail is in the cache.
    Shown,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Item {
    pub fetch: Fetch,
    pub view: View,
    /// The file was handed to its app.
    pub opened: bool,
    /// An audio file the player could not decode: the card says so and offers the app.
    pub cannot_play: bool,
}

/// A decoded picture: its size on screen and its pixels.
#[derive(Debug, Clone)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub px: SharedPixelBuffer<Rgba8Pixel>,
}

/// Decoded pictures by key, oldest dropped first once `cap` is reached.
pub struct PicCache<K> {
    cap: usize,
    order: VecDeque<K>,
    map: HashMap<K, Picture>,
}

impl<K: Hash + Eq + Clone> PicCache<K> {
    pub fn new(cap: usize) -> PicCache<K> {
        PicCache {
            cap,
            order: VecDeque::new(),
            map: HashMap::new(),
        }
    }

    pub fn get(&self, key: &K) -> Option<&Picture> {
        self.map.get(key)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Keeps `pic` under `key` (replacing an older one) and returns the keys it pushed out, so
    /// whoever tracks them can say they are gone.
    pub fn insert(&mut self, key: K, pic: Picture) -> Vec<K> {
        if self.map.insert(key.clone(), pic).is_some() {
            self.order.retain(|k| *k != key);
        }
        self.order.push_back(key);
        let mut evicted = Vec::new();
        while self.order.len() > self.cap {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
                evicted.push(old);
            }
        }
        evicted
    }
}

/// What is playing, and where: one at a time in the whole window. Held by the network the
/// message belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Now {
    pub key: MediaKey,
    /// Which play this is: the player's answers carry it back.
    pub serial: u64,
    pub state: NowState,
    pub pos_ms: u64,
    /// 0 until the player has decoded the file.
    pub len_ms: u64,
    /// A voice note: the speed button works.
    pub voice: bool,
    /// Who sent it and in which chat, for the strip shown over other chats.
    pub who: String,
    /// When the message was sent: a click on the strip finds it again with this.
    pub ts: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NowState {
    /// Being downloaded; it plays when it arrives.
    Fetching,
    Playing,
    Paused,
}

/// Everything media-related one network holds.
pub struct NetMedia {
    pub items: HashMap<MediaKey, Item>,
    /// Pictures already asked for by themselves this run: never asked twice.
    pub auto_tried: HashSet<MediaKey>,
    pub thumbs: PicCache<MediaKey>,
    /// The side panel's small pictures, and the ones already asked for this run (a picture that
    /// cannot be read, or was pushed out, is not read again by itself).
    pub cells: PicCache<MediaKey>,
    pub cells_tried: HashSet<MediaKey>,
    /// Profile photos by person id.
    pub photos: PicCache<String>,
    /// What plays now, when it is one of this network's.
    pub now: Option<Now>,
    /// The speed voice notes play at (tenths): kept from one note to the next.
    pub speed: u8,
}

impl Default for NetMedia {
    fn default() -> NetMedia {
        NetMedia {
            items: HashMap::new(),
            auto_tried: HashSet::new(),
            thumbs: PicCache::new(THUMBS_KEPT),
            cells: PicCache::new(CELLS_KEPT),
            cells_tried: HashSet::new(),
            photos: PicCache::new(AVATARS_KEPT),
            now: None,
            speed: 10,
        }
    }
}

impl NetMedia {
    pub fn entry(&mut self, key: MediaKey) -> &mut Item {
        self.items.entry(key).or_default()
    }

    pub fn get(&self, key: &MediaKey) -> Option<&Item> {
        self.items.get(key)
    }
}

/// The size a `w` by `h` picture is drawn at inside `max_w` by `max_h`: the same shape, never
/// larger than it is.
pub fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w == 0 || h == 0 || (w <= max_w && h <= max_h) {
        return (w, h);
    }
    let (w, h, mw, mh) = (
        u64::from(w),
        u64::from(h),
        u64::from(max_w),
        u64::from(max_h),
    );
    // The tighter of the two limits decides; the other side follows, rounded to nearest.
    let (tw, th) = if w * mh >= h * mw {
        (mw, (h * mw + w / 2) / w)
    } else {
        ((w * mh + h / 2) / h, mh)
    };
    (tw.max(1) as u32, th.max(1) as u32)
}

/// Reads a picture file and scales it to fit `max_w` by `max_h`. A file over `max_bytes`, or a
/// picture over 25 megapixels, is refused from its header before any pixel is decoded, so a
/// small file that claims a huge picture costs nothing. The EXIF rotation is applied.
pub fn decode(path: &Path, max_bytes: u64, max_w: u32, max_h: u32) -> Result<Picture, String> {
    use image::imageops::FilterType;
    use image::{DynamicImage, ImageDecoder, ImageReader, Limits};

    let meta = std::fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "FILE NOT FOUND".to_string()
        } else {
            "PREVIEW FAILED - cannot read the saved file".to_string()
        }
    })?;
    if meta.len() > max_bytes {
        return Err(TOO_LARGE.to_string());
    }
    let mut reader = ImageReader::open(path)
        .map_err(|_| NOT_A_PICTURE.to_string())?
        .with_guessed_format()
        .map_err(|_| NOT_A_PICTURE.to_string())?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| NOT_A_PICTURE.to_string())?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(TOO_LARGE.to_string());
    }
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|_| NOT_A_PICTURE.to_string())?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    let (tw, th) = fit(img.width(), img.height(), max_w, max_h);
    if (tw, th) != (img.width(), img.height()) {
        img = img.resize_exact(tw, th, FilterType::Triangle);
    }
    let rgba = img.to_rgba8();
    Ok(Picture {
        w: rgba.width(),
        h: rgba.height(),
        px: SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()),
    })
}

#[cfg(test)]
mod tests {
    use image::{ImageFormat, Rgba, RgbaImage};

    use super::*;

    fn pic(n: u32) -> Picture {
        Picture {
            w: n,
            h: n,
            px: SharedPixelBuffer::new(n, n),
        }
    }

    #[test]
    fn a_picture_is_fitted_keeping_its_shape_and_never_enlarged() {
        assert_eq!(fit(100, 50, 360, 280), (100, 50), "small stays small");
        assert_eq!(fit(360, 280, 360, 280), (360, 280), "exactly the box");
        assert_eq!(fit(720, 560, 360, 280), (360, 280));
        assert_eq!(
            fit(1920, 1080, 360, 280),
            (360, 203),
            "wide: the width decides"
        );
        assert_eq!(
            fit(1080, 1920, 360, 280),
            (158, 280),
            "tall: the height decides"
        );
        assert_eq!(fit(4000, 10, 360, 280), (360, 1), "a sliver keeps one row");
        assert_eq!(fit(0, 10, 360, 280), (0, 10), "nothing to scale");
        assert_eq!(fit(192, 120, 96, 96), (96, 60));
    }

    #[test]
    fn the_cache_holds_a_fixed_number_and_names_what_it_dropped() {
        let mut c: PicCache<u32> = PicCache::new(2);
        assert!(c.insert(1, pic(1)).is_empty());
        assert!(c.insert(2, pic(2)).is_empty());
        assert_eq!(c.insert(3, pic(3)), vec![1], "the oldest goes");
        assert_eq!((c.len(), c.get(&1).is_none()), (2, true));
        // Putting a key in again replaces it and makes it the newest, so the other goes next.
        assert!(c.insert(2, pic(9)).is_empty());
        assert_eq!(c.get(&2).map(|p| p.w), Some(9));
        assert_eq!(c.insert(4, pic(4)), vec![3]);
        assert_eq!(c.len(), 2);
    }

    fn temp(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("chatcli-gui-pics-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_file_is_decoded_to_the_fitted_size_and_bad_files_say_why() {
        let dir = temp("decode");
        let big = dir.join("big.png");
        RgbaImage::from_pixel(720, 560, Rgba([10, 20, 30, 255]))
            .save_with_format(&big, ImageFormat::Png)
            .unwrap();
        let p = decode(&big, 10 << 20, THUMB_MAX_W, THUMB_MAX_H).unwrap();
        assert_eq!((p.w, p.h), (360, 280));
        assert_eq!((p.px.width(), p.px.height()), (360, 280));
        assert_eq!(p.px.as_slice()[0].r, 10);

        let small = dir.join("small.png");
        RgbaImage::from_pixel(20, 10, Rgba([1, 2, 3, 255]))
            .save_with_format(&small, ImageFormat::Png)
            .unwrap();
        let p = decode(&small, 10 << 20, THUMB_MAX_W, THUMB_MAX_H).unwrap();
        assert_eq!((p.w, p.h), (20, 10), "never enlarged");

        assert_eq!(decode(&big, 100, 360, 280).unwrap_err(), TOO_LARGE);
        let text = dir.join("notes.png");
        std::fs::write(&text, b"not a picture at all").unwrap();
        assert_eq!(decode(&text, 1 << 20, 360, 280).unwrap_err(), NOT_A_PICTURE);
        assert_eq!(
            decode(&dir.join("none.png"), 1 << 20, 360, 280).unwrap_err(),
            "FILE NOT FOUND"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_network_holds_no_media() {
        let m = NetMedia::default();
        assert!(m.items.is_empty() && m.auto_tried.is_empty() && m.thumbs.len() == 0);
    }
}
