// The folder of kept radar tiles, `radar-tiles/` in the data folder.
//
// One file per tile:
//   <provider>/<frame>/<size>-<z>-<x>-<y>.png            a finished picture
//   <provider>/<frame>/<size>-<z>-<x>-<y>~<epoch>.png    fresh until <epoch>
// A picture the provider may still redraw (a forecast frame, or a frame it
// has only just published) carries its end time in its name, so the folder
// alone tells everything after a restart.
//
// The index in memory answers every lookup; the disk is read once at start
// and then only for the picture itself. Losing a file is never an error: the
// tile is fetched again.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use axum::body::Bytes;

/// Files are counted in whole blocks: a tile without rain is a few hundred
/// bytes, and counting only those would let the folder hold hundreds of
/// thousands of files.
const BLOCK: u64 = 4096;
/// What a folder that refused pictures has to take before it gets more: a
/// full disk still takes a small file.
const TRIAL_BYTES: usize = 256 * 1024;

/// The image types a tile may have. Anything else is not stored or served:
/// an SVG from another host would run its scripts on this origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Webp,
}

impl ImageKind {
    pub fn from_mime(mime: &str) -> Option<Self> {
        match mime.split(';').next().unwrap_or("").trim() {
            "image/png" => Some(Self::Png),
            "image/webp" => Some(Self::Webp),
            _ => None,
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Webp => "image/webp",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }

    fn from_extension(ext: &str) -> Option<Self> {
        match ext {
            "png" => Some(Self::Png),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }
}

/// One tile of one frame. `frame` is the last part of the provider's frame
/// path and has passed `is_frame_id`, so every part is safe in a file name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub provider: &'static str,
    pub frame: String,
    pub size: u16,
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

/// A tile ready to send.
#[derive(Debug, Clone)]
pub struct Picture {
    pub bytes: Bytes,
    pub kind: ImageKind,
    /// UNIX time until which the picture is fresh; None when it is final.
    pub until: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
struct Kept {
    kind: ImageKind,
    until: Option<i64>,
    size: u64,
    /// Higher is more recent.
    used: u64,
}

#[derive(Default)]
struct Index {
    tiles: HashMap<TileKey, Kept>,
    bytes: u64,
    clock: u64,
}

impl Index {
    fn insert(&mut self, key: TileKey, mut kept: Kept) -> Option<Kept> {
        self.clock += 1;
        kept.used = self.clock;
        self.bytes += kept.size;
        let old = self.tiles.insert(key, kept);
        if let Some(old) = &old {
            self.bytes -= old.size;
        }
        old
    }

    fn remove(&mut self, key: &TileKey) -> Option<Kept> {
        let old = self.tiles.remove(key)?;
        self.bytes -= old.size;
        Some(old)
    }
}

pub struct Store {
    root: PathBuf,
    cap: u64,
    index: Mutex<Index>,
}

/// A frame's name inside a provider's path: letters, digits, `-` and `_`.
pub fn is_frame_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn on_disk(len: u64) -> u64 {
    len.div_ceil(BLOCK) * BLOCK
}

impl Store {
    /// Read the folder, creating it when it is missing. Tiles for which
    /// `wanted` is false are deleted. Fails when the folder cannot be
    /// created or written.
    pub fn open(
        root: PathBuf,
        cap: u64,
        providers: &[&'static str],
        wanted: impl Fn(&str, &str) -> bool,
    ) -> io::Result<Self> {
        if !root.is_dir() {
            std::fs::create_dir(&root)?;
        }
        let probe = root.join("write-test.part");
        std::fs::write(&probe, b"")?;
        std::fs::remove_file(&probe)?;

        let store = Self {
            root,
            cap,
            index: Mutex::new(Index::default()),
        };
        let mut found = Vec::new();
        for provider in providers {
            for frame_dir in entries(&store.root.join(provider)) {
                let frame = file_name(&frame_dir);
                if !is_frame_id(&frame) || !wanted(provider, &frame) {
                    let _ = std::fs::remove_dir_all(&frame_dir);
                    continue;
                }
                for file in entries(&frame_dir) {
                    let kept = parse_name(provider, &frame, &file_name(&file)).zip(
                        std::fs::metadata(&file)
                            .ok()
                            .filter(|m| m.is_file() && m.len() > 0),
                    );
                    match kept {
                        Some(((key, kind, until), meta)) => found.push((
                            meta.modified().ok(),
                            key,
                            Kept {
                                kind,
                                until,
                                size: on_disk(meta.len()),
                                used: 0,
                            },
                        )),
                        // Half a write, an empty file after a power loss.
                        None => {
                            let _ = std::fs::remove_file(&file);
                        }
                    }
                }
            }
        }
        // The oldest file counts as used longest ago.
        found.sort_by_key(|(at, ..)| *at);
        let gone = {
            let mut index = store.index();
            let mut gone = Vec::new();
            for (_, key, kept) in found {
                if let Some(old) = index.insert(key.clone(), kept) {
                    gone.push(store.path(&key, old.kind, old.until));
                }
            }
            gone.extend(store.trim(&mut index));
            gone
        };
        for path in gone {
            let _ = std::fs::remove_file(path);
        }
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn index(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn bytes(&self) -> u64 {
        self.index().bytes
    }

    /// Whether a fresh picture of this tile is kept.
    pub fn has_fresh(&self, key: &TileKey, now: i64) -> bool {
        self.index()
            .tiles
            .get(key)
            .is_some_and(|kept| kept.until.is_none_or(|until| until > now))
    }

    /// Read a kept tile and mark it used. `stale` also accepts a picture
    /// past its time, for when no newer one can be had.
    pub async fn read(&self, key: &TileKey, now: i64, stale: bool) -> Option<Picture> {
        let kept = {
            let mut index = self.index();
            index.clock += 1;
            let clock = index.clock;
            let kept = index.tiles.get_mut(key)?;
            if !stale && kept.until.is_some_and(|until| until <= now) {
                return None;
            }
            kept.used = clock;
            *kept
        };
        let path = self.path(key, kept.kind, kept.until);
        let read = tokio::fs::read(&path).await;
        match read {
            Ok(bytes) if !bytes.is_empty() => Some(Picture {
                bytes: bytes.into(),
                kind: kept.kind,
                until: kept.until,
            }),
            // The file is gone or broken: forget the tile together with what
            // is left of it, the caller fetches it. A file the index does not
            // know counts against no cap and is never removed. A newer
            // picture that came in meanwhile stays.
            _ => {
                {
                    let mut index = self.index();
                    let same = index
                        .tiles
                        .get(key)
                        .is_some_and(|k| k.kind == kept.kind && k.until == kept.until);
                    if same {
                        index.remove(key);
                    }
                }
                delete(vec![path]).await;
                None
            }
        }
    }

    pub async fn put(&self, key: &TileKey, picture: &Picture) -> io::Result<()> {
        let path = self.path(key, picture.kind, picture.until);
        let tmp = path.with_extension("part");
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let written = match tokio::fs::write(&tmp, &picture.bytes).await {
            Ok(()) => tokio::fs::rename(&tmp, &path).await,
            Err(e) => Err(e),
        };
        if let Err(e) = written {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        let gone = {
            let mut index = self.index();
            let old = index.insert(
                key.clone(),
                Kept {
                    kind: picture.kind,
                    until: picture.until,
                    size: on_disk(picture.bytes.len() as u64),
                    used: 0,
                },
            );
            let mut gone = self.trim(&mut index);
            if let Some(old) = old {
                let old = self.path(key, old.kind, old.until);
                if old != path {
                    gone.push(old);
                }
            }
            gone
        };
        delete(gone).await;
        Ok(())
    }

    /// Whether the folder takes a picture again.
    pub async fn try_write(&self) -> io::Result<()> {
        tokio::fs::create_dir_all(&self.root).await?;
        let trial = self.root.join("write-test.part");
        let written = tokio::fs::write(&trial, vec![0u8; TRIAL_BYTES]).await;
        let removed = tokio::fs::remove_file(&trial).await;
        written.and(removed)
    }

    /// Drop the pictures of a frame that were not final. A frame that was a
    /// forecast and is now observed keeps its path, but not its picture.
    pub async fn drop_unfinished(&self, provider: &str, frame: &str) {
        self.drop_where(|key, kept| {
            kept.until.is_some() && key.provider == provider && key.frame == frame
        })
        .await;
    }

    /// Drop the tiles of every frame `wanted` refuses.
    pub async fn retain_frames(&self, wanted: impl Fn(&str, &str) -> bool + Send + Sync) {
        self.drop_where(|key, _| !wanted(key.provider, &key.frame))
            .await;
    }

    /// Drop one tile: its file is not what it should be.
    pub async fn forget(&self, tile: &TileKey) {
        self.drop_where(|key, _| key == tile).await;
    }

    pub async fn clear(&self) {
        self.drop_where(|_, _| true).await;
    }

    async fn drop_where(&self, gone: impl Fn(&TileKey, &Kept) -> bool + Send + Sync) {
        let paths: Vec<PathBuf> = {
            let mut index = self.index();
            let keys: Vec<TileKey> = index
                .tiles
                .iter()
                .filter(|(key, kept)| gone(key, kept))
                .map(|(key, _)| key.clone())
                .collect();
            keys.into_iter()
                .filter_map(|key| {
                    let old = index.remove(&key)?;
                    Some(self.path(&key, old.kind, old.until))
                })
                .collect()
        };
        delete(paths).await;
    }

    /// Over the cap, take the least recently used tiles out of the index
    /// until a tenth of the cap is free, so a full folder is not trimmed
    /// again for every tile that arrives.
    fn trim(&self, index: &mut Index) -> Vec<PathBuf> {
        if index.bytes <= self.cap {
            return Vec::new();
        }
        let target = self.cap - self.cap / 10;
        let mut by_use: Vec<(u64, TileKey)> = index
            .tiles
            .iter()
            .map(|(key, kept)| (kept.used, key.clone()))
            .collect();
        by_use.sort_by_key(|(used, _)| *used);
        let mut gone = Vec::new();
        for (_, key) in by_use {
            if index.bytes <= target {
                break;
            }
            if let Some(old) = index.remove(&key) {
                gone.push(self.path(&key, old.kind, old.until));
            }
        }
        gone
    }

    fn path(&self, key: &TileKey, kind: ImageKind, until: Option<i64>) -> PathBuf {
        let until = until.map(|t| format!("~{t}")).unwrap_or_default();
        self.root.join(key.provider).join(&key.frame).join(format!(
            "{}-{}-{}-{}{until}.{}",
            key.size,
            key.z,
            key.x,
            key.y,
            kind.extension()
        ))
    }
}

fn parse_name(
    provider: &'static str,
    frame: &str,
    name: &str,
) -> Option<(TileKey, ImageKind, Option<i64>)> {
    let (stem, ext) = name.rsplit_once('.')?;
    let kind = ImageKind::from_extension(ext)?;
    let (tile, until) = match stem.split_once('~') {
        Some((tile, until)) => (tile, Some(until.parse().ok()?)),
        None => (stem, None),
    };
    let mut parts = tile.split('-');
    let key = TileKey {
        provider,
        frame: frame.to_string(),
        size: parts.next()?.parse().ok()?,
        z: parts.next()?.parse().ok()?,
        x: parts.next()?.parse().ok()?,
        y: parts.next()?.parse().ok()?,
    };
    parts.next().is_none().then_some((key, kind, until))
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|dir| dir.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Delete tile files, and each frame folder that is empty afterwards.
async fn delete(paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    let _ = tokio::task::spawn_blocking(move || {
        for path in &paths {
            let _ = std::fs::remove_file(path);
        }
        let mut dirs: Vec<&Path> = paths.iter().filter_map(|p| p.parent()).collect();
        dirs.sort_unstable();
        dirs.dedup();
        for dir in dirs {
            // Refused by the system while a tile is left in it.
            let _ = std::fs::remove_dir(dir);
        }
    })
    .await;
}
