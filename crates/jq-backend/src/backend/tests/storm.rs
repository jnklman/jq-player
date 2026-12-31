//! Requests of all kinds in any order, several at a time: each is answered, nothing fails inside, and what the program was
//! told last is how things are.

use std::collections::BTreeMap;

use jq_core::{Control, SaveAsOptions};
use jq_show::{ControlKind, CueKind, Mark};

use super::*;
use crate::session::WorkingHost;

/// What a view says, to compare by.
fn said(event: ShowEvent) -> String {
    let Some(mut view) = event.view else { return "no show".into() };
    let info: BTreeMap<String, _> =
        std::mem::take(&mut view.cue_info).into_iter().map(|(id, info)| (format!("{id:?}"), info)).collect();
    format!("{view:?} {info:?}")
}

fn quiet_wav(path: &std::path::Path, frames: usize) {
    let mut wav = remote::render::wav_header(frames).to_vec();
    wav.resize(wav.len() + frames * 4, 0);
    std::fs::write(path, wav).unwrap();
}

/// One run; what does not fit is told with its seed.
fn storm(seed: u64, steps: usize) {
    let mut dice = fastrand::Rng::with_seed(seed);
    let dir = tempdir("backend-storm");
    let running = running(&dir);
    let backend = &running.backend;
    let sounds: Vec<PathBuf> = (0..4)
        .map(|i| {
            let folder = dir.join(format!("sounds{}", i % 2));
            std::fs::create_dir_all(&folder).unwrap();
            // Two of the same name.
            let path = folder.join(format!("{}.wav", i / 2));
            quiet_wav(&path, 4000 * (i + 1));
            path
        })
        .collect();
    let mut answers: Vec<(String, Box<dyn FnOnce() -> bool>)> = Vec::new();
    let mut cues: Vec<CueId> = Vec::new();
    let (mut made, mut show) = (0, None);
    // The working copy as it was shown last.
    let mut copy: Option<WorkingEvent> = None;
    let mut opened = Vec::new();
    let mut saving_as = Vec::new();
    running.create("Show0").recv_timeout(PATIENCE).unwrap().unwrap();
    for _ in 0..steps {
        if let Some(event) = running.shows.try_iter().last() {
            cues = event.view.iter().flat_map(|view| &view.show.cues).map(|cue| cue.id).collect();
            show = Some(event);
        }
        copy = running.working.try_iter().last().or(copy);
        let cue = |dice: &mut fastrand::Rng| dice.choice(&cues).copied().unwrap_or_else(CueId::new);
        let (reply, answer) = mpsc::channel();
        let edit = |op: EditOp| Request::Edit(Box::new(op), reply.clone());
        let mut fire = false;
        let request = match dice.usize(..42) {
            0 if dice.usize(..3) == 0 => {
                made += 1;
                let options =
                    Box::new(NewShowOptions { dir: Some(dir.clone()), ..NewShowOptions::default() });
                Request::New { name: format!("Show{made}"), options, reply: reply.clone() }
            }
            1 if dice.bool() => {
                let name = format!("Show{}", dice.usize(..=made));
                Request::Open(dir.join(&name).join(format!("{name}.jqshow")), reply.clone())
            }
            3 if dice.usize(..4) == 0 => Request::CloseShow(reply.clone()),
            4 | 5 => Request::Save(reply.clone()),
            6 if saving_as.len() < 6 => {
                made += 1;
                let (backend, dir, name) = (backend.clone(), dir.clone(), format!("Show{made}"));
                let options = SaveAsOptions { create_folder: true, copy_media: dice.bool() };
                saving_as.push(std::thread::spawn(move || {
                    let _ = crate::save_as::save_as(&backend, &dir, &name, options);
                }));
                continue;
            }
            7..=9 => {
                let import = crate::session::Import { copy_outside: dice.bool(), ..Default::default() };
                let paths = (0..dice.usize(1..5)).map(|_| dice.choice(&sounds).unwrap().clone()).collect();
                edit(EditOp::AddSounds { paths, index: Some(dice.usize(..5)), import, group: None })
            }
            10 => edit(EditOp::AddWait { index: None, group: None }),
            11 | 12 => {
                let kind =
                    *dice.choice(&[ControlKind::Volume, ControlKind::StartStop, ControlKind::Pause]).unwrap();
                edit(EditOp::AddControl { kind, index: None, targets: None, group: None })
            }
            13 => edit(EditOp::Delete { ids: vec![cue(&mut dice), cue(&mut dice)] }),
            14 | 15 => edit(EditOp::Undo),
            16 => edit(EditOp::Redo),
            17 => edit(EditOp::Group { ids: vec![cue(&mut dice), cue(&mut dice)] }),
            18 => edit(EditOp::Cut { ids: vec![cue(&mut dice)] }),
            19 => edit(EditOp::Paste { after: None, linked: dice.bool() }),
            20 => edit(EditOp::SetNormalization { target: -20.0, on_import: dice.bool() }),
            2 | 21 => Request::SetShowMode(dice.usize(..4) == 0, reply.clone()),
            22 => Request::Rename(format!("Name {}", dice.u8(..)), reply.clone()),
            23 => edit(EditOp::RevertToSaved),
            24 => Request::RescanMedia(reply.clone()),
            25 => Request::SetMediaDir(dir.join(format!("sounds{}", dice.usize(..2))), reply.clone()),
            26 => Request::Recover(dice.bool(), reply.clone()),
            27 => {
                let (reply, answer) = mpsc::channel();
                backend.send(Request::CloseCheck(reply)).unwrap();
                answers.push(("CloseCheck".into(), Box::new(move || answer.recv_timeout(PATIENCE).is_ok())));
                continue;
            }
            28 => {
                fire = true;
                Request::Control(Control::LoadAt { cue: Some(cue(&mut dice)), secs: 0.1 })
            }
            // A trigger for one of the sounds, then the dialog for its cue.
            29 | 30 => {
                let shown = show.as_ref().and_then(|event| event.view.as_ref());
                let id = cue(&mut dice);
                let Some(mut cue) = shown.and_then(|view| view.show.cue(id)).cloned() else { continue };
                let CueKind::Sound(sound) = &mut cue.kind else { continue };
                sound.marks.push(Mark::trigger(0.01, None));
                edit(EditOp::UpdateCue { cue: Box::new(cue) })
            }
            31 | 32 => {
                let shown = show.iter().filter_map(|event| event.view.as_ref());
                let mut triggers = shown
                    .flat_map(|view| &view.show.cues)
                    .flat_map(|cue| cue.triggers().map(move |(_, trigger)| (cue, trigger)));
                let Some((host, trigger)) = triggers.next() else { continue };
                let import = crate::session::Import { copy_outside: true, ..Default::default() };
                let paths = vec![dice.choice(&sounds).unwrap().clone()];
                let add = EditOp::AddSounds { paths, index: None, import, group: None };
                let make = (trigger.own_cue().is_none() || dice.bool()).then(|| Box::new(add));
                let host = match dice.bool() {
                    true => WorkingHost::Draft(Box::new(host.clone())),
                    false => WorkingHost::Show(host.id),
                };
                let open = OpenWorking { host, trigger: trigger.id, make, brought: Brought::default() };
                let (reply, answer) = mpsc::channel();
                backend.send(Request::OpenWorking(Box::new(open), reply)).unwrap();
                opened.push(answer);
                continue;
            }
            33..=36 => {
                let Some(WorkingEvent { id, shown: Ok(view), .. }) = &copy else { continue };
                let own = view.view.show.cue(view.own).unwrap().clone();
                let title = Cue { title: format!("{}", dice.u8(..)), ..own };
                Request::Working(
                    *id,
                    match dice.usize(..8) {
                        0 => WorkingRequest::Cancel,
                        1 | 2 => {
                            let (reply, answer) = mpsc::channel();
                            backend.send(Request::Working(*id, WorkingRequest::Done(reply))).unwrap();
                            let answered = move || answer.recv_timeout(PATIENCE).is_ok();
                            answers.push(("Done".into(), Box::new(answered)));
                            continue;
                        }
                        3 => WorkingRequest::Preview(view.own),
                        4 => WorkingRequest::Edit(Box::new(EditOp::Undo), reply.clone()),
                        5 => WorkingRequest::LiveCue(Box::new(title)),
                        _ => {
                            let op = Box::new(EditOp::UpdateCue { cue: Box::new(title) });
                            WorkingRequest::Edit(op, reply.clone())
                        }
                    },
                )
            }
            _ => {
                fire = true;
                let cue = cue(&mut dice);
                Request::Action(
                    *dice
                        .choice(&[
                            Action::Go,
                            Action::Go,
                            Action::StartCue(cue),
                            Action::SetPlayhead(cue),
                            Action::Preview(cue),
                            Action::StopAll,
                            Action::FadeAll,
                            Action::TogglePauseAll,
                            Action::PlayheadNext,
                        ])
                        .unwrap(),
                )
            }
        };
        fire |= matches!(
            request,
            Request::Working(
                _,
                WorkingRequest::Cancel | WorkingRequest::Preview(_) | WorkingRequest::LiveCue(_)
            )
        );
        let name = match &request {
            Request::Edit(op, _) => format!("{op:?}"),
            _ => "another".into(),
        };
        backend.send(request).unwrap();
        if !fire {
            answers.push((name, Box::new(move || answer.recv_timeout(PATIENCE).is_ok())));
        }
        if dice.usize(..4) == 0 {
            std::thread::sleep(Duration::from_millis(dice.u64(..12)));
        }
    }
    for (name, answered) in answers {
        assert!(answered(), "seed {seed}: no answer to {name}");
    }
    assert!(opened.iter().all(|answer| answer.recv_timeout(PATIENCE).is_ok()), "seed {seed}");
    saving_as.into_iter().for_each(|thread| thread.join().unwrap());
    // At rest what was told last is what is asked for now.
    backend.send(Request::Action(Action::StopAll)).unwrap();
    let mut state = None;
    let deadline = Instant::now() + PATIENCE;
    loop {
        std::thread::sleep(Duration::from_millis(1100));
        show = running.shows.try_iter().last().or(show);
        state = running.states.try_iter().last().or(state);
        let now = backend.ask_blocking(Request::View, PATIENCE).unwrap();
        let state_now = running.states.try_iter().last();
        let told = show.clone().map(said).unwrap_or_default();
        let is = said(now);
        if told == is && (state_now.is_none() || state_now == state) {
            break;
        }
        if Instant::now() > deadline {
            let differs =
                told.bytes().zip(is.bytes()).take_while(|(a, b)| a == b).count().saturating_sub(100);
            let part = |text: &str| text.chars().skip(differs).take(300).collect::<String>();
            panic!("seed {seed}: told\n{}\nis\n{}\n{state:?}\n{state_now:?}", part(&told), part(&is));
        }
    }
    assert_eq!(running.failures.load(Ordering::Relaxed), 0, "seed {seed}: internal errors");
    let writer = running.writer.clone();
    drop(running);
    writer.flush_all();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn requests_in_any_order_leave_the_program_with_the_present_state() {
    let runs = std::env::var("JQ_STORMS").ok().and_then(|runs| runs.parse().ok()).unwrap_or(2);
    let from = std::env::var("JQ_SEED").ok().and_then(|seed| seed.parse().ok()).unwrap_or(1);
    (from..from + runs).for_each(|seed| storm(seed, 150));
}
