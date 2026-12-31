//! The own cues of triggers: making one and opening it in its dialog, for whatever shows a trigger (the waveform dialog, the
//! inspector). An [`OwnPlace`] says whose trigger it is and where the cue goes with "Done"; the buttons, the add menu and
//! the library dialog need nothing else.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{Anchor, App, Entity, Window, div, px};
use jq_backend::backend::Request;
use jq_backend::session::{Brought, EditOp, OpenWorking, Problem, WorkingDraft, WorkingEvent, WorkingHost};
use jq_show::{Cue, CueId, MarkPlace, MarkTrigger, TriggerId};

use crate::assets::Icon;
use crate::commands::{self, Place};
use crate::dialogs::DialogKind;
use crate::i18n::t;
use crate::model::ShowModel;
use crate::panels::cues::entries;
use crate::panels::cues::toolbar::{Adds, add_groups_at};
use crate::problems::problem_text;
use crate::store::Store;
use crate::theme::space;
use crate::widgets::{MenuExt, MenuItem, Tip, TipExt, icon, outline, outline_icon};

/// Where the cue with the trigger is when a cue is opened or made for it: a draft with what that has brought so far, or the
/// show. `None`: there is none any more.
type Host = Rc<dyn Fn(&App) -> Option<(WorkingHost, Brought)>>;
/// Takes the cue into the draft.
type Taken = Rc<dyn Fn(WorkingDraft, &mut App)>;

/// The trigger an own cue is for.
#[derive(Clone)]
pub struct OwnPlace {
    trigger: TriggerId,
    host: Host,
    taken: Taken,
}

impl OwnPlace {
    /// Of a cue of the show: "Done" writes it there.
    pub fn in_show(host: CueId, trigger: TriggerId) -> Self {
        Self {
            trigger,
            host: Rc::new(move |_| Some((WorkingHost::Show(host), Brought::default()))),
            taken: Rc::new(|_, _| {}),
        }
    }

    /// Of a dialog's draft: `host` gives it as it is then, `taken` puts the cue into it.
    pub fn in_draft(
        trigger: TriggerId,
        host: impl Fn(&App) -> Option<(Cue, Brought)> + 'static,
        taken: impl Fn(WorkingDraft, &mut App) + 'static,
    ) -> Self {
        let host = move |cx: &App| {
            let (cue, brought) = host(cx)?;
            Some((WorkingHost::Draft(Box::new(cue)), brought))
        };
        Self { trigger, host: Rc::new(host), taken: Rc::new(taken) }
    }

    pub fn take(&self, draft: WorkingDraft, cx: &mut App) {
        (self.taken)(draft, cx);
    }
}

/// An own cue ready to be edited, for its dialog.
pub struct Opened {
    pub event: WorkingEvent,
    pub place: OwnPlace,
}

/// Opens the dialog on the own cue of a trigger, or on a new one made by `make`; refused, that is an error notice.
pub fn open(store: &Entity<Store>, place: OwnPlace, make: Option<EditOp>, cx: &mut App) {
    open_after(store, place, make, |_, _| {}, cx);
}

/// [`open`], calling `ready` right before the dialog opens (`true`) or once it is known that it does not (`false`).
pub fn open_after(
    store: &Entity<Store>,
    place: OwnPlace,
    make: Option<EditOp>,
    ready: impl FnOnce(bool, &mut App) + 'static,
    cx: &mut App,
) {
    let store = store.clone();
    // (Not at once: the draft may just be changed.)
    cx.spawn(async move |cx| {
        let answer = cx.update(|cx| {
            let (host, brought) = (place.host)(cx)?;
            let open = OpenWorking { host, trigger: place.trigger, make: make.map(Box::new), brought };
            Some(store.read(cx).request(|reply| Request::OpenWorking(Box::new(open), reply), cx))
        });
        let answer = match answer {
            Some(answer) => answer.await,
            None => None,
        };
        cx.update(|cx| {
            ready(matches!(answer, Some(Ok(Some(_)))), cx);
            store.update(cx, |store, cx| match answer {
                Some(Ok(Some(event))) => {
                    store.own_cue = Some(Opened { event, place });
                    store.open_dialog(DialogKind::OwnCue, cx);
                }
                Some(Err(e)) => store.fail(e, cx),
                Some(Ok(None)) | None => {}
            });
        });
    })
    .detach();
}

/// Makes what an entry of the add menu adds the trigger's own cue; files and presets are picked first.
fn add(store: &Entity<Store>, place: OwnPlace, adds: Adds, window: &Window, cx: &mut App) {
    match adds {
        Adds::Cue(add) => {
            if let Some(op) = commands::add_op(add, Place::on_trigger(), None) {
                open(store, place, Some(op), cx);
            }
        }
        Adds::Files(files) => {
            let picked = commands::pick_files(store, files, Place::on_trigger(), window, cx);
            let store = store.clone();
            cx.spawn(async move |cx| {
                if let Some(op) = picked.await {
                    cx.update(|cx| open(&store, place, Some(op), cx));
                }
            })
            .detach();
        }
        Adds::Library => store.update(cx, |store, cx| {
            store.making = Some(place);
            commands::open_library_at(store, Place::on_trigger(), cx);
        }),
    }
}

/// "New cue", with the add menu, and "Edit" where the trigger has a cue of its own. In a row of an inspector they are icons
/// (`brief`). None where a trigger can only start cues of the list: that of an own cue.
pub fn buttons(
    number: usize,
    trigger: &MarkTrigger,
    place: OwnPlace,
    brief: bool,
    locked: bool,
    store: &Entity<Store>,
    cx: &App,
) -> Option<gpui_kit::Div> {
    if store.read(cx).copy().is_some() {
        return None;
    }
    let edit = trigger.own_cue().map(|_| {
        let (store, place) = (store.clone(), place.clone());
        let id = ("own-cue-edit", number);
        let button = match brief {
            true => outline_icon(id, Icon::PencilSimple, true).accessibility_label(t!("own_cue.edit")),
            false => outline(id, true).labelled_with(icon(Icon::PencilSimple, px(14.0)), t!("own_cue.edit")),
        };
        // What is typed in a field goes first, as the cue is opened with it.
        let edit = button.on_click(move |_, window, cx| {
            crate::widgets::commit_typing(window, cx);
            open(&store, place.clone(), None, cx);
        });
        match brief {
            true => edit.with_tip(Tip::new(t!("own_cue.edit"))),
            false => edit,
        }
    });
    let id = ("own-cue-new", number);
    let new = match brief {
        true => outline_icon(id, Icon::Plus, !locked).accessibility_label(t!("own_cue.new")),
        false => outline(id, !locked)
            .labelled_with(icon(Icon::Plus, px(14.0)), t!("own_cue.new"))
            .child(icon(Icon::CaretDown, px(14.0))),
    };
    let store = store.clone();
    let new = new.menu(Anchor::TopRight, move |menu, window, cx| {
        crate::widgets::commit_typing(window, cx);
        let can_paste = store.read(cx).can_paste();
        let (paste, to) = (store.clone(), place.clone());
        let (add_to, at) = (store.clone(), place.clone());
        let menu = menu.accessibility_label(t!("own_cue.new"));
        entries::add_entries(
            menu,
            add_groups_at(Place::on_trigger()),
            |_| true,
            move |adds, window, cx| add(&add_to, at.clone(), adds, window, cx),
        )
        .separator()
        .item(
            MenuItem::new(t!("cuemenu.paste")).icon(Icon::Clipboard).disabled(!can_paste).on_click(
                move |_, cx| {
                    open(&paste, to.clone(), Some(EditOp::Paste { after: None, linked: false }), cx);
                },
            ),
        )
    });
    Some(div().flex().flex_none().gap(space(1.5)).child(new).children(edit))
}

/// What is wrong with the own cue of a trigger at `at` of cue `host`: as was said with it when it came into a draft
/// (`told`, all that was said so far), else as the show has it.
pub fn problems(
    show: &ShowModel,
    host: CueId,
    at: MarkPlace,
    trigger: &MarkTrigger,
    told: &[(Cue, Vec<Problem>)],
) -> Vec<String> {
    let Some(own) = trigger.own_cue() else { return Vec::new() };
    let said = told.iter().find(|(cue, _)| cue == own);
    let known = match said {
        Some((_, problems)) => problems.as_slice(),
        None => {
            let shown = show.cue(host).and_then(|host| host.trigger(trigger.id));
            let info =
                show.info(host).filter(|_| shown.is_some_and(|(_, shown)| shown.own_cue() == Some(own)));
            info.map(|info| info.problems.as_slice()).unwrap_or_default()
        }
    };
    let of_own = |problem: &Problem| match problem {
        Problem::OwnCue { place, title, problem } if said.is_some() || *place == at => {
            // One of a cue in its group is told with that.
            Some(if *title == own.title { problem_text(problem) } else { named(title, problem) })
        }
        _ => None,
    };
    known.iter().filter_map(of_own).collect()
}

fn named(title: &str, problem: &Problem) -> String {
    t!("own_cue.problem_in", cue = crate::cue::quoted(title), problem = problem_text(problem))
}

#[cfg(test)]
mod tests {
    use jq_backend::session::CueProblem;
    use jq_show::{CueKind, CueStart, Mark, Show, SoundCue, WaitCue};

    use super::*;
    use crate::commands::Add;
    use crate::model::{CueInfo, View};

    #[test]
    fn a_trigger_can_have_any_cue_but_a_scene_marker() {
        let added: Vec<Adds> = add_groups_at(Place::on_trigger())
            .into_iter()
            .flat_map(|(_, all)| all)
            .map(|(_, _, adds)| adds)
            .collect();
        assert!(added.contains(&Adds::Cue(Add::Wait)) && added.contains(&Adds::Library));
        assert!(!added.contains(&Adds::Cue(Add::Scene)));
    }

    /// The problems of an own cue are the show's until it is another one, then those that came with it.
    #[test]
    fn problems_are_told_of_the_cue_as_it_is() {
        let own =
            |title: &str| Cue { title: title.into(), ..Cue::new(CueKind::Wait(WaitCue { duration: 1.0 })) };
        let (shown, edited) = (own("Thunder"), own("Rain"));
        let mark = Mark::trigger(5.0, Some(CueStart::Own(Box::new(shown.clone()))));
        let music =
            Cue::new(CueKind::Sound(SoundCue { marks: vec![mark.clone()], ..SoundCue::new("a.wav") }));
        let id = music.id;
        let at = |at| MarkPlace { item: None, at };
        let problem = |title: &str, problem| Problem::OwnCue {
            place: at(5.0),
            title: title.into(),
            problem: Box::new(Problem::Cue(problem)),
        };
        let mut view = View { show: Show { cues: vec![music], ..Show::default() }, ..View::default() };
        let problems_of = vec![problem("Thunder", CueProblem::FileMissing)];
        view.cue_info.insert(id, CueInfo { problems: problems_of, ..CueInfo::default() });
        let show = ShowModel::new(view);
        let trigger = mark.as_trigger().unwrap();
        let missing = problem_text(&Problem::Cue(CueProblem::FileMissing));
        assert_eq!(problems(&show, id, at(5.0), trigger, &[]), std::slice::from_ref(&missing));
        // Another cue in its place, with one of a group's cues.
        let trigger =
            MarkTrigger { starts: Some(CueStart::Own(Box::new(edited.clone()))), ..trigger.clone() };
        assert!(problems(&show, id, at(5.0), &trigger, &[]).is_empty());
        let told = [(edited, vec![problem("Drops", CueProblem::FileMissing)])];
        let found = problems(&show, id, at(7.0), &trigger, &told);
        assert!(
            matches!(&found[..], [text] if text.contains("Drops") && text.ends_with(&missing)),
            "{found:?}"
        );
    }
}
