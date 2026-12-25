//! The running cues as the "Running cues" panel lists them: each playing cue or playlist gap with the cues its chain
//! waits to start under it, and cues whose sound is over while their effects ring on.

use jq_show::CueId;

use crate::i18n::t;
use crate::model::{Active, Following, Gap, RunState, Tail, Waiting};

/// A running cue (or playlist gap) with what its chain does next.
pub struct Group<'a, T> {
    pub state: &'a T,
    /// What still rings on of an earlier run of it.
    pub tail: Option<&'a Tail>,
    /// Cues of its chain in their pre-wait.
    pub pre_waits: Vec<&'a Waiting>,
    /// Cues of its chain still to start.
    pub following: Vec<&'a Following>,
}

pub struct RunningList<'a> {
    pub active: Vec<Group<'a, Active>>,
    pub gaps: Vec<Group<'a, Gap>>,
    /// Cues of which only the effects ring on.
    pub tails: Vec<&'a Tail>,
    /// Pre-waits of no running chain (their own GO started them).
    pub pre_waits: Vec<&'a Waiting>,
    /// Waiting cues of no running chain.
    pub following: Vec<&'a Following>,
}

impl RunningList<'_> {
    /// Nothing runs: the panel says so.
    pub fn idle(&self) -> bool {
        self.active.is_empty()
            && self.gaps.is_empty()
            && self.tails.is_empty()
            && self.pre_waits.is_empty()
            && self.following.is_empty()
    }
}

/// The running cues as listed: a waiting cue is listed under the running cue its chain started with, else under the one
/// it waits for; cues in their pre-wait likewise under their chain's first cue, else on their own.
pub fn running_list(state: &RunState) -> RunningList<'_> {
    let running = |id: CueId| {
        state.active.iter().any(|active| active.cue == id) || state.gaps.iter().any(|gap| gap.cue == id)
    };
    let anchor = |follow: &Following| {
        if running(follow.root) {
            Some(follow.root)
        } else if running(follow.after) {
            Some(follow.after)
        } else {
            None
        }
    };
    let group = |cue: CueId| {
        let pre_waits = state.waiting.iter().filter(|wait| wait.root == cue && wait.cue != cue).collect();
        let following = state.following.iter().filter(|follow| anchor(follow) == Some(cue)).collect();
        let tail = state.tails.iter().find(|tail| tail.cue == cue);
        (pre_waits, following, tail)
    };
    RunningList {
        active: state
            .active
            .iter()
            .map(|active| {
                let (pre_waits, following, tail) = group(active.cue);
                Group { state: active, tail, pre_waits, following }
            })
            .collect(),
        gaps: state
            .gaps
            .iter()
            .map(|gap| {
                let (pre_waits, following, tail) = group(gap.cue);
                Group { state: gap, tail, pre_waits, following }
            })
            .collect(),
        tails: state.tails.iter().filter(|tail| !running(tail.cue)).collect(),
        pre_waits: state.waiting.iter().filter(|wait| wait.root == wait.cue || !running(wait.root)).collect(),
        following: state.following.iter().filter(|follow| anchor(follow).is_none()).collect(),
    }
}

/// The panel's title row: "2 active · 1 in pre-wait"; the counts after the first only where there are some.
pub fn count_line(state: &RunState) -> String {
    let (gaps, pre_waits, following) = (state.gaps.len(), state.waiting.len(), state.following.len());
    let mut parts = vec![t!("active.count_active", count = state.active.len())];
    if gaps > 0 {
        parts.push(t!("active.count_gaps", count = gaps));
    }
    if !state.tails.is_empty() {
        parts.push(t!("active.count_ringing", count = state.tails.len()));
    }
    if pre_waits > 0 {
        parts.push(t!("active.count_pre_wait", count = pre_waits));
    }
    if following > 0 {
        parts.push(t!("active.count_following", count = following));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use jq_core::ItemState;

    #[test]
    fn empty_without_anything_running() {
        let state = RunState::default();
        assert!(running_list(&state).idle());
        assert_eq!(count_line(&RunState::default()), t!("active.count_active", count = 0));
    }

    /// Under the cue where it runs again, else as a row of its own.
    #[test]
    fn what_rings_on_is_listed() {
        let [again, over] = std::array::from_fn(|_| CueId::new());
        let tail = |cue| Tail { cue, level_db: 0.0, paused: false, fading_out: None };
        let state = RunState {
            active: vec![Active { cue: again, ..Active::default() }],
            tails: vec![tail(again), tail(over)],
            ..RunState::default()
        };
        let list = running_list(&state);
        assert_eq!(list.active[0].tail, Some(&state.tails[0]));
        assert_eq!(list.tails, [&state.tails[1]]);
        assert!(count_line(&state).ends_with(&t!("active.count_ringing", count = 2)));
        let alone = RunState { tails: vec![tail(over)], ..RunState::default() };
        assert!(!running_list(&alone).idle());
    }

    /// As the remote page's `running.test.ts`.
    #[test]
    fn waiting_cues_go_under_their_chain_else_under_what_they_wait_for_else_alone() {
        let [a, b, p, a2, own, orphan, gone, f1, f2, f3, f4, x, nothing] =
            std::array::from_fn(|_| CueId::new());
        let waiting = |cue, root| Waiting { cue, remaining: 1.0, paused: false, root };
        let follow = |cue, after, root| Following { cue, after, root, paused: false, remaining: Some(1.0) };
        let state = RunState {
            active: vec![Active { cue: a, ..Active::default() }, Active { cue: b, ..Active::default() }],
            gaps: vec![Gap {
                cue: p,
                remaining: 1.0,
                next: ItemState { index: 1, file: 1, count: 2 },
                paused: false,
            }],
            waiting: vec![waiting(a2, a), waiting(own, own), waiting(orphan, gone)],
            following: vec![
                follow(f1, x, a),
                follow(f2, b, gone),
                follow(f3, p, p),
                follow(f4, nothing, gone),
            ],
            ..RunState::default()
        };
        let list = running_list(&state);
        let groups: Vec<_> = list
            .active
            .iter()
            .map(|group| {
                let waits: Vec<_> = group.pre_waits.iter().map(|wait| wait.cue).collect();
                let follows: Vec<_> = group.following.iter().map(|follow| follow.cue).collect();
                (group.state.cue, waits, follows)
            })
            .collect();
        assert_eq!(groups, [(a, vec![a2], vec![f1]), (b, vec![], vec![f2])]);
        assert_eq!(list.gaps[0].following.iter().map(|follow| follow.cue).collect::<Vec<_>>(), [f3]);
        assert_eq!(list.pre_waits.iter().map(|wait| wait.cue).collect::<Vec<_>>(), [own, orphan]);
        assert_eq!(list.following.iter().map(|follow| follow.cue).collect::<Vec<_>>(), [f4]);
        assert!(!list.idle());
        assert_eq!(
            count_line(&state),
            [
                t!("active.count_active", count = 2),
                t!("active.count_gaps", count = 1),
                t!("active.count_pre_wait", count = 3),
                t!("active.count_following", count = 4),
            ]
            .join(" · ")
        );
    }
}
