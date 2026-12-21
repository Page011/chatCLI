//! The sticker library: a folder of pictures, each one a sticker named by its file name without
//! the extension. Pure file and list handling, no window: listing the folder, matching what is
//! typed after a colon, copying chosen files in (on a worker), and the cache of the small pictures the lists
//! show. The pictures are read on the worker thread the driver starts; only the pixels come back.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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
    len: u64,
    modified: u128,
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

fn key_of(path: &Path, len: u64, modified: u128) -> String {
    format!("{}|{len}|{modified}", path.display())
}

/// The folder as it was read: the listing and the folder's own time from before the read.
pub struct Scan {
    list: Vec<Sticker>,
    stamp: Option<SystemTime>,
    /// Which read this was: a read that started later has a larger number. The folder's time
    /// cannot say it, as it can be too coarse to tell two imports apart.
    seq: u64,
}

/// The number the next read of a sticker folder takes.
static NEXT_READ: AtomicU64 = AtomicU64::new(1);

/// The library: its folder, the listing, and the small pictures made so far.
pub struct Library {
    dir: Option<PathBuf>,
    list: Vec<Sticker>,
    /// True once the folder was read well. The listing is read again only when the folder's own
    /// time (`listed_at`) changes: a file added or removed.
    listed: bool,
    listed_at: Option<SystemTime>,
    /// The number of the read the listing came from.
    listed_seq: u64,
    /// The last read error already shown, so a folder that stays unreadable says so once.
    failed: Option<String>,
    thumbs: PicCache<String>,
    /// Pictures already asked for: one that cannot be read is not asked for again.
    tried: HashSet<String>,
}

impl Library {
    pub fn new(dir: Option<PathBuf>) -> Library {
        Library::with_cache(dir, THUMBS_KEPT)
    }

    fn with_cache(dir: Option<PathBuf>, kept: usize) -> Library {
        Library {
            dir,
            list: Vec::new(),
            listed: false,
            listed_at: None,
            listed_seq: 0,
            failed: None,
            thumbs: PicCache::new(kept),
            tried: HashSet::new(),
        }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Looks at the folder again. It is read whole when its own time changed or a listed file
    /// is gone; otherwise each listed file's size and time are checked, and one that changed is
    /// given a new key (its small picture is made again) while the rest are kept. A missing
    /// folder is an empty library, not an error: it is made when the first sticker is added. A
    /// folder that cannot be read keeps the last listing, is tried again at the next look, and
    /// gives its error once.
    pub fn refresh(&mut self) -> Option<String> {
        let dir = self.dir.clone()?;
        let stamp = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
        if self.listed && stamp == self.listed_at && self.recheck_files() {
            return None;
        }
        match scan(&dir) {
            Ok(found) => {
                self.put(found);
                None
            }
            Err(e) => {
                self.listed = false;
                (self.failed.as_ref() != Some(&e)).then(|| {
                    self.failed = Some(e.clone());
                    e
                })
            }
        }
    }

    /// A listing read elsewhere (the import's worker) becomes the library's, unless the folder
    /// was already read again after it: two imports can report out of order.
    pub fn install(&mut self, found: Scan) {
        if self.listed && found.seq < self.listed_seq {
            return;
        }
        self.put(found);
    }

    fn put(&mut self, found: Scan) {
        self.list = found.list;
        self.listed_at = found.stamp;
        self.listed_seq = found.seq;
        self.listed = true;
        self.failed = None;
        self.retire();
    }

    /// Looks at each listed file's size and time. False when one is gone.
    fn recheck_files(&mut self) -> bool {
        let mut changed = false;
        for s in &mut self.list {
            let Ok(meta) = std::fs::metadata(&s.path) else {
                return false;
            };
            let (len, modified) = (meta.len(), meta.modified().map_or(0, millis));
            if (len, modified) != (s.len, s.modified) {
                (s.len, s.modified) = (len, modified);
                s.key = key_of(&s.path, len, modified);
                changed = true;
            }
        }
        if changed {
            self.retire();
        }
        true
    }

    /// Forgets the requests for pictures no sticker has any more.
    fn retire(&mut self) {
        let live: HashSet<&str> = self.list.iter().map(|s| s.key.as_str()).collect();
        self.tried.retain(|k| live.contains(k.as_str()));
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

    /// A small picture came back from the worker. None keeps the placeholder. A picture the
    /// cache pushed out to make room is asked for again if it is shown again.
    pub fn thumb_ready(&mut self, key: String, result: Result<Picture, String>) {
        if let Ok(pic) = result {
            for gone in self.thumbs.insert(key, pic) {
                self.tried.remove(&gone);
            }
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
}

/// What an import did, worked out off the window's thread.
pub struct Imported {
    /// The names of the stickers made.
    pub added: Vec<String>,
    /// Why each refused file was.
    pub refused: Vec<String>,
    /// The folder read again afterwards.
    pub scan: Result<Scan, String>,
}

/// Copies each of `paths` into `dir` as a sticker (never over a file there: a number is added
/// to the name instead), making the folder if need be, then reads the folder again. Blocking:
/// the driver runs it on a worker. Refuses what is not a PNG, JPEG, WebP or GIF picture.
pub fn import(dir: &Path, paths: &[PathBuf]) -> Imported {
    // One import at a time: each reads the folder's names after the one before made its files,
    // so a .png and a .jpg of one name never both take it.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Imported {
        added: Vec::new(),
        refused: Vec::new(),
        scan: Err(String::new()),
    };
    match std::fs::create_dir_all(dir) {
        Err(e) => out.refused.push(format!("STICKER FOLDER FAILED - {e}")),
        Ok(()) => {
            let mut stems = stems_in(dir);
            for p in paths {
                match add_one(dir, p, &mut stems) {
                    Ok(name) => out.added.push(name),
                    Err(e) => out.refused.push(e),
                }
            }
        }
    }
    out.scan = scan(dir);
    out
}

/// The lower-case names of every picture in `dir`, not cut at the library's size.
fn stems_in(dir: &Path) -> HashSet<String> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return HashSet::new();
    };
    read.flatten()
        .map(|e| e.path())
        .filter(|p| is_picture_ending(p))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase()))
        .collect()
}

/// One file into the folder. `stems` holds the names taken; the file's own is chosen not to be
/// in it, and the destination is made with `create_new`, so a file is never written over.
fn add_one(dir: &Path, from: &Path, stems: &mut HashSet<String>) -> Result<String, String> {
    const NOT_A_PICTURE: &str = "STICKER REFUSED - not a PNG, JPEG, WebP or GIF picture";
    let file = from.file_name().map(|n| n.to_string_lossy().into_owned());
    let (Some(file), true) = (file, is_picture_ending(from)) else {
        return Err(NOT_A_PICTURE.into());
    };
    if chatcli_core::media::kind_for_path(from) != chatcli_core::model::MediaKind::Image {
        return Err(NOT_A_PICTURE.into());
    }
    let (stem, ext) = match file.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), e.to_string()),
        None => (file.clone(), String::new()),
    };
    let mut source = std::fs::File::open(from).map_err(|e| format!("STICKER FAILED - {e}"))?;
    let mut n = 1;
    loop {
        let name = if n == 1 {
            stem.clone()
        } else {
            format!("{stem} {n}")
        };
        n += 1;
        if stems.contains(&name.to_lowercase()) {
            continue;
        }
        let target = dir.join(format!("{name}.{ext}"));
        let made = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target);
        let mut dest = match made {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("STICKER FAILED - {e}")),
        };
        if let Err(e) = std::io::copy(&mut source, &mut dest) {
            drop(dest);
            let _ = std::fs::remove_file(&target);
            return Err(format!("STICKER FAILED - {e}"));
        }
        stems.insert(name.to_lowercase());
        return Ok(name);
    }
}

/// The pictures in `dir`, by name, once each (a `.png` and a `.jpg` of one name list the first).
/// A folder that is not there is an empty listing; one that cannot be read is an error.
pub fn scan(dir: &Path) -> Result<Scan, String> {
    let seq = NEXT_READ.fetch_add(1, Ordering::SeqCst);
    let stamp = std::fs::metadata(dir).and_then(|m| m.modified()).ok();
    let read = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Scan {
                list: Vec::new(),
                stamp: None,
                seq,
            })
        }
        Err(e) => return Err(format!("STICKER FOLDER FAILED - {e}")),
    };
    let mut out: Vec<Sticker> = Vec::new();
    for entry in read {
        let entry = entry.map_err(|e| format!("STICKER FOLDER FAILED - {e}"))?;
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
        let (len, modified) = (meta.len(), meta.modified().map_or(0, millis));
        let key = key_of(&path, len, modified);
        out.push(Sticker {
            name,
            path,
            key,
            len,
            modified,
        });
    }
    out.sort_by(|a, b| (a.name.to_lowercase(), &a.path).cmp(&(b.name.to_lowercase(), &b.path)));
    out.dedup_by(|b, a| a.name.eq_ignore_ascii_case(&b.name));
    out.truncate(LIBRARY_MAX);
    Ok(Scan {
        list: out,
        stamp,
        seq,
    })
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

    fn pic() -> Picture {
        Picture {
            w: 8,
            h: 8,
            px: slint::SharedPixelBuffer::new(8, 8),
        }
    }

    #[test]
    fn importing_copies_the_files_in_and_never_over_another() {
        let dir = temp("add").join("stickers");
        let from = temp("add-from");
        let a = png(&from, "smile.png");
        let text = from.join("a.txt");
        std::fs::write(&text, "hi").unwrap();
        let fake = from.join("fake.png");
        std::fs::write(&fake, "not a png").unwrap();
        let got = import(&dir, &[a.clone(), a.clone(), text, fake]);
        assert_eq!(
            got.added,
            ["smile", "smile 2"],
            "a second copy gets a number"
        );
        assert_eq!(got.refused.len(), 2);
        assert!(got.refused.iter().all(|e| e.starts_with("STICKER REFUSED")));
        assert!(dir.join("smile.png").is_file() && a.is_file());
        let mut lib = Library::new(Some(dir.clone()));
        lib.install(got.scan.unwrap());
        assert_eq!(lib.all().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&from);
    }

    #[test]
    fn a_file_the_list_does_not_show_is_never_written_over() {
        // A library over its cap lists only part of the folder: the guard is the file system's,
        // so a name the list never saw is still safe.
        let dir = temp("nooverwrite");
        let from = temp("nooverwrite-from");
        let new = png(&from, "x.png");
        std::fs::write(dir.join("x.png"), b"precious").unwrap();
        let mut unseen = HashSet::new();
        let name = add_one(&dir, &new, &mut unseen).unwrap();
        assert_eq!(name, "x 2");
        assert_eq!(std::fs::read(dir.join("x.png")).unwrap(), b"precious");
        assert!(dir.join("x 2.png").is_file());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&from);
    }

    #[test]
    fn an_edited_file_gets_a_new_key_and_its_picture_is_made_again() {
        let dir = temp("edited");
        let path = png(&dir, "a.png");
        png(&dir, "b.png");
        let mut lib = Library::new(Some(dir.clone()));
        assert!(lib.refresh().is_none());
        let all: Vec<Sticker> = lib.all().to_vec();
        assert_eq!(lib.wanted(all.iter()).len(), 2);
        // The same file name, other contents: the folder's own time may not move.
        RgbaImage::from_pixel(40, 30, Rgba([200, 9, 9, 255]))
            .save_with_format(&path, ImageFormat::Png)
            .unwrap();
        lib.refresh();
        let now: Vec<Sticker> = lib.all().to_vec();
        assert_ne!(now[0].key, all[0].key, "a.png changed");
        assert_eq!(now[1].key, all[1].key, "b.png did not");
        let again = lib.wanted(now.iter());
        assert_eq!(again.len(), 1, "only the changed one is read again");
        assert_eq!(again[0].name, "a");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_that_cannot_be_read_says_so_once_and_is_tried_again() {
        let root = temp("unreadable");
        let dir = root.join("stickers");
        // A file where the folder should be: it can be looked at but not listed.
        std::fs::write(&dir, b"x").unwrap();
        let mut lib = Library::new(Some(dir.clone()));
        let e = lib.refresh().expect("the error is given");
        assert!(e.starts_with("STICKER FOLDER FAILED - "), "{e}");
        assert!(lib.refresh().is_none(), "said once");
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        png(&dir, "late.png");
        assert!(lib.refresh().is_none());
        assert_eq!(lib.all().len(), 1, "the retry found the folder");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_picture_pushed_out_of_the_cache_is_asked_for_again() {
        let dir = temp("evict");
        for n in ["a.png", "b.png", "c.png"] {
            png(&dir, n);
        }
        let mut lib = Library::with_cache(Some(dir.clone()), 2);
        lib.refresh();
        let all: Vec<Sticker> = lib.all().to_vec();
        assert_eq!(lib.wanted(all.iter()).len(), 3);
        for s in &all {
            lib.thumb_ready(s.key.clone(), Ok(pic()));
        }
        assert!(
            lib.thumb(&all[0].key).is_none(),
            "the oldest was pushed out"
        );
        let again = lib.wanted(all.iter());
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].name, "a");
        let _ = std::fs::remove_dir_all(&dir);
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

    #[test]
    fn a_listing_read_before_a_later_one_never_replaces_it() {
        let dir = temp("order");
        png(&dir, "first.png");
        let older = scan(&dir).unwrap();
        // No pause: two reads in the same tick of the folder's clock are still told apart.
        png(&dir, "second.png");
        let newer = scan(&dir).unwrap();
        let mut lib = Library::new(Some(dir.clone()));
        lib.install(newer);
        lib.install(older);
        let names: Vec<&str> = lib.all().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["first", "second"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_imports_at_once_of_one_name_keep_both() {
        let src = temp("race-src");
        let a = png(&src, "smile.png");
        let b = src.join("smile.jpg");
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([9, 99, 199])))
            .save_with_format(&b, ImageFormat::Jpeg)
            .unwrap();
        for round in 0..30 {
            let dir = temp(&format!("race-{round}"));
            let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
            let go = |p: PathBuf| {
                let (dir, gate) = (dir.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    import(&dir, &[p]).added
                })
            };
            let (x, y) = (go(a.clone()), go(b.clone()));
            let mut names = [x.join().unwrap(), y.join().unwrap()].concat();
            names.sort();
            assert_eq!(names, ["smile", "smile 2"]);
            assert_eq!(scan(&dir).unwrap().list.len(), 2);
            let _ = std::fs::remove_dir_all(&dir);
        }
        let _ = std::fs::remove_dir_all(&src);
    }
}
