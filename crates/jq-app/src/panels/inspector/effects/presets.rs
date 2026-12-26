//! The line above the effects that are from a library preset: which one, whether they follow it or were changed since, and
//! what can be done about that: back to the preset or on to its newer version, the change stored in the preset, and the
//! effects detached from it. Of several cues only the presets that all of them have at the same place are shown.
//!
//! The following itself is the backend's (`session/follow.rs`): a change stored in the preset is only written into the
//! library here, and what follows it, these effects too, is brought along there. As an undo does not take that back, it is
//! asked first, with how much of the show changes.

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, FontWeight, Role, SharedString, TestSupportExt, div, px, rgb};
use jq_backend::library::Libraries;
use jq_show::{Chain, ChainRef, Effect, EffectKind};

use super::{ChainView, Owner};
use crate::assets::Icon;
use crate::dialogs::question::{Answer, Ask};
use crate::effects::chain::chain_text;
use crate::format::joined;
use crate::i18n::t;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{Button, Tip, TipExt, commit_typing, ghost, icon};

/// How the effects from a preset stand to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    Follows,
    /// By hand, in one of the cues at least.
    Changed,
    /// There is a later version that was not followed: an undo took it back, or nothing followed since (in show mode).
    Newer,
    /// As [`Standing::Newer`], but the chain would get too long.
    NoRoom,
    /// The library is not on this computer, or has the preset no more.
    Missing,
}

impl Standing {
    fn text(self) -> String {
        match self {
            Self::Follows => t!("effects.follow.follows"),
            Self::Changed => t!("effects.follow.changed"),
            Self::Newer => t!("effects.follow.newer"),
            Self::NoRoom => t!("effects.follow.no_room"),
            Self::Missing => t!("effects.follow.missing"),
        }
    }

    /// What that means, for the tip.
    fn about(self) -> String {
        match self {
            Self::Follows => t!("effects.follow.follows_tip"),
            Self::Changed => t!("effects.follow.changed_tip"),
            Self::Newer => t!("effects.follow.newer_tip"),
            Self::NoRoom => t!("effects.follow.no_room_tip"),
            Self::Missing => t!("effects.follow.missing_tip"),
        }
    }
}

/// What the preset at `at` is now: as its library has it, or, where that is older or gone, as the chain has kept it.
fn latest(chain: &Chain, at: usize, libraries: Option<&Libraries>) -> Option<ChainRef> {
    let kept = chain.presets().get(at)?;
    let found = libraries.and_then(|libraries| libraries.chain(kept));
    Some(found.filter(|found| found.revision >= kept.revision).unwrap_or_else(|| kept.clone()))
}

fn standing(chain: &Chain, at: usize, libraries: Option<&Libraries>) -> Standing {
    let (Some(kept), Some(latest)) = (chain.presets().get(at), latest(chain, at, libraries)) else {
        return Standing::Missing;
    };
    if chain.is_changed(at) {
        Standing::Changed
    } else if !latest.is_like(kept) {
        if chain.has_room_for(at, &latest) { Standing::Newer } else { Standing::NoRoom }
    } else if libraries.is_none_or(|libraries| libraries.chain(kept).is_none()) {
        Standing::Missing
    } else {
        Standing::Follows
    }
}

/// The settings the effect at `at` is set back to: those of its preset, but for the side-chain, which is no change of
/// one; else those of a new one there.
pub(super) fn settings_of_new(chain: &Chain, at: usize, on_bus: bool) -> Option<EffectKind> {
    let effect = chain.get(at)?;
    Some(match chain.original(effect.id) {
        Some(Effect { kind, .. }) => {
            let mut kind = kind.clone();
            kind.set_side_chain(effect.kind.side_chain().map(String::from));
            kind
        }
        None => EffectKind::new(effect.kind.of(), on_bus),
    })
}

impl ChainView {
    /// The presets that all of the edited chains have, by their place among the presets, each with the effect it begins at.
    fn common_presets(&self) -> Vec<(usize, usize)> {
        let Some([first, others @ ..]) = self.edited.as_ref().map(|edited| &edited.chains[..]) else {
            return Vec::new();
        };
        let begins = |chain: &Chain, at: usize| chain.span(at).map(|span| span.start);
        let common = |(at, preset): (usize, &ChainRef)| {
            let start = begins(first, at)?;
            let same = |chain: &Chain| {
                chain.presets().get(at).is_some_and(|other| other.is_of(preset))
                    && begins(chain, at) == Some(start)
            };
            others.iter().all(same).then_some((at, start))
        };
        first.presets().iter().enumerate().filter_map(common).collect()
    }

    /// The lines above the effect at `start`: usually none, or one.
    pub(super) fn preset_lines(&self, start: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let here = self.common_presets().into_iter().filter(|(_, begins)| *begins == start);
        here.map(|(at, _)| self.preset_line(at, cx)).collect()
    }

    /// Asks whether `effects` are to take the place of those in the library's preset `kept`, and stores them there.
    fn ask_to_store(&self, kept: ChainRef, effects: Vec<Effect>, cx: &mut Context<Self>) {
        let owner = self.edited.as_ref().and_then(|edited| chain_owner(&edited.owner));
        let (cues, busses) = self.store.read(cx).show.as_ref().map_or((0, 0), |show| {
            let show = &show.view.show;
            let chains = show.preset_chains();
            let others = chains.iter().filter(|(own, _)| Some(own) != owner.as_ref());
            let follows = others.filter(|(_, chain)| {
                let mut presets = chain.presets().iter().enumerate();
                presets.any(|(at, preset)| preset.is_of(&kept) && !chain.is_changed(at))
            });
            let (cues, busses): (Vec<_>, Vec<_>) =
                follows.partition(|(own, _)| matches!(own, jq_show::ChainOwner::Cue(_)));
            (cues.len(), busses.len())
        });
        let counted = [
            (cues > 0).then(|| t!("notice.effects_updated.cues", count = cues)),
            (busses > 0).then(|| t!("notice.effects_updated.busses", count = busses)),
        ];
        let here = match joined(counted.into_iter().flatten()) {
            none if none.is_empty() => t!("effects.follow.store_alone"),
            places => t!("effects.follow.store_others", places = places),
        };
        let name = self.store.read(cx).libraries().and_then(|own| own.chain(&kept)).map(|now| now.name);
        let question = Ask {
            title: t!("effects.follow.store_title", preset = name.unwrap_or_else(|| kept.name.clone())),
            text: format!("{here} {}", t!("effects.follow.store_text")),
            answers: vec![
                Answer::new(t!("common.cancel")),
                Answer::focused(t!("effects.follow.store_answer")),
            ],
            escape: Some(0),
        };
        let store = self.store.clone();
        let answer = store.update(cx, |store, cx| store.ask(question, cx));
        cx.spawn(async move |_, cx| {
            if answer.await == Some(1) {
                let change = |libraries: &Libraries| libraries.replace_chain(&kept, &effects);
                store.update(cx, |store, cx| store.change_libraries(change, cx));
            }
        })
        .detach();
    }

    fn preset_line(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let chains = self.edited.as_ref().map(|edited| edited.chains.clone()).unwrap_or_default();
        let libraries = self.store.read(cx).libraries().cloned();
        let of = |chain: &Chain| standing(chain, at, libraries.as_deref());
        // What concerns one of several is said of all.
        let standings: Vec<Standing> = chains.iter().map(of).collect();
        let has = |standing: Standing| standings.contains(&standing);
        let order = [Standing::Changed, Standing::Newer, Standing::NoRoom, Standing::Missing];
        let standing = order.into_iter().find(|standing| has(*standing)).unwrap_or(Standing::Follows);

        let chain = &chains[0];
        let kept = chain.presets()[at].clone();
        let found = libraries.as_ref().and_then(|libraries| libraries.chain(&kept));
        let name = found.as_ref().map_or(&kept.name, |found| &found.name).clone();
        // With effects of the chain's own around it, which ones it is about.
        let block = chain.block(at);
        let which = (block.len() < chain.len()).then(|| format!("({})", chain_text(block)));
        let state = format!("· {}", standing.text());
        let told = [Some(name.clone()), which.clone(), Some(state.clone())];
        let told = told.into_iter().flatten().collect::<Vec<_>>().join(" ");
        let where_from = libraries.as_ref().and_then(|libraries| libraries.library(kept.library));
        let where_from = where_from.map(|library| crate::library::localized(&library.name));
        let where_from = where_from.map(|library| t!("effects.follow.library", library = library));
        let lines = [Some(name.clone()), where_from, Some(standing.about())];
        let tip = lines.into_iter().flatten().collect::<Vec<_>>().join("\n");

        let locked = self.locked();
        let back = matches!(standing, Standing::Changed | Standing::Newer | Standing::NoRoom).then(|| {
            let (glyph, label) = match standing {
                Standing::Changed => (Icon::ArrowCounterClockwise, t!("effects.follow.back", preset = &name)),
                _ => (Icon::ArrowCircleUp, t!("effects.follow.update", preset = &name)),
            };
            let room = |chain: &Chain| {
                latest(chain, at, libraries.as_deref()).is_some_and(|latest| chain.has_room_for(at, &latest))
            };
            let has_room = chains.iter().all(room);
            let enabled = !locked && has_room;
            // Of those not changed the line says that there is none.
            let label =
                if has_room || standing == Standing::NoRoom { label } else { Standing::NoRoom.about() };
            let libraries = libraries.clone();
            line_button("effects-preset-back", enabled, glyph, label).on_click(cx.listener(
                move |this, _, window, cx| {
                    commit_typing(window, cx);
                    let libraries = libraries.clone();
                    let change = move |chain: &mut Chain| {
                        if let Some(latest) = latest(chain, at, libraries.as_deref()) {
                            chain.take(at, &latest);
                        }
                    };
                    this.write(change, cx);
                },
            ))
        });
        let store = (standing == Standing::Changed && !self.several()).then(|| {
            let own = found.is_some() && libraries.as_ref().is_some_and(|own| own.is_own(kept.library));
            let label = match own {
                true => t!("effects.follow.store", preset = &name),
                false => t!("effects.follow.not_own"),
            };
            let effects = block.to_vec();
            line_button("effects-preset-store", own && !locked, Icon::FloppyDisk, label).on_click(
                cx.listener(move |this, _, window, cx| {
                    commit_typing(window, cx);
                    this.ask_to_store(kept.clone(), effects.clone(), cx);
                }),
            )
        });
        let label = t!("effects.follow.detach", preset = &name);
        let detach = line_button("effects-preset-detach", !locked, Icon::LinkSimpleBreak, label).on_click(
            cx.listener(move |this, _, window, cx| {
                commit_typing(window, cx);
                this.write(move |chain| chain.detach(at), cx);
            }),
        );
        let muted = rgb(color::MUTED_FOREGROUND);
        let label = div()
            .id("effects-preset")
            .role(Role::Label)
            .aria_label(SharedString::from(told.clone()))
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(space(1.5))
            .child(div().flex_none().text_color(muted).child(icon(Icon::Books, px(14.0))))
            .child(
                div()
                    .min_w_0()
                    .flex_shrink(1.0)
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(color::FG_2))
                    .child(name),
            )
            // Where it is narrow the effects give way first, and what is said of the preset never.
            .children(
                which
                    .map(|which| div().min_w_0().flex_shrink(20.0).truncate().text_color(muted).child(which)),
            )
            .child(div().flex_none().text_color(muted).child(state))
            .with_tip(Tip::new(tip))
            .test_support();
        div()
            .id(("effects-preset-line", at))
            .flex()
            .items_center()
            .gap(space(1.0))
            .pl(space(3.0))
            .pr(space(2.0))
            .h(space(7.0))
            .rounded(radius::MD)
            .text(text::XS)
            .child(label)
            .children(back)
            .children(store)
            .child(detach)
            .test_support()
            .into_any_element()
    }
}

/// A button of the line, whose tip is its name.
fn line_button(id: &'static str, enabled: bool, glyph: Icon, label: String) -> Button {
    ghost(id, enabled).with_small_icon(glyph, label.clone()).with_tip(Tip::new(label))
}

/// Whose chain an operator's edit from outside the view goes to; `None` for several cues.
pub(super) fn chain_owner(owner: &Owner) -> Option<jq_show::ChainOwner> {
    match owner {
        Owner::Cue(id) | Owner::State { cue: id, .. } => Some(jq_show::ChainOwner::Cue(*id)),
        Owner::Bus(id) => Some(jq_show::ChainOwner::Bus(id.clone())),
        Owner::Cues(_) => None,
    }
}
