//! What is done with a whole chain: "+ Effect" with the kinds, the ready-made chains and those of the cue libraries,
//! storing one there, copying and pasting it between
//! cues and busses, one chain for several cues whose chains are not alike, and that of a target for an effect cue.

use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, Context, Role, SharedString, TestSupportExt, WeakEntity, div};
use jq_core::command::LibraryChain;
use jq_show::{Chain, EFFECT_PRESETS, Effect, EffectKind, EffectType, MAX_EFFECTS};

use super::presets::chain_owner;
use super::{ChainView, Chains, Owner};
use crate::assets::Icon;
use crate::control::effect_label;
use crate::dialogs::DialogKind;
use crate::dialogs::save_chain::SavingChain;
use crate::effects::chain::{chain_text, kind_hint, preset_label};
use crate::i18n::t;
use crate::theme::space;
use crate::widgets::{Menu, MenuExt, MenuItem, Tip, TipExt, commit_typing, ghost, hint, outline};

/// An entry that does `act` with the view.
fn entry(
    label: String,
    this: &WeakEntity<ChainView>,
    act: impl Fn(&mut ChainView, &mut Context<ChainView>) + 'static,
) -> MenuItem {
    let this = this.clone();
    MenuItem::new(label).on_click(move |window, cx| {
        commit_typing(window, cx);
        let _ = this.update(cx, |this, cx| act(this, cx));
    })
}

/// Puts `chains`, each with its name, into the menu under `heading`: each is added after the effects there are.
fn ready(
    menu: Menu,
    heading: String,
    chains: impl IntoIterator<Item = (String, Chain)>,
    this: &WeakEntity<ChainView>,
    view: &ChainView,
) -> Menu {
    chains.into_iter().fold(menu.separator().heading(heading), |menu, (name, effects)| {
        let (told, fits) = (chain_text(&effects), view.fits(effects.len()));
        let add = move |this: &mut ChainView, cx: &mut Context<ChainView>| this.add(effects.copy(), cx);
        menu.item(entry(name, this, add).hint(told).disabled(!fits))
    })
}

impl ChainView {
    /// "+ Effect"; with a full chain it says why there is none to add.
    pub(super) fn add_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let full = !self.fits(1);
        let button = outline("effect-add", !self.locked() && !full)
            .small_with(Icon::Plus, 14.0, t!("effects.add"))
            .menu(Anchor::TopLeft, move |menu, _, cx| {
                let Some(view) = this.upgrade() else { return menu };
                let view = view.read(cx);
                let on_bus = view.on_bus();
                let menu = menu.accessibility_label(t!("effects.add"));
                let menu = EffectType::ALL.into_iter().fold(menu, |menu, kind| {
                    let add = move |this: &mut ChainView, cx: &mut Context<ChainView>| {
                        this.add(vec![Effect::new(EffectKind::new(kind, on_bus))].into(), cx);
                    };
                    menu.item(entry(effect_label(kind), &this, add).hint(kind_hint(kind)))
                });
                let built_in = EFFECT_PRESETS
                    .into_iter()
                    .map(|preset| (preset_label(preset.key), preset.effects(on_bus).into()));
                let menu = ready(menu, t!("effects.presets"), built_in, &this, view);
                let own = view.store.read(cx).libraries().map(|libraries| libraries.chains());
                let own = own.unwrap_or_default();
                own.chunk_by(|one, next| one.library == next.library).fold(menu, |menu, chains| {
                    let of = |chain: &LibraryChain| (chain.name().to_owned(), chain.chain.clone().into());
                    ready(menu, chains[0].library.clone(), chains.iter().map(of), &this, view)
                })
            });
        let why = full.then(|| {
            let why = t!("effects.full", max = MAX_EFFECTS);
            let name = SharedString::from(why.clone());
            hint(why).id("effects-full").role(Role::Label).aria_label(name).test_support()
        });
        let row = div().flex().flex_wrap().items_center().gap(space(2.0)).child(button);
        row.children(self.take_button(cx)).children(why).into_any_element()
    }

    /// "Copy from target" of an effect cue; of several targets a menu asks which one.
    fn take_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sources = self.state()?.sources.clone();
        let this = cx.entity().downgrade();
        let take = |this: &mut ChainView, chain: &Chain, cx: &mut Context<ChainView>| {
            if let Some(state) = this.state().filter(|_| !this.locked()) {
                (state.take.clone())(chain.clone(), cx);
                cx.notify();
            }
        };
        let button = outline("effect-take", !self.locked() && !sources.is_empty())
            .small_with(Icon::Copy, 14.0, t!("effect_state.take"))
            .with_tip(Tip::new(t!("effect_state.take_tip")));
        if let [(_, chain)] = &sources[..] {
            let chain = chain.clone();
            let click = cx.listener(move |this, _, window, cx| {
                commit_typing(window, cx);
                take(this, &chain, cx);
            });
            return Some(button.on_click(click).into_any_element());
        }
        let menu = button.menu(Anchor::TopLeft, move |menu, _, _| {
            let menu = menu.accessibility_label(t!("effect_state.take")).heading(t!("effects.unify_from"));
            sources.iter().fold(menu, |menu, (name, chain)| {
                let (told, chain) = (chain_text(chain), chain.clone());
                let act = move |this: &mut ChainView, cx: &mut Context<ChainView>| take(this, &chain, cx);
                menu.item(entry(name.clone(), &this, act).hint(told))
            })
        });
        Some(menu.into_any_element())
    }

    /// Copying, pasting, storing and removing the whole chain.
    pub(super) fn chain_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        ghost("effects-menu", true)
            .with_small_icon(Icon::DotsThreeVertical, t!("effects.chain_menu"))
            .with_tip(Tip::new(t!("effects.chain_menu")))
            .menu(Anchor::TopRight, move |menu, _, cx| {
                let Some(view) = this.upgrade() else { return menu };
                let view = view.read(cx);
                let locked = view.locked();
                let edited = view.edited.as_ref();
                let one = edited.is_some_and(|edited| edited.chains.len() == 1) && !view.chain().is_empty();
                let some = edited.is_some_and(|edited| edited.chains.iter().any(|chain| !chain.is_empty()));
                let copied = view.store.read(cx).copied_effects.clone();
                let told = copied.as_ref().map(|chain| chain_text(chain)).unwrap_or_default();
                let copy = entry(t!("effects.copy"), &this, |this, cx| {
                    let chain = this.edited.as_ref().and_then(|edited| edited.chains.first()).cloned();
                    this.store.update(cx, |store, _| store.copied_effects = chain);
                });
                let can_paste = copied.is_some() && !locked;
                let paste = entry(t!("effects.paste"), &this, move |this, cx| {
                    if let Some(copied) = &copied {
                        this.replace(copied.copy(), cx);
                    }
                });
                let can_store = view.store.read(cx).libraries().is_some_and(|own| own.dir().is_some());
                let store = entry(t!("effects.store"), &this, |this, cx| {
                    let edited = this.edited.as_ref();
                    let saving = edited.and_then(|edited| {
                        Some(SavingChain {
                            chain: edited.chains.first()?.clone(),
                            of: chain_owner(&edited.owner)?,
                        })
                    });
                    this.store.update(cx, |store, cx| {
                        store.saving_chain = saving;
                        store.open_dialog(DialogKind::SaveChain, cx);
                    });
                });
                let clear =
                    entry(t!("effects.remove_all"), &this, |this, cx| this.replace(Chain::default(), cx));
                menu.accessibility_label(t!("effects.chain_menu"))
                    .item(copy.icon(Icon::Copy).disabled(!one))
                    .item(paste.icon(Icon::Clipboard).hint(told).disabled(!can_paste))
                    .separator()
                    .item(store.icon(Icon::Books).disabled(!one || !can_store))
                    .separator()
                    .item(clear.icon(Icon::Trash).destructive().disabled(!some || locked))
            })
    }

    /// Several cues whose chains are not alike: they can all be given one of them.
    pub(super) fn unlike(&self, edited: &Chains, cx: &mut Context<Self>) -> AnyElement {
        let mut offered: Vec<(String, Chain)> = Vec::new();
        if let Owner::Cues(names) = &edited.owner {
            for (name, chain) in names.iter().zip(&edited.chains) {
                offered.push((name.clone(), chain.clone()));
            }
        }
        let this = cx.entity().downgrade();
        let button = outline("effects-unify", !self.locked()).small(t!("effects.unify")).menu(
            Anchor::TopLeft,
            move |menu, _, _| {
                let menu = menu.accessibility_label(t!("effects.unify")).heading(t!("effects.unify_from"));
                offered.iter().fold(menu, |menu, (name, chain)| {
                    let chain = chain.clone();
                    let told = chain_text(&chain);
                    let give = move |this: &mut ChainView, cx: &mut Context<ChainView>| {
                        this.replace(chain.copy(), cx);
                    };
                    menu.item(entry(t!("effects.unify_cue", cue = name), &this, give).hint(told))
                })
            },
        );
        let why = t!("effects.unlike");
        let name = SharedString::from(why.clone());
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(space(2.0))
            .child(hint(why).id("effects-unlike").role(Role::Label).aria_label(name).test_support())
            .child(button)
            .into_any_element()
    }
}
