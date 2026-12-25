//! Stores a chain of effects in one of the operator's own libraries, from the menu of the "Effects" tab: its name, and
//! the library where there are several. A name the library has already stands for that chain, which is replaced.

use gpui_kit::component::Disableable;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, SharedString,
    Subscription, TestSupportExt, Window, div, px,
};
use jq_show::Effect;
use uuid::Uuid;

use crate::curve::presets::{into_own, own, target};
use crate::effects::chain::chain_text;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::space;
use crate::widgets::{
    Choice, DialogView, closing_header, dialog_box, dialog_footer, field, hint, primary, select, text_input,
};

/// The dialog's width.
const WIDTH: f32 = 420.0;

pub struct SaveChainDialog {
    store: Entity<Store>,
    effects: Vec<Effect>,
    name: Entity<InputState>,
    /// `None`: a new one.
    library: Option<Uuid>,
    close: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for SaveChainDialog {}

impl SaveChainDialog {
    pub fn new(
        store: Entity<Store>,
        effects: Vec<Effect>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let library = target(&own(&store, cx), &store, cx);
        let subscriptions = vec![
            cx.subscribe(&name, |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => this.save(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
        ];
        Self { store, effects, name, library, close: cx.focus_handle(), _subscriptions: subscriptions }
    }

    fn typed(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    /// Whether the library has a chain of the name typed.
    fn replaces(&self, cx: &App) -> bool {
        let name = self.typed(cx);
        let libraries = self.store.read(cx).libraries();
        let library = self.library.and_then(|library| libraries?.library(library));
        library.is_some_and(|library| {
            library.chains.iter().any(|chain| chain.name.variants().any(|variant| variant == name))
        })
    }

    /// Stores the chain and closes; a refusal is an error notice, and the dialog stays.
    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.typed(cx);
        if name.is_empty() {
            return;
        }
        let mut stored = false;
        self.store.update(cx, |store, cx| {
            store.change_libraries(
                |libraries| {
                    libraries.save_chain(into_own(libraries, self.library)?, &name, &self.effects)?;
                    stored = true;
                    Ok(())
                },
                cx,
            )
        });
        if stored {
            cx.emit(DismissEvent);
        }
    }
}

impl DialogView for SaveChainDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("effects.store_title").into()
    }

    fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Render for SaveChainDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let own = own(&self.store, cx);
        let input = text_input(&self.name, false).aria_label(t!("curve.preset_name"));
        // With one library, or none yet, there is nothing to choose.
        let library = (own.len() > 1).then(|| {
            let choices = own.iter().map(|(id, name)| Choice::new(Some(*id), name.clone())).collect();
            let this = cx.entity().downgrade();
            let choose = move |library, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.library = library;
                    cx.notify();
                });
            };
            let label = t!("curve.library");
            let chosen = select("chain-library", choices, &self.library, false, label.clone(), choose);
            field(label, chosen)
        });
        let content = div()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .p(space(4.0))
            .child(field(t!("curve.preset_name"), input))
            .children(library)
            .child(hint(chain_text(&self.effects)));
        let label = if self.replaces(cx) { t!("curve.replace") } else { t!("curve.store_button") };
        let footer = dialog_footer().child(
            primary("chain-store")
                .labelled(label)
                .disabled(self.typed(cx).is_empty())
                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
        );
        dialog_box("save-chain-dialog", px(WIDTH), window)
            .child(closing_header(t!("effects.store_title"), &self.close, cx))
            .child(content)
            .child(footer)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use jq_show::{EffectKind, EffectType};

    use super::*;

    /// Without a library of one's own the first chain makes one; the same name again says that it replaces.
    #[gpui_kit::test]
    fn a_chain_is_stored_and_replaced(cx: &mut TestAppContext) {
        let libraries = crate::testing::libraries(cx);
        let kept = libraries.clone();
        let (store, _rx) = crate::testing::store_with(None, |store| store.with_libraries(libraries), cx);
        for (kind, button) in
            [(EffectType::Reverb, t!("curve.store_button")), (EffectType::Eq, t!("curve.replace"))]
        {
            let (store, chain) = (store.clone(), vec![Effect::new(EffectKind::new(kind, false))]);
            let window = cx.add_window(|window, cx| SaveChainDialog::new(store, chain, window, cx));
            cx.update_window(window.into(), |root, window, cx| {
                let dialog = root.downcast::<SaveChainDialog>().unwrap();
                let name = dialog.read(cx).name.clone();
                name.update(cx, |name, cx| name.focus(window, cx));
                window.render_frame(cx);
                assert_eq!(window.find("chain-store").disabled(), Some(true), "no name yet");
                window.input("Hall", cx);
                window.render_frame(cx);
                assert!(!window.find_all_by_label(&button).is_empty(), "{button}");
                window.click("chain-store", cx);
            })
            .unwrap();
            cx.run_until_parked();
            let chains = kept.chains();
            assert_eq!((chains.len(), chains[0].name.as_str()), (1, "Hall"));
            assert_eq!(chains[0].library, t!("curve.new_library"));
            assert_eq!(chains[0].effects[0].kind.of(), kind);
        }
    }
}
