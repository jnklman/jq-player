//! Peaks of media files for drawing waveforms (`overviewPeaks` of `lib/waveform.ts`, `lib/peakTiles.svelte.ts`, and
//! what the Tauri commands `waveform`, `waveform_range` and `audible_range` do): from the machine's peak cache, which
//! the show thread shares, or decoded on a background thread, never on the UI thread. The overview of a file is kept
//! per version of the file (it grows when the file changes on disk) and resolution. Views observe the [`Peaks`]
//! global and redraw when an overview arrives; detail [`Tiles`] belong to the view that asks for them.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use gpui_kit::{App, Global};
use jq_core::peaks::PeakCache;
use serde_json::Value;

use super::{Audible, Stretch};

/// Peaks of the whole file at the small waveform's resolution.
pub const OVERVIEW_BUCKETS: usize = 1500;

/// Where the peaks of a file stand.
#[derive(Clone, Debug)]
pub enum Load {
    Loading,
    Ready(Arc<Stretch>),
    /// Why they could not be read (a `Detail`, worded by [`crate::errors::detail_text`]).
    Failed(Value),
}

struct Overview {
    version: u32,
    load: Load,
}

/// Media folder, file and resolution of an overview.
type Key = (String, String, usize);

/// The peak cache and the overviews read so far.
pub struct Peaks {
    cache: Arc<PeakCache>,
    overviews: HashMap<Key, Overview>,
}

impl Global for Peaks {}

impl Default for Peaks {
    /// Without a cache folder: peaks are decoded every time (tests).
    fn default() -> Self {
        Self::new(Arc::new(PeakCache::disabled()))
    }
}

impl Peaks {
    pub fn new(cache: Arc<PeakCache>) -> Self {
        Self { cache, overviews: HashMap::new() }
    }

    /// The peak cache.
    pub fn cache(cx: &App) -> Arc<PeakCache> {
        cx.try_global::<Self>().map_or_else(|| Arc::new(PeakCache::disabled()), |peaks| peaks.cache.clone())
    }

    /// The overview of `file` in `buckets` peaks as far as it is known; `None` before [`Peaks::request`] asked for
    /// this version.
    pub fn overview(media_dir: &str, file: &str, version: u32, buckets: usize, cx: &App) -> Option<Load> {
        let peaks = cx.try_global::<Self>()?;
        let entry = peaks.overviews.get(&(media_dir.to_owned(), file.to_owned(), buckets))?;
        (entry.version == version).then(|| entry.load.clone())
    }

    /// Starts reading the overview of `file` unless this version is read or being read. `retry`: also when reading
    /// it failed before (a view of the file shown anew tries again, as the web UI drops a failed read).
    pub fn request(media_dir: &str, file: &str, version: u32, buckets: usize, retry: bool, cx: &mut App) {
        let key = (media_dir.to_owned(), file.to_owned(), buckets);
        let known =
            cx.try_global::<Self>().and_then(|peaks| peaks.overviews.get(&key)).is_some_and(|entry| {
                entry.version == version && (!retry || !matches!(entry.load, Load::Failed(_)))
            });
        if known {
            return;
        }
        let peaks = cx.default_global::<Self>();
        peaks.overviews.insert(key.clone(), Overview { version, load: Load::Loading });
        let cache = peaks.cache.clone();
        let path = jq_show::paths::resolve(Path::new(media_dir), file);
        let reading = cx.background_executor().spawn(async move {
            match cache.waveform(&path, buckets.clamp(1, 200_000)) {
                Ok(waveform) => {
                    Load::Ready(Arc::new(Stretch { from: 0.0, to: waveform.duration, peaks: waveform.peaks }))
                }
                Err(e) => Load::Failed(serde_json::to_value(e.detail()).unwrap_or_default()),
            }
        });
        cx.spawn(async move |cx| {
            let load = reading.await;
            cx.update_global::<Self, _>(|peaks, _| {
                // A newer version asked for meanwhile wins.
                if let Some(entry) = peaks.overviews.get_mut(&key).filter(|entry| entry.version == version) {
                    entry.load = load;
                }
            });
        })
        .detach();
    }

    /// Puts an overview in place, as if read (tests of the views).
    #[cfg(test)]
    pub fn put(media_dir: &str, file: &str, version: u32, buckets: usize, load: Load, cx: &mut App) {
        let key = (media_dir.to_owned(), file.to_owned(), buckets);
        cx.default_global::<Self>().overviews.insert(key, Overview { version, load });
    }
}

/// Where `file` is audible (`audibleRange`), from its peaks (decoded first if not cached); `Ok(None)` if it is silent
/// throughout, `Err` with a `Detail` if it cannot be read. Blocks: run it on a background thread.
pub fn audible_range(cache: &PeakCache, media_dir: &str, file: &str) -> Result<Option<Audible>, Value> {
    let path = jq_show::paths::resolve(Path::new(media_dir), file);
    let peaks =
        cache.peaks(&path, &|| true).map_err(|e| serde_json::to_value(e.detail()).unwrap_or_default())?;
    Ok(peaks.audible().map(|audible| Audible { start: audible.start, end: audible.end }))
}

/// Peaks per detail tile.
const TILE: usize = 2048;
/// Detail tiles kept (about 8 kB each); the least recently used go first.
const MAX_TILES: usize = 128;
/// Detail tiles requested at a time; the rest follow, nearest to the view first.
const MAX_LOADING: usize = 3;

/// A tile: its level (peaks per second 2^level) and its index (from 0) at that level.
pub type TileKey = (i32, i64);

/// Seconds a tile of `level` covers.
fn tile_length(level: i32) -> f64 {
    TILE as f64 / 2f64.powi(level)
}

/// Detail peaks of one file for the waveform dialog, zoomed in past what the overview has (`PeakTiles`): tiles of
/// `TILE` peaks, fetched around the view and evicted least recently used. The view loads what [`Tiles::wanted`] names
/// with [`Tiles::load`] off the UI thread and hands the result to [`Tiles::arrive`].
#[derive(Default)]
pub struct Tiles {
    /// Each with when it was last used.
    tiles: HashMap<TileKey, (Stretch, u64)>,
    loading: HashSet<TileKey>,
    /// Drops answers for a file read anew.
    generation: u64,
    uses: u64,
    media_dir: String,
    file: String,
}

impl Tiles {
    /// Forgets all tiles; the next ones come from `file`.
    pub fn reset(&mut self, media_dir: &str, file: &str) {
        self.tiles.clear();
        self.loading.clear();
        self.generation += 1;
        self.media_dir = media_dir.to_owned();
        self.file = file.to_owned();
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The tiles of `level` to load for the view (`from`, `span` seconds) and what lies around it: two views ahead,
    /// one behind in `heading` (1 = later), nearest to the view first, so the detail is there before it comes into
    /// view; marked as loading. Tiles already there count as used. Ask again when a tile arrives, for the next ones.
    pub fn wanted(&mut self, level: i32, from: f64, span: f64, heading: i8, duration: f64) -> Vec<TileKey> {
        let middle = from + span / 2.0;
        let since = (from - if heading > 0 { span } else { 2.0 * span }).max(0.0);
        let until = duration.min(from + span + if heading > 0 { 2.0 * span } else { span });
        let length = tile_length(level);
        let mut indices: Vec<i64> = Vec::new();
        let mut index = (since / length).floor() as i64;
        while (index as f64) * length < until {
            indices.push(index);
            index += 1;
        }
        let distance = |index: i64| ((index as f64 + 0.5) * length - middle).abs();
        indices.sort_by(|left, right| distance(*left).total_cmp(&distance(*right)));
        let mut load = Vec::new();
        for index in indices {
            let key = (level, index);
            if let Some((_, used)) = self.tiles.get_mut(&key) {
                self.uses += 1;
                *used = self.uses;
            } else if !self.loading.contains(&key) && self.loading.len() < MAX_LOADING {
                self.loading.insert(key);
                load.push(key);
            }
        }
        load
    }

    /// What loads tile `key`: run it on a background thread. A tile that cannot be read comes back empty (not asked
    /// for again; the overview stays there).
    pub fn load(&self, key: TileKey, cache: Arc<PeakCache>) -> impl FnOnce() -> Stretch + Send + 'static {
        let path = jq_show::paths::resolve(Path::new(&self.media_dir), &self.file);
        move || {
            let from = key.1 as f64 * tile_length(key.0);
            match cache.waveform_range(&path, from, from + tile_length(key.0), TILE) {
                Ok(range) => Stretch { from, to: from + range.duration, peaks: range.peaks },
                Err(_) => Stretch { from, to: from, peaks: Vec::new() },
            }
        }
    }

    /// A tile has been read for `generation`; the oldest go when there are too many.
    pub fn arrive(&mut self, generation: u64, key: TileKey, tile: Stretch) {
        if generation != self.generation {
            return;
        }
        self.loading.remove(&key);
        self.uses += 1;
        self.tiles.insert(key, (tile, self.uses));
        while self.tiles.len() > MAX_TILES {
            let Some(oldest) = self.tiles.iter().min_by_key(|(_, (_, used))| *used).map(|(key, _)| *key)
            else {
                break;
            };
            self.tiles.remove(&oldest);
        }
    }

    /// The tile covering `secs`: of `level`, else the nearest finer or coarser one loaded.
    pub fn at(&self, level: i32, secs: f64) -> Option<&Stretch> {
        [0, 1, -1, 2, -2, 3, -3].into_iter().find_map(|offset| {
            let level = level + offset;
            let (tile, _) = self.tiles.get(&(level, (secs / tile_length(level)).floor() as i64))?;
            (!tile.peaks.is_empty() && tile.from <= secs && secs < tile.to).then_some(tile)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(level: i32, index: i64) -> Stretch {
        let from = index as f64 * tile_length(level);
        Stretch { from, to: from + tile_length(level), peaks: vec![0.5; TILE] }
    }

    #[test]
    fn tiles_load_around_the_view_nearest_first() {
        let mut tiles = Tiles::default();
        tiles.reset("media", "a.wav");
        // Level 4: 16 peaks a second, 128 s a tile. A view of 10 s at 300 s heading on.
        let wanted = tiles.wanted(4, 300.0, 10.0, 1, 3600.0);
        assert_eq!(wanted, vec![(4, 2)], "the one under the view first; at most three at a time");
        let more = tiles.wanted(4, 300.0, 200.0, 1, 3600.0);
        assert_eq!(more.len(), 2);
        assert!(!more.contains(&(4, 2)), "not asked for twice");
        assert!(tiles.wanted(4, 300.0, 200.0, 1, 3600.0).is_empty(), "three loading");
        let generation = tiles.generation();
        tiles.arrive(generation, (4, 2), tile(4, 2));
        assert!(tiles.at(4, 300.0).is_some());
        assert!(tiles.at(5, 300.0).is_some(), "a coarser one stands in");
        assert!(tiles.at(4, 100.0).is_none());
        // An answer for a file read anew is dropped.
        tiles.reset("media", "b.wav");
        tiles.arrive(generation, (4, 3), tile(4, 3));
        assert!(tiles.at(4, 400.0).is_none());
    }

    #[test]
    fn the_least_recently_used_tiles_go() {
        let mut tiles = Tiles::default();
        let generation = tiles.generation();
        for index in 0..MAX_TILES as i64 {
            tiles.arrive(generation, (10, index), tile(10, index));
        }
        // Tile 0 used again: tile 1 is the oldest now.
        assert!(tiles.wanted(10, 0.0, 1.0, 1, 1.0).is_empty());
        tiles.arrive(generation, (10, 999), tile(10, 999));
        assert!(tiles.at(10, 0.0).is_some());
        assert!(tiles.at(10, tile_length(10) * 1.5).is_none());
    }
}
