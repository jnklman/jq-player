//! What a computer that does not lead still does of what is asked of it. All else is refused: with an error where
//! somebody waits for an answer, else it is counted ([`super::RedundancyState::refused`]).

use jq_core::command::Edit;
use jq_core::error::{AppError, Error};
use jq_core::osc::Incoming;
use jq_core::{Action, SharedSettings};

use super::{Call, Redundancy, Stage, TakenBy};
use crate::backend::{Reply, Request};
use crate::session::redundancy::Pressed;
use crate::session::{EditOp, Session, WorkingRequest};

/// Handles a request that is about the two computers and stops one that this one may not do now; any other comes back.
pub(crate) fn admit(request: Request, redundancy: &mut Redundancy, stage: &mut Stage<'_>) -> Option<Request> {
    match request {
        Request::Redundancy(call, reply) => {
            let _ = reply.send(redundancy.call(call, stage));
            return None;
        }
        // (It has woken the show thread, which looks at the connection after the requests.)
        Request::LinkNews => return None,
        Request::FinishLink(reply) => {
            redundancy.finish(reply);
            return None;
        }
        _ => {}
    }
    if redundancy.phase().leads() {
        return Some(request);
    }
    // A show of this computer's own may still be saved.
    let is_copy = stage.session.as_ref().is_some_and(Session::is_copy);
    match request {
        // The show thread closes what is still open then.
        Request::CloseShow(reply) => match redundancy.leave_with_show(stage) {
            Ok(()) => Some(Request::CloseShow(reply)),
            Err(e) => {
                let _ = reply.send(Err(e));
                None
            }
        },
        Request::Open(_, reply)
        | Request::New { reply, .. }
        | Request::SetShowMode(_, reply)
        | Request::Rename(_, reply)
        | Request::StopAndSetSettings(_, reply)
        | Request::MidiLearn(Some(_), reply) => refuse(&reply, redundancy),
        Request::Save(reply) | Request::SaveOver(reply) | Request::SaveCopy(_, reply) if is_copy => {
            refuse(&reply, redundancy)
        }
        Request::SaveAsPlan(reply) if is_copy => refuse(&reply, redundancy),
        Request::SaveAs { prepared, reply, .. } if is_copy => {
            prepared.undo();
            refuse(&reply, redundancy)
        }
        // For tidying up: the primary may be about to need a file.
        Request::UsedMedia(reply) => refuse(&reply, redundancy),
        // Where the files of a copy are is this computer's own business.
        Request::SetMediaDir(_, reply) if !is_copy => refuse(&reply, redundancy),
        Request::Edit(op, reply) if !matches!(*op, EditOp::Copy { .. }) => refuse(&reply, redundancy),
        Request::EditInRun(_, _, reply) | Request::UpdateCue(_, _, reply) => refuse(&reply, redundancy),
        // A working copy can be looked at, as the show can, and what was opened before is still there.
        Request::OpenWorking(open, reply) if open.make.is_some() => refuse(&reply, redundancy),
        Request::Working(_, WorkingRequest::Edit(_, reply) | WorkingRequest::EditInRun(_, _, reply)) => {
            refuse(&reply, redundancy)
        }
        Request::Working(_, WorkingRequest::Done(reply)) => refuse(&reply, redundancy),
        Request::LiveCue(_) | Request::Working(_, WorkingRequest::LiveCue(_)) => None,
        Request::Action(action) if !is_preview(&action) => {
            redundancy.refuse();
            None
        }
        Request::Actions(actions) => {
            let previews: Vec<Action> = actions.iter().filter(|action| is_preview(action)).copied().collect();
            if previews.len() < actions.len() {
                redundancy.refuse();
            }
            Some(Request::Actions(previews))
        }
        Request::Control(_) | Request::OscOnSelected(..) => {
            redundancy.refuse();
            None
        }
        Request::Midi(message) => {
            let pressed =
                stage.session.as_mut().map_or(Pressed::Nothing, |session| session.midi_press(&message));
            control(pressed, redundancy, stage)
        }
        Request::Osc(messages, _waiting) => {
            for message in messages {
                let pressed =
                    stage.session.as_ref().map_or(Pressed::Nothing, |session| session.osc_press(&message));
                control(pressed, redundancy, stage);
            }
            None
        }
        Request::Command(command, cues, reply) => {
            let Some(session) = stage.session.as_ref() else {
                let _ = reply.send(Err(AppError::NoShow.into()));
                return None;
            };
            // (What is wrong with it is said by the session.)
            let Ok(plan) = session.command_plan(&command, &cues) else {
                return Some(Request::Command(command, cues, reply));
            };
            if plan.incoming == [Incoming::TakeOver] {
                let done = redundancy.call(Call::TakeOver { by_control: false }, stage);
                let done = done.map(|()| {
                    Ok(jq_core::command::Done { plan, locked_out: false, added: Vec::new(), revision: 0 })
                });
                let _ = reply.send(done);
                return None;
            }
            let harmless = match &plan.edit {
                Some(edit) => matches!(edit, Edit::Copy | Edit::Ui(_) | Edit::Help(_)),
                None => plan
                    .incoming
                    .iter()
                    .all(|incoming| matches!(incoming, Incoming::Action(action) if is_preview(action))),
            };
            if harmless {
                return Some(Request::Command(command, cues, reply));
            }
            let _ = reply.send(Err(redundancy.refusal()));
            None
        }
        Request::SetSettings(mut settings, reply) => {
            if let Some(session) = stage.session.as_ref() {
                settings.show_mode = session.settings().show_mode;
                if session.has_shared_settings() {
                    SharedSettings::of(session.settings()).lay_over(&mut settings);
                }
            }
            Some(Request::SetSettings(settings, reply))
        }
        // What is only of this computer, and what is only asked.
        Request::Save(_)
        | Request::SaveOver(_)
        | Request::SaveCopy(..)
        | Request::SaveAsPlan(_)
        | Request::SaveAs { .. }
        | Request::SaveDone
        | Request::View(_)
        | Request::RemotePreview(..)
        | Request::Action(_)
        | Request::Edit(..)
        | Request::PreviewAt(..)
        | Request::PreviewDraft(..)
        | Request::PreviewVamp(..)
        | Request::OpenWorking(..)
        | Request::Working(
            _,
            WorkingRequest::Preview(_) | WorkingRequest::PreviewAt(..) | WorkingRequest::Cancel,
        )
        | Request::StopUpdate(_)
        | Request::DraftOver(_)
        | Request::FilesBrought
        | Request::SetKeepAwake(..)
        | Request::Recover(..)
        | Request::DiscardAutosave(_)
        | Request::FlushMidi(_)
        | Request::OscFromSelf
        | Request::StartupSurvived
        | Request::MidiLearn(None, _)
        | Request::SetAudioDir(..)
        | Request::SetMediaDir(..)
        | Request::SetGeneralSettings(..)
        | Request::SetLayout(..)
        | Request::HearMatrix(_)
        | Request::HearPreviewLevel(_)
        | Request::HearInputs(_)
        | Request::TestTimecode(_)
        | Request::ListInputs(..)
        | Request::ListPrograms(_)
        | Request::WatchEffects(_)
        | Request::SetSelectionMode(..)
        | Request::RescanMedia(_)
        | Request::CheckLevelLimits(..)
        | Request::CloseCheck(_)
        | Request::Redundancy(..)
        | Request::LinkNews
        | Request::FinishLink(_) => Some(request),
        #[cfg(test)]
        Request::End => Some(request),
    }
}

fn refuse<T>(reply: &Reply<T>, redundancy: &Redundancy) -> Option<Request> {
    let _ = reply.send(Err::<T, Error>(redundancy.refusal()));
    None
}

/// Sounds on this computer's preview output, and nowhere else.
fn is_preview(action: &Action) -> bool {
    matches!(action, Action::Preview(_) | Action::StopPreview)
}

/// Of all that MIDI and OSC could do only a takeover is done.
fn control(pressed: Pressed, redundancy: &mut Redundancy, stage: &mut Stage<'_>) -> Option<Request> {
    let refused = match pressed {
        Pressed::Nothing => false,
        Pressed::Control => true,
        Pressed::TakeOver => redundancy.take_over(TakenBy::Control, stage).is_err(),
    };
    if refused {
        redundancy.refuse();
    }
    None
}
