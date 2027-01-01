//! What the UI shows: the backend's own types as its events bring them ([`ShowEvent`], [`RuntimeState`]), under the
//! names used here, with lookups over them. The UI holds no show state of its own: both are replaced by every event.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use jq_backend::backend::{RuntimeState, ShowEvent};
use jq_backend::redundancy::RedundancyState;
use jq_backend::session::InputStates;
pub use jq_backend::session::{
    CueInfo, ImportState as Import, KeepAliveState as KeepAlive, PresetState, ShowView as View,
};
pub use jq_core::{
    ActiveState as Active, FadeOut, FadingState as Fading, FollowState as Following, GapState as Gap,
    PassState as Pass, PreviewState as Preview, RepeatState, StopwatchState as WatchState, TailState as Tail,
    WaitingState as Waiting,
};
use jq_show::{BoardPage, Cue, CueId, CueKind, PageId};

use crate::layout::Mode;

/// The open show.
pub struct ShowModel {
    pub view: View,
    /// The number of the view (`ShowEvent.revision`).
    pub revision: u64,
    /// Place of each cue of the main list in it.
    pub index: HashMap<CueId, usize>,
    /// Another computer is in control of the show ([`Store::operated`](crate::store::Store::operated)).
    pub guided: bool,
}

impl ShowModel {
    /// The show of a `show` event; `None`: no show is open.
    pub fn of(event: ShowEvent) -> Option<Self> {
        let revision = event.revision;
        event.view.map(|view| Self { revision, ..Self::new(*view) })
    }

    pub fn new(view: View) -> Self {
        let index = view.show.cues.iter().enumerate().map(|(i, cue)| (cue.id, i)).collect();
        Self { view, revision: 0, index, guided: false }
    }

    /// Show mode too while another computer is in control: nothing can be edited here then.
    pub fn mode(&self) -> Mode {
        if self.view.settings.show_mode || self.guided { Mode::Show } else { Mode::Edit }
    }

    /// The main list: groups' cues are inside their group.
    pub fn cues(&self) -> &[Cue] {
        &self.view.show.cues
    }

    /// Place of the cue in the main list.
    pub fn position(&self, id: CueId) -> Option<usize> {
        self.index.get(&id).copied()
    }

    /// Every cue, the soundboard's after the list's, groups' cues after their group.
    pub fn all_cues(&self) -> Vec<&Cue> {
        self.view.show.all()
    }

    /// The cue `id`, also inside groups and on the soundboard.
    pub fn cue(&self, id: CueId) -> Option<&Cue> {
        match self.position(id) {
            Some(i) => self.cues().get(i),
            None => self.view.show.cue(id),
        }
    }

    /// Whether the cue is in no group and no trigger's, so that it can have a hotkey: in the main list, or a soundboard
    /// button's own.
    pub fn takes_keys(&self, id: CueId) -> bool {
        self.position(id).is_some() || self.view.show.takes_keys(id)
    }

    /// The main list with each group's cues after the group, depth first: the order of the list's selection.
    pub fn tree(&self) -> Vec<&Cue> {
        jq_show::with_inner(self.cues())
    }

    /// The cue list's rows: the main list, the cues of each group in `open` under it (and so on inside).
    pub fn rows(&self, open: &HashSet<CueId>) -> Vec<ListRow<'_>> {
        fn walk<'a>(
            cues: &'a [Cue],
            depth: usize,
            parent: Option<CueId>,
            open: &HashSet<CueId>,
            out: &mut Vec<ListRow<'a>>,
        ) {
            for cue in cues {
                out.push(ListRow { cue, depth, parent });
                if let CueKind::Group(group) = &cue.kind
                    && open.contains(&cue.id)
                {
                    walk(&group.cues, depth + 1, Some(cue.id), open, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(self.cues(), 0, None, open, &mut out);
        out
    }

    /// The cue of the main list that is `id` or holds it (in its group, or deeper).
    pub fn top_of(&self, id: CueId) -> Option<CueId> {
        if self.position(id).is_some() {
            return Some(id);
        }
        Some(self.view.show.root_of(id)).filter(|top| self.position(*top).is_some())
    }

    /// The groups holding `id`, the outermost first; empty for a cue of the main list.
    pub fn groups_around(&self, id: CueId) -> Vec<CueId> {
        self.view.show.groups_around(id)
    }

    /// The soundboard's pages.
    pub fn pages(&self) -> &[BoardPage] {
        &self.view.show.soundboard
    }

    /// The soundboard page that has the cue, on a button of its own or in such a button's group.
    pub fn board_page(&self, id: CueId) -> Option<&BoardPage> {
        if self.position(id).is_some() {
            return None;
        }
        self.view.show.button_of(id).map(|(page, _)| page)
    }

    pub fn info(&self, id: CueId) -> Option<&CueInfo> {
        self.view.cue_info.get(&id)
    }
}

/// A row of the cue list ([`ShowModel::rows`]): a cue, how deep in open groups it is (0: the main list) and the group
/// it is in.
#[derive(Clone, Copy, Debug)]
pub struct ListRow<'a> {
    pub cue: &'a Cue,
    pub depth: usize,
    pub parent: Option<CueId>,
}

/// The runtime state as it last came ([`RuntimeState`]), with when it was right.
#[derive(Clone, Debug, Default)]
pub struct RunState {
    pub playhead: Option<CueId>,
    pub active: Vec<Active>,
    pub fading: Vec<Fading>,
    /// Cues whose sound is over while their effects ring on, each once, also one that runs again.
    pub tails: Vec<Tail>,
    pub playhead_armed: bool,
    /// Cues in their pre-wait.
    pub waiting: Vec<Waiting>,
    /// Playlists between two items.
    pub gaps: Vec<Gap>,
    /// GOs dropped by the GO lockout so far; GO flashes when it grows.
    pub go_rejected: u32,
    /// Something is paused: PAUSE ALL then resumes.
    pub any_paused: bool,
    pub stopwatches: Vec<WatchState>,
    /// The busses as they are mixed now, in the show's order.
    pub busses: Vec<jq_core::BusState>,
    /// Cues waiting to be started by a chain.
    pub following: Vec<Following>,
    pub repeat: Option<RepeatState>,
    pub imports: Vec<Import>,
    /// A search for missing files is under way.
    pub searching: bool,
    /// How much of the cues that can be started directly is in memory.
    pub preload: jq_core::PreloadState,
    /// The timecode that goes out, of a cue or the test signal.
    pub timecode: Option<jq_core::TimecodeState>,
    /// How the live inputs in use are doing, and those the settings try, by the input's id.
    pub inputs: Arc<InputStates>,
    /// The other computer with the same show, and which part this one has; also without a show.
    pub redundancy: Arc<RedundancyState>,
    /// The soundboard's open page; `None` without pages.
    pub page: Option<PageId>,
    /// The cue on the preview output.
    pub preview: Option<Preview>,
    /// When it was right (`None` in tests): bars move on from then.
    pub at: Option<Instant>,
}

/// How far a progress bar is and how it moves on until the next state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    /// 0…1 at `at`.
    pub fraction: f64,
    /// What it grows by per second.
    pub per_sec: f64,
    /// `None`: it stands.
    pub at: Option<Instant>,
}

impl Progress {
    /// A bar that only moves with a new state (files being copied).
    pub fn standing(fraction: f64) -> Self {
        Self { fraction, ..Self::default() }
    }
}

impl RunState {
    /// No cue plays, is paused or waits to start: what the show must not be doing while its device or media folder is
    /// changed.
    pub fn is_idle(&self) -> bool {
        self.active.is_empty() && self.waiting.is_empty() && self.gaps.is_empty()
    }

    /// The state `at` the time it came.
    pub fn new(state: RuntimeState, at: Instant) -> Self {
        let RuntimeState {
            run,
            playhead_armed,
            imports,
            searching,
            preview_busy: _,
            preload,
            inputs,
            redundancy,
        } = state;
        Self {
            playhead: run.playhead,
            active: run.active,
            fading: run.fading,
            tails: run.tails,
            timecode: run.timecode,
            playhead_armed,
            waiting: run.waiting,
            gaps: run.gaps,
            go_rejected: run.go_rejected,
            any_paused: run.any_paused,
            stopwatches: run.stopwatches,
            busses: run.busses,
            following: run.following,
            repeat: run.repeat,
            imports,
            searching,
            preload,
            inputs,
            redundancy,
            page: run.page,
            preview: run.preview,
            at: Some(at),
        }
    }

    fn progress(&self, fraction: f32, per_sec: f32) -> Progress {
        Progress { fraction: f64::from(fraction), per_sec: f64::from(per_sec), at: self.at }
    }

    /// The bar of a running cue: where it plays, or how much of the silence between two loop passes is over.
    pub fn active_progress(&self, active: &Active) -> Progress {
        let (fraction, per_sec) = active
            .loop_gap
            .map_or((active.progress, active.progress_per_sec), |gap| (gap.progress, gap.progress_per_sec));
        self.progress(fraction, per_sec)
    }

    /// The bar of a fade or wait.
    pub fn fading_progress(&self, fading: &Fading) -> Progress {
        self.progress(fading.progress, fading.progress_per_sec)
    }

    /// The preview's bar.
    pub fn preview_progress(&self, preview: &Preview) -> Progress {
        self.progress(preview.progress, preview.progress_per_sec)
    }

    pub fn active(&self, cue: CueId) -> Option<&Active> {
        self.active.iter().find(|active| active.cue == cue)
    }

    pub fn fading(&self, cue: CueId) -> Option<&Fading> {
        self.fading.iter().find(|fading| fading.cue == cue)
    }

    pub fn gap(&self, cue: CueId) -> Option<&Gap> {
        self.gaps.iter().find(|gap| gap.cue == cue)
    }

    pub fn waiting(&self, cue: CueId) -> Option<&Waiting> {
        self.waiting.iter().find(|waiting| waiting.cue == cue)
    }

    /// The chain the cue waits for to be started by.
    pub fn following(&self, cue: CueId) -> Option<&Following> {
        self.following.iter().find(|follow| follow.cue == cue)
    }

    /// Copy progress (0…1) of a file being copied in, by stored path.
    pub fn import(&self, file: &str) -> Option<f64> {
        self.imports.iter().find(|copy| copy.file == file).map(|copy| f64::from(copy.progress))
    }

    /// Anything still plays: running, waiting, fading or between items, and not paused. Like the backend's toggle,
    /// PAUSE ALL pauses then, else it resumes what is paused. What only rings on counts where nothing else runs.
    pub fn playing(&self) -> bool {
        let runs = self.active.iter().any(|active| !active.paused)
            || self.fading.iter().any(|fading| !fading.paused)
            || self.waiting.iter().any(|waiting| !waiting.paused)
            || self.gaps.iter().any(|gap| !gap.paused);
        let holds = || {
            self.active.iter().any(|active| active.paused)
                || self.fading.iter().any(|fading| fading.paused)
                || self.waiting.iter().any(|waiting| waiting.paused)
                || self.gaps.iter().any(|gap| gap.paused)
        };
        runs || (self.tails.iter().any(|tail| !tail.paused) && !holds())
    }

    /// PAUSE ALL resumes: nothing plays and something is paused.
    pub fn resumes(&self) -> bool {
        !self.playing() && self.any_paused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the show thread's toggle ([`jq_core::Action::TogglePauseAll`]) decides.
    #[test]
    fn what_rings_on_counts_for_a_pause_where_nothing_else_runs() {
        let tail = |paused| Tail { cue: CueId::new(), level_db: 0.0, paused, fading_out: None };
        let state = |active: Vec<bool>, tails: Vec<bool>| RunState {
            any_paused: active.iter().chain(&tails).any(|paused| *paused),
            active: active.into_iter().map(|paused| Active { paused, ..Active::default() }).collect(),
            tails: tails.into_iter().map(tail).collect(),
            ..RunState::default()
        };
        assert!(state(vec![], vec![false]).playing());
        assert!(state(vec![], vec![true]).resumes());
        assert!(state(vec![true], vec![false]).resumes(), "the paused cue decides");
        assert!(state(vec![false], vec![true]).playing());
        assert!(state(vec![], vec![true, false]).playing());
    }
}
