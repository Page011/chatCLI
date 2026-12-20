//! The sticker library: a folder of pictures, each one a sticker named by its file name without
//! the extension. Pure file and list handling, no window: listing the folder, matching what is
//! typed after a colon, copying a chosen file in, and the cache of the small pictures the lists
//! show. The pictures are read on the worker thread the driver starts; only the pixels come back.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::pics::{PicCache, Picture};

/// The most stickers the library lists. A folder with more is cut here (ponytail: the list is
/// read whole each time the folder changes; paging it is for a library this big).
pub const LIBRARY_MAX: usize = 2000;
/// Small pictures kept: enough for the biggest library.
const THUMBS_KEPT: usize = LIBRARY_MAX;
/// The side of the squares the lists draw, in pixels as decoded (drawn smaller or the same).
pub const THUMB_PX: u32 = 96;
/// Most sticker rows the `:` list shows.
pub const SUGGESTIONS: usize = 6;

/// Picture endings the library reads. The file's first bytes are checked too when one is added.
const ENDINGS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
const GIF: &str = "gif";

/// One sticker of the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sticker {
    /// The file name without its ending: what `:name` matches.
    pub name: String,
    pub path: PathBuf,
    /// The path with the file's size and time: a changed file is another key, so its small
    /// picture is made again.
    pub key: String,
}

fn is_picture_ending(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| e == GIF || ENDINGS.contains(&e.as_str()))
}

fn millis(t: SystemTime) -> u128 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// The library: its folder, the listing, and the small pictures made so far.
pub struct Library {
    dir: Option<PathBuf>,
    list: Vec<Sticker>,
    /// The folder's own time when it was last listed: the listing is read again only when it
    /// changes (a file added or removed).
    listed_at: Option<SystemTime>,
    thumbs: PicCache<String>,
    /// Pictures already asked for: one that cannot be read is not asked for again.
    tried: HashSet<String>,
}

impl Library {
    pub fn new(dir: Option<PathBuf>) -> Library {
        Library {
            dir,
            list: Vec::new(),
            listed_at: None,
            thumbs: PicCache::new(THUMBS_KEPT),
            tried: HashSet::new(),
        }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Reads the folder again when it changed since the last look. A missing folder is an empty
    /// library, not an error: it is made when the first sticker is added.
    pub fn refresh(&mut self) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let stamp = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
        if self.listed_at.is_some() && stamp == self.listed_at {
            return;
        }
        self.listed_at = stamp;
        self.list = list_folder(&dir);
    }

    /// Every sticker, by name.
    #[cfg(test)]
    pub fn all(&self) -> &[Sticker] {
        &self.list
    }

    /// The stickers whose name starts with `query`, then those that contain it, each group by
    /// name; case does not matter. At most `limit`. A blank query lists them all.
    pub fn matching(&self, query: &str, limit: usize) -> Vec<&Sticker> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return self.list.iter().take(limit).collect();
        }
        let (mut first, mut then): (Vec<&Sticker>, Vec<&Sticker>) = (Vec::new(), Vec::new());
        for s in &self.list {
            let name = s.name.to_lowercase();
            if name.starts_with(&q) {
                first.push(s);
            } else if name.contains(&q) {
                then.push(s);
            }
        }
        first.extend(then);
        first.truncate(limit);
        first
    }

    pub fn thumb(&self, key: &str) -> Option<&Picture> {
        self.thumbs.get(&key.to_string())
    }

    /// A small picture came back from the worker. None keeps the placeholder.
    pub fn thumb_ready(&mut self, key: String, result: Result<Picture, String>) {
        if let Ok(pic) = result {
            self.thumbs.insert(key, pic);
        }
    }

    /// The stickers in `shown` that have no small picture yet and were not asked for: marked as
    /// asked and returned, so the driver reads them.
    pub fn wanted<'a>(&mut self, shown: impl Iterator<Item = &'a Sticker>) -> Vec<Sticker> {
        let mut out = Vec::new();
        for s in shown {
            if self.thumbs.get(&s.key).is_none() && self.tried.insert(s.key.clone()) {
                out.push(s.clone());
            }
        }
        out
    }

    /// Copies `from` into the library as `name.ext` (never over a file with that name; a number
    /// is added instead), making the folder if need be. Returns the sticker's name. Refuses what
    /// is not a PNG, JPEG, WebP or GIF picture.
    pub fn add(&mut self, from: &Path) -> Result<String, String> {
        let Some(dir) = self.dir.clone() else {
            return Err("STICKER FOLDER UNKNOWN - no settings folder to keep stickers in".into());
        };
        let file = from.file_name().map(|n| n.to_string_lossy().into_owned());
        let (Some(file), true) = (file, is_picture_ending(from)) else {
            return Err("STICKER REFUSED - not a PNG, JPEG, WebP or GIF picture".into());
        };
        if chatcli_core::media::kind_for_path(from) != chatcli_core::model::MediaKind::Image {
            return Err("STICKER REFUSED - not a PNG, JPEG, WebP or GIF picture".into());
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("STICKER FOLDER FAILED - {e}"))?;
        self.listed_at = None;
        self.refresh();
        let (stem, ext) = match file.rsplit_once('.') {
            Some((s, e)) => (s.to_string(), e.to_string()),
            None => (file.clone(), String::new()),
        };
        let taken = |name: &str| self.list.iter().any(|s| s.name.eq_ignore_ascii_case(name));
        let mut name = stem.clone();
        let mut n = 1;
        while taken(&name) {
            n += 1;
            name = format!("{stem} {n}");
        }
        let target = dir.join(format!("{name}.{ext}"));
        std::fs::copy(from, &target).map_err(|e| format!("STICKER FAILED - {e}"))?;
        self.listed_at = None;
        self.refresh();
        Ok(name)
    }
}

/// The pictures in `dir`, by name, once each (a `.png` and a `.jpg` of one name list the first).
fn list_folder(dir: &Path) -> Vec<Sticker> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Sticker> = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        if !is_picture_ending(&path) {
            continue;
        }
        // The entry's own details come with the listing: no second look at each file.
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let Some(name) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
            continue;
        };
        let key = format!(
            "{}|{}|{}",
            path.display(),
            meta.len(),
            meta.modified().map_or(0, millis)
        );
        out.push(Sticker { name, path, key });
    }
    out.sort_by(|a, b| (a.name.to_lowercase(), &a.path).cmp(&(b.name.to_lowercase(), &b.path)));
    out.dedup_by(|b, a| a.name.eq_ignore_ascii_case(&b.name));
    out.truncate(LIBRARY_MAX);
    out
}

#[cfg(test)]
mod tests {
    use image::{ImageFormat, Rgba, RgbaImage};

    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("chatcli-gui-stickers-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        RgbaImage::from_pixel(8, 8, Rgba([9, 99, 199, 255]))
            .save_with_format(&path, ImageFormat::Png)
            .unwrap();
        path
    }

    #[test]
    fn the_folder_lists_by_name_and_only_pictures() {
        let dir = temp("list");
        png(&dir, "beta.png");
        png(&dir, "Alpha.PNG");
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        std::fs::create_dir_all(dir.join("sub.png")).unwrap();
        let mut lib = Library::new(Some(dir.clone()));
        lib.refresh();
        let names: Vec<&str> = lib.all().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_folder_is_an_empty_library_and_no_folder_stays_empty() {
        let mut lib = Library::new(Some(temp("gone").join("nothing")));
        lib.refresh();
        assert!(lib.all().is_empty());
        let mut none = Library::new(None);
        none.refresh();
        assert!(none.all().is_empty() && none.dir().is_none());
        assert!(none
            .add(Path::new("x.png"))
            .unwrap_err()
            .contains("UNKNOWN"));
    }

    #[test]
    fn a_name_matches_by_start_then_by_part_ignoring_case() {
        let dir = temp("match");
        for n in ["L.png", "lol.png", "ball.png", "party.png", "Lemon.webp"] {
            png(&dir, n);
        }
        let mut lib = Library::new(Some(dir.clone()));
        lib.refresh();
        let got: Vec<&str> = lib
            .matching("L", 10)
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(got, ["L", "Lemon", "lol", "ball"]);
        assert_eq!(lib.matching("l", 2).len(), 2, "limited");
        assert_eq!(lib.matching("zzz", 10).len(), 0);
        assert_eq!(lib.matching("  ", 10).len(), 5, "blank lists all");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adding_copies_the_file_in_and_never_over_another() {
        let dir = temp("add");
        let from = temp("add-from");
        let a = png(&from, "smile.png");
        let mut lib = Library::new(Some(dir.join("stickers")));
        assert_eq!(lib.add(&a).unwrap(), "smile");
        assert_eq!(
            lib.add(&a).unwrap(),
            "smile 2",
            "a second copy gets a number"
        );
        assert_eq!(lib.all().len(), 2);
        assert!(dir.join("stickers").join("smile.png").is_file());
        assert!(a.is_file(), "the original stays");
        // Not a picture: by its ending, and by its first bytes.
        let text = from.join("a.txt");
        std::fs::write(&text, "hi").unwrap();
        assert!(lib.add(&text).unwrap_err().starts_with("STICKER REFUSED"));
        let fake = from.join("fake.png");
        std::fs::write(&fake, "not a png").unwrap();
        assert!(lib.add(&fake).unwrap_err().starts_with("STICKER REFUSED"));
        assert_eq!(lib.all().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&from);
    }

    #[test]
    fn small_pictures_are_asked_for_once_and_kept() {
        let dir = temp("thumbs");
        png(&dir, "a.png");
        png(&dir, "b.png");
        let mut lib = Library::new(Some(dir.clone()));
        lib.refresh();
        let all: Vec<Sticker> = lib.all().to_vec();
        assert_eq!(lib.wanted(all.iter()).len(), 2);
        assert!(lib.wanted(all.iter()).is_empty(), "not asked twice");
        let pic = Picture {
            w: 8,
            h: 8,
            px: slint::SharedPixelBuffer::new(8, 8),
        };
        lib.thumb_ready(all[0].key.clone(), Ok(pic));
        assert!(lib.thumb(&all[0].key).is_some() && lib.thumb(&all[1].key).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder of 500 stickers: listing it, matching a typed name and reading the small
    /// picture of each from the cache take no visible time. The pictures themselves are read on
    /// the worker thread, one after another and never on the window's; their cost is measured
    /// too, to show it is the worker that carries it.
    #[test]
    fn a_folder_of_500_lists_and_looks_up_without_a_visible_pause() {
        use std::time::Instant;

        let dir = temp("five-hundred");
        let sample = png(&dir, "s000.png");
        for i in 1..500 {
            std::fs::copy(&sample, dir.join(format!("s{i:03}.png"))).unwrap();
        }
        let mut lib = Library::new(Some(dir.clone()));

        let began = Instant::now();
        lib.refresh();
        let listing = began.elapsed();
        assert_eq!(lib.all().len(), 500);

        // The same folder again: not read a second time.
        let began = Instant::now();
        lib.refresh();
        let unchanged = began.elapsed();

        // Opening the picker: every sticker in the grid, its small picture looked up.
        let began = Instant::now();
        let shown = lib.matching("", LIBRARY_MAX);
        let looked_up = shown.iter().filter(|s| lib.thumb(&s.key).is_some()).count();
        let typed = lib.matching("s49", SUGGESTIONS).len();
        let lookup = began.elapsed();
        assert_eq!((shown.len(), looked_up, typed), (500, 0, 6));

        // What the worker does meanwhile, off the window's thread.
        let began = Instant::now();
        let all: Vec<Sticker> = lib.all().to_vec();
        for s in &all {
            let pic = crate::pics::decode(&s.path, 1 << 20, THUMB_PX, THUMB_PX).unwrap();
            lib.thumb_ready(s.key.clone(), Ok(pic));
        }
        let decoding = began.elapsed();
        let cached = lib
            .matching("", LIBRARY_MAX)
            .iter()
            .filter(|s| lib.thumb(&s.key).is_some())
            .count();
        assert_eq!(cached, 500);

        println!(
            "500 stickers: listing {listing:?}, unchanged re-list {unchanged:?}, picker lookup {lookup:?}, worker decode of all {decoding:?}"
        );
        // Generous for a loaded machine and a debug build; a visible pause is over 100 ms.
        assert!(listing.as_millis() < 500, "listing took {listing:?}");
        assert!(unchanged.as_millis() < 50, "re-list took {unchanged:?}");
        assert!(lookup.as_millis() < 100, "lookup took {lookup:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
