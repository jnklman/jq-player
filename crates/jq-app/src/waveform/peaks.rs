//! Peaks of media files for drawing waveforms (`overviewPeaks` of `lib/waveform.ts`, and what the Tauri commands
//! `waveform` and `waveform_range` do): from the machine's peak cache, which the show thread shares, or decoded on a
//! background thread, never on the UI thread. The overview of a file is kept per version of the file (it grows when
//! the file changes on disk). Views observe the [`Peaks`] global and redraw when something arrives.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui_kit::{App, Global};
use jq_core::peaks::PeakCache;
use serde_json::Value;

use super::Stretch;

/// Peaks of the whole file at the small waveform's resolution.
const OVERVIEW_BUCKETS: usize = 1500;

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

/// The peak cache and the overviews read so far, by media folder and file.
pub struct Peaks {
    cache: Arc<PeakCache>,
    overviews: HashMap<(String, String), Overview>,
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

    /// The overview of `file` as far as it is known; `None` before [`Peaks::request`] asked for this version.
    pub fn overview(media_dir: &str, file: &str, version: u32, cx: &App) -> Option<Load> {
        let peaks = cx.try_global::<Self>()?;
        let entry = peaks.overviews.get(&(media_dir.to_owned(), file.to_owned()))?;
        (entry.version == version).then(|| entry.load.clone())
    }

    /// Starts reading the overview of `file` unless this version is read or being read. `retry`: also when reading
    /// it failed before (a view of the file shown anew tries again, as the web UI drops a failed read).
    pub fn request(media_dir: &str, file: &str, version: u32, retry: bool, cx: &mut App) {
        let key = (media_dir.to_owned(), file.to_owned());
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
            match cache.waveform(&path, OVERVIEW_BUCKETS) {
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
    pub fn put(media_dir: &str, file: &str, version: u32, load: Load, cx: &mut App) {
        let key = (media_dir.to_owned(), file.to_owned());
        cx.default_global::<Self>().overviews.insert(key, Overview { version, load });
    }
}
