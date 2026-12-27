//! The rows of the cue list: a cue, a scene marker, the end row and the header of column titles. What a row shows is
//! worked out first ([`super::look`]); the lines beside them are [`super::chains`].
//!
//! A group's row has a caret before its title that shows its cues under it (an open group) or hides them. The cues of an
//! open group are indented by a step per group around them, their titles under the group's, and tinted with the
//! group's row; a rail runs down from the group's caret past its cues and turns at the bottom of its last one, so where
//! the group ends is plain.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::kbd::Kbd;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, FontWeight, Hsla, MouseButton, MouseDownEvent,
    Pixels, Point, Role, Stateful, TestSupportExt, Window, div, px, relative, rgb,
};
use jq_show::CueId;

use super::chains::{
    CARET, INDENT, MIDDLE, PORTAL, chain_colour, chains, full_arrow, incoming, line, portal_ring, rails,
};
use super::drag::FilesLook;
use super::entries::group_caret;
use super::grid::{CUE_ROW, Col, SCENE_ROW, cell, grid, span};
use super::look::{Arrow, Background, Badge, CueLook, Nesting, SceneLook};
use super::status::Held;
use crate::assets::Icon;
use crate::i18n::t;
use crate::model::Progress;
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, font, radius, shadow, space, text};
use crate::widgets::{Part, Tip, TipExt, fill_bar, icon, numbers, tracked};

/// A press on a row's handle: the row's cue and where the pointer is (window).
pub type Grab = Rc<dyn Fn(CueId, Point<Pixels>, &mut Window, &mut App)>;

/// What the list gives every row: the store its clicks go to, the handle's press, and whether the click that ends
/// a drag is left alone (set when a drag starts, cleared by the next press on the list), and the cue right-clicked,
/// which the context menu is for (`None` after a press beside the rows).
#[derive(Clone)]
pub struct Hooks {
    pub store: Entity<Store>,
    pub grab: Grab,
    pub suppress_click: Rc<Cell<bool>>,
    pub menu_cue: Rc<Cell<Option<CueId>>>,
}

/// How a row is drawn while rows are dragged.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Normal,
    /// The gap in the list where the dragged cues would go: tinted, its content faded to 30 %; for several cues only
    /// their count.
    Gap(Option<String>),
    /// The copy following the pointer: on `panel_2`, rounded, ringed and shadowed; for several cues
    /// a stack of cards showing only their count.
    Float(Option<String>),
}

impl Phase {
    /// How visible the row's content is.
    pub fn content(&self) -> f32 {
        match self {
            Phase::Normal | Phase::Float(None) => 1.0,
            Phase::Gap(None) => 0.3,
            Phase::Gap(Some(_)) | Phase::Float(Some(_)) => 0.0,
        }
    }

    fn label(&self) -> Option<&String> {
        match self {
            Phase::Gap(label) | Phase::Float(label) => label.as_ref(),
            Phase::Normal => None,
        }
    }
}

/// Fades a row's content (cells, chain arrows) for its [`Phase`].
fn faded<E: Styled>(element: E, content: f32) -> E {
    if content < 1.0 { element.opacity(content) } else { element }
}

/// The count of a group being dragged, over its gap or floating copy: semibold 13 px in `primary`.
pub fn drag_count(label: &str) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color::PRIMARY))
        .child(label.to_owned())
}

/// The floating copy's frame: `radius::MD`, a large shadow and a 1 px ring in `primary` at 60 %; for several cues two
/// cards stacked behind it, each 5 px further right and down, `panel_2` edged in `primary` (shadows without blur). GPUI
/// paints the shadows in order, the last on top, so the nearest card goes in last.
fn float_frame<E: Styled>(element: E, group: bool) -> E {
    let mut shadows = shadow::xxl();
    if group {
        let card = |offset: f32, spread: f32, colour: Hsla| shadow::css(offset, offset, 0.0, spread, colour);
        shadows.extend([
            card(10.0, 0.0, rgb(color::PRIMARY).into()),
            card(10.0, -1.0, rgb(color::PANEL_2).into()),
            card(5.0, 0.0, rgb(color::PRIMARY).into()),
            card(5.0, -1.0, rgb(color::PANEL_2).into()),
        ]);
    }
    shadows.push(shadow::css(0.0, 0.0, 0.0, 1.0, alpha(color::PRIMARY, 0.6)));
    element.rounded(radius::MD).overflow_hidden().shadow(shadows)
}

/// A click on a row: Ctrl adds or removes the cue, Shift selects the range; a double click moves the playhead there (a
/// cue) or selects the scene with its cues (a marker).
fn on_click(
    store: &Entity<Store>,
    id: CueId,
    scene: bool,
    suppress: Rc<Cell<bool>>,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
    let store = store.clone();
    move |e, _, cx| {
        cx.stop_propagation();
        // The release that ended a drag is no click.
        if suppress.replace(false) {
            return;
        }
        let modifiers = e.modifiers();
        store.update(cx, |store, cx| {
            if modifiers.control || modifiers.platform {
                store.toggle_selected(id, cx);
            } else if modifiers.shift {
                store.extend_selection(id, cx);
            } else {
                store.select(Some(id), cx);
            }
            if e.click_count() == 2 {
                if !scene {
                    store.act(jq_core::Action::SetPlayhead(id));
                } else {
                    store.select_scene(id, cx);
                }
            }
        });
    }
}

/// A right click on a cue is for its context menu. In edit mode one outside the selection is selected first, so the
/// menu acts on the cue under the pointer. In show mode the menu is told the cue and the selection stays: selecting
/// could move the playhead. Not stopped: the list opens the menu after.
fn aim_menu(
    hooks: &Hooks,
    id: CueId,
    editing: bool,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + use<> {
    let (store, menu_cue) = (hooks.store.clone(), hooks.menu_cue.clone());
    move |_, _, cx| {
        // The scene marker stuck over the top hears the press first; the row beneath it leaves the press to it.
        if menu_cue.get().is_some() {
            return;
        }
        menu_cue.set(Some(id));
        if !editing {
            return;
        }
        store.update(cx, |store, cx| {
            if !store.selected().contains(&id) {
                store.select(Some(id), cx);
            }
        });
    }
}

/// A cue row's box: fixed height, room for the bottom line ([`row_lines`]), the default cursor.
fn row_box(id: ElementId, height: f32) -> Stateful<Div> {
    grid(div()).id(id).relative().w_full().h(px(height)).flex_none().pt(space(1.5)).pb(space(1.5) + px(1.0))
}

/// A row's lines: the bottom one (`ROW_LINE`) and, for a scene marker, the top one (`line_strong`). Not borders: GPUI
/// paints those after the children, over the chain lines that run across them; these go in after the row's backgrounds
/// and before its content.
fn row_lines(top: bool) -> impl Iterator<Item = Div> {
    let at = |this: Div, colour: u32| this.absolute().left_0().right_0().h(px(1.0)).bg(rgb(colour));
    top.then(|| at(div().top_0(), color::LINE_STRONG))
        .into_iter()
        .chain(std::iter::once(at(div().bottom_0(), color::ROW_LINE)))
}

/// The cue colour as a stripe on the left, under everything else.
fn stripe(colour: Option<u32>) -> Option<Div> {
    colour.map(|colour| div().absolute().top_0().bottom_0().left_0().w(px(8.0)).bg(rgb(colour)))
}

/// The playhead row's frame (1 px in `primary`), inside the bottom line.
fn head_frame() -> Div {
    div().absolute().top_0().bottom(px(1.0)).left_0().right_0().border_1().border_color(rgb(color::PRIMARY))
}

/// The frame of the row the find field shows (2 px in `fade`), inside the bottom line.
fn found_frame() -> Div {
    div().absolute().top_0().bottom(px(1.0)).left_0().right_0().border_2().border_color(rgb(color::FADE))
}

const GROUP_TINT: f32 = 0.05;

/// A key cap ([`Kbd`]) without vertical padding, its text `fg_2`.
fn kbd(keys: String) -> Kbd {
    crate::widgets::kbd(keys).py(px(0.0)).text_color(rgb(color::FG_2))
}

fn badge(i: usize, badge: &Badge) -> AnyElement {
    let id = ("badge", i);
    match badge {
        Badge::Icon(glyph, tip) => div()
            .id(id)
            .flex()
            .flex_none()
            .text_color(rgb(color::FG_2))
            .child(icon(*glyph, px(14.0)))
            .with_tip(Tip::new(tip.clone()))
            .into_any_element(),
        Badge::Effects(mark) => div()
            .id(id)
            .flex_none()
            .text(text::XS)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if mark.on { color::FG_2 } else { color::DIM }))
            .when(!mark.on, |this| this.line_through())
            .child(t!("mixer.fx"))
            .with_tip(Tip::new(mark.tip.clone()))
            .into_any_element(),
        Badge::Warning(tip) => div()
            .id(id)
            .flex()
            .flex_none()
            .text_color(rgb(color::STOP_SOFT))
            .child(icon(Icon::Warning, px(14.0)))
            .with_tip(Tip::new(tip.clone()))
            .into_any_element(),
        Badge::Flag(note) => {
            let label = t!("cuerow.flagged");
            let tip = if note.is_empty() { label } else { format!("{label}: {note}") };
            div()
                .id(id)
                .flex()
                .flex_none()
                .text_color(rgb(color::FADE))
                .child(icon(Icon::FlagFill, px(14.0)))
                .with_tip(Tip::new(tip))
                .into_any_element()
        }
        Badge::Repeat(passes) => div()
            .id(id)
            .flex_none()
            .text(text::XS)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(color::PRIMARY))
            .child(passes.clone())
            .with_tip(Tip::new(t!("cuerow.repeat_tip")))
            .into_any_element(),
        Badge::Hotkey(keys) => div()
            .id(id)
            .flex()
            .flex_none()
            .child(kbd(keys.clone()))
            .with_tip(Tip::new(t!("cuerow.hotkey")))
            .into_any_element(),
    }
}

/// The drag handle (edit mode): a press may become a drag of the row ([`super::drag`]); without one it is a click
/// on the row. Its tooltip is gone while the row is dragged (the gap and the copy have none).
fn handle(editing: bool, id: CueId, phase: &Phase, hooks: &Hooks) -> Stateful<Div> {
    let grab = hooks.grab.clone();
    let tip = *phase == Phase::Normal;
    cell(Col::Handle).when(editing, |this| {
        let handle = div()
            .id("handle")
            .flex()
            .text_color(rgb(color::DIM))
            .cursor_grab()
            .touch_drag()
            .hover(|style| style.text_color(rgb(color::FG_2)))
            .child(icon(Icon::DotsSixVertical, px(16.8)))
            .on_mouse_down(MouseButton::Left, move |e, window, cx| grab(id, e.position, window, cx));
        this.child(if tip { handle.with_tip(Tip::new(t!("cuerow.drag"))) } else { handle })
    })
}

/// The progress bar (`bar`): the fill and the vamp regions over it.
fn bar(progress: Progress, fill: Hsla, spans: &[(f32, f32)]) -> Div {
    fill_bar(
        px(6.0),
        radius::FULL,
        std::iter::once(Part::fill(progress, fill)).chain(spans.iter().copied().map(Part::vamp)),
    )
    .w_full()
}

fn status_cell(look: &CueLook) -> Stateful<Div> {
    let status = &look.status;
    let fill = if status.copying {
        alpha(color::MUTED_FOREGROUND, 0.5)
    } else if status.paused {
        rgb(color::PAUSE).into()
    } else if status.silent {
        alpha(color::VAMP_SOFT, 0.5)
    } else if status.vamp {
        rgb(color::VAMP).into()
    } else if status.warn {
        rgb(color::FADE).into()
    } else {
        rgb(color::PROGRESS).into()
    };
    let info_colour = if status.paused {
        color::PAUSE_SOFT
    } else if status.dry && !status.fading_out {
        color::STOP_SOFT
    } else if status.fading_out {
        color::FADE
    } else if status.vamp {
        color::VAMP_SOFT
    } else {
        match status.held {
            Some(Held::Back) => color::MUTED_FOREGROUND,
            Some(Held::Unsent) => color::FADE_SOFT,
            None => color::PRIMARY,
        }
    };
    let text_colour = if status.bad || status.dry {
        color::STOP_SOFT
    } else if status.warn {
        color::FADE
    } else {
        color::FG_2
    };
    cell(Col::Status)
        .flex()
        .flex_col()
        .gap(space(1.0))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(space(2.0))
                .text(text::XS)
                .text_color(rgb(color::FG_2))
                .child(
                    div()
                        .id("status")
                        .min_w_0()
                        .mono()
                        .line_clamp(2)
                        .text_ellipsis()
                        .text_color(rgb(text_colour))
                        .when(status.warn, |this| this.font_weight(FontWeight::SEMIBOLD))
                        .child(status.text.clone()),
                )
                .when_some(status.info.clone(), |this, info| {
                    // On two lines where it is long (the levels of a fade), so the target beside it can still be read.
                    this.child(
                        div()
                            .flex_none()
                            .max_w(relative(0.7))
                            .line_clamp(2)
                            .text_ellipsis()
                            .text_right()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(info_colour))
                            .child(numbers(info)),
                    )
                }),
        )
        .when_some(status.progress, |this, progress| this.child(bar(progress, fill, &look.spans)))
}

/// A cue's row.
pub fn cue_row(
    id: ElementId,
    look: &CueLook,
    editing: bool,
    phase: &Phase,
    hooks: &Hooks,
) -> impl IntoElement + use<> {
    let store = &hooks.store;
    let background: Option<Hsla> = match (phase, look.background) {
        // The gap tinted with `primary` at 10 %, the floating copy on `panel_2`, over the row's own.
        (Phase::Gap(_), _) => Some(alpha(color::PRIMARY, 0.1)),
        (Phase::Float(_), _) => Some(rgb(color::PANEL_2).into()),
        (_, Background::Head) => Some(rgb(color::ROW_NEXT).into()),
        (_, Background::Vamp) => Some(rgb(color::ROW_VAMP).into()),
        (_, Background::Running) => Some(rgb(color::ROW_RUNNING).into()),
        (_, Background::Selected) => Some(rgb(color::SELECTED).into()),
        (_, Background::None) if look.nesting.tinted() => Some(alpha(color::PRIMARY, GROUP_TINT)),
        (_, Background::None) => None,
    };
    let content = phase.content();
    let nested = if matches!(phase, Phase::Float(_)) { Vec::new() } else { rails(&look.nesting) };
    let title = div()
        .flex()
        .h(px(20.0))
        .min_w_0()
        .items_center()
        .gap(space(2.0))
        .child(
            div()
                .truncate()
                .min_w_0()
                .font_weight(FontWeight::MEDIUM)
                .when(look.done, |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
                .when(look.disarmed, |this| this.text_color(rgb(color::DIM)).line_through())
                .child(look.title.clone()),
        )
        .children(look.badges.iter().enumerate().map(|(i, each)| badge(i, each)));
    let row = row_box(id, CUE_ROW)
        .role(Role::Row)
        .aria_label(format!("{} {}", look.number, look.title).trim().to_owned())
        .aria_selected(look.selected)
        .when_some(background, |this, background| this.bg(background))
        .children(stripe(look.color))
        .children(row_lines(false))
        .children(nested)
        .when(look.head, |this| this.child(head_frame()))
        .when(look.found, |this| this.child(found_frame()))
        .child(faded(cell(Col::Chain), content))
        .child(faded(
            cell(Col::Mark).flex().text_color(rgb(color::PRIMARY)).map(|this| {
                match (look.head, look.queued) {
                    (true, _) => this.child(icon(Icon::PlayFill, px(15.6))),
                    // Fainter than the playhead's mark.
                    (false, true) => this.child(icon(Icon::ClockCountdown, px(15.6)).opacity(0.7)),
                    (false, false) => this,
                }
            }),
            content,
        ))
        .child(faded(
            cell(Col::Number)
                .mono()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .when(look.done || look.disarmed, |this| this.text_color(rgb(color::DIM)))
                .child(look.number.clone()),
            content,
        ))
        .child(faded(
            cell(Col::Title)
                .flex()
                .items_center()
                .gap(px(INDENT - CARET))
                .pl(px(look.nesting.depth as f32 * INDENT))
                .when_some(look.nesting.group.filter(|_| !matches!(phase, Phase::Float(_))), |this, open| {
                    this.child({
                        let (store, id) = (store.clone(), look.id);
                        group_caret("group-caret", open, move |_, _, cx| {
                            store.update(cx, |store, cx| store.set_open(id, !open, cx))
                        })
                    })
                })
                .child(div().flex().flex_col().flex_1().min_w_0().child(title).when_some(
                    look.notes.clone(),
                    |this, notes| {
                        this.child(
                            div()
                                .truncate()
                                .text(text::XS)
                                .text_color(rgb(color::MUTED_FOREGROUND))
                                .child(notes),
                        )
                    },
                )),
            content,
        ))
        .child(faded(
            cell(Col::Script)
                .truncate()
                .text_size(px(13.0))
                .text_color(rgb(color::FG_2))
                .child(look.script_ref.clone()),
            content,
        ))
        .child(faded(
            cell(Col::Type)
                .text(text::XS)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(look.type_color))
                .child(look.type_label.clone()),
            content,
        ))
        .child(faded(status_cell(look), content))
        .child(faded(handle(editing, look.id, phase, hooks), content))
        // The floating copy's are drawn over its frame, which would cut them off (`floating_chains`).
        .when(!matches!(phase, Phase::Float(_)), |this| {
            this.child(faded(div().absolute().inset_0().children(chains(look)), content)).child(faded(
                div().absolute().inset_0().top(px(look.incoming_shift)).children(incoming(look)),
                look.incoming_content,
            ))
        })
        .children(phase.label().map(|label| drag_count(label)));
    let row = match phase {
        Phase::Float(label) => float_frame(row, label.is_some()),
        Phase::Gap(_) | Phase::Normal => row
            .on_click(on_click(store, look.id, false, hooks.suppress_click.clone()))
            .on_mouse_down(MouseButton::Right, aim_menu(hooks, look.id, editing)),
    };
    row.test_support()
}

/// The row standing for audio files dragged over the list where they would go: the gap's look (`primary` at 10 %, the
/// content at 30 %) with the sound cue a file becomes, or only the count of several (the number the cue gets in `look`,
/// filled in by the list); the chain arrow of the row above into it (`incoming`, drawn that much lower: it slides with
/// the row it starts from).
pub fn files_row(
    look: &FilesLook,
    incoming: Option<(Arrow, f32)>,
    nesting: Nesting,
) -> impl IntoElement + use<> {
    let content = if look.count.is_some() { 0.0 } else { 0.3 };
    let arrow = incoming.map(|(arrow, shift)| {
        div().absolute().inset_0().top(px(shift)).children(full_arrow(
            &arrow,
            MIDDLE - CUE_ROW,
            "chain-label",
        ))
    });
    row_box("files-row".into(), CUE_ROW)
        .role(Role::Row)
        .aria_label(look.label())
        .bg(alpha(color::PRIMARY, 0.1))
        .children(row_lines(false))
        .children(rails(&nesting))
        .child(cell(Col::Chain))
        .child(cell(Col::Mark))
        .child(faded(
            cell(Col::Number)
                .mono()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .children(look.number.clone()),
            content,
        ))
        .child(faded(
            cell(Col::Title)
                .flex()
                .items_center()
                .h(px(20.0))
                .pl(px(nesting.depth as f32 * INDENT))
                .child(div().truncate().min_w_0().font_weight(FontWeight::MEDIUM).child(look.title.clone())),
            content,
        ))
        .child(cell(Col::Script))
        .child(faded(
            cell(Col::Type)
                .text(text::XS)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color::PRIMARY))
                .child(t!("type.sound")),
            content,
        ))
        .child(cell(Col::Status))
        .child(cell(Col::Handle))
        .children(arrow)
        .children(look.count.as_deref().map(drag_count))
        .test_support()
}

/// A scene marker's tint: 22 % of `colour` over `base`, mixed in OKLab.
pub fn tint(colour: u32, base: u32) -> u32 {
    fn linear(channel: f32) -> f32 {
        if channel <= 0.04045 { channel / 12.92 } else { ((channel + 0.055) / 1.055).powf(2.4) }
    }
    fn gamma(channel: f32) -> f32 {
        let channel = channel.clamp(0.0, 1.0);
        if channel <= 0.003_130_8 { channel * 12.92 } else { 1.055 * channel.powf(1.0 / 2.4) - 0.055 }
    }
    fn oklab(rgb: u32) -> [f32; 3] {
        let channel = |shift: u32| linear(((rgb >> shift) & 0xff) as f32 / 255.0);
        let (r, g, b) = (channel(16), channel(8), channel(0));
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        [
            0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        ]
    }
    let (from, to) = (oklab(colour), oklab(base));
    let [lightness, a, b] = [0, 1, 2].map(|i| from[i] * 0.22 + to[i] * 0.78);
    let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
    let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
    let blue = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;
    let byte = |channel: f32| (gamma(channel) * 255.0).round() as u32;
    (byte(r) << 16) | (byte(g) << 8) | byte(blue)
}

/// Where a scene marker's chain line starts: it draws back from the top as the cue below slides under the stuck
/// marker, 0 where the marker is in its place.
pub const THROUGH_LINE: f32 = SCENE_ROW + 14.0;
/// How far below a cue row's top the arrowhead of a chain coming in through a marker ends.
pub const INCOMING_TIP: f32 = 17.0;

/// A scene marker's row; `id` tells the list's row from the copy stuck at the top, `cut` shortens its chain line.
pub fn scene_row(
    id: ElementId,
    look: &SceneLook,
    editing: bool,
    cut: f32,
    phase: &Phase,
    hooks: &Hooks,
    window: &Window,
) -> impl IntoElement + use<> {
    let store = &hooks.store;
    let content = phase.content();
    let base = if look.selected { color::SELECTED } else { color::PANEL_2 };
    let tinted = look.color.map_or(base, |colour| tint(colour, base));
    let title_font = gpui_kit::Font { weight: FontWeight::BOLD, ..gpui_kit::font(font::SANS) };
    // Tracked wide: 0.025 em.
    let title = tracked(&look.title, title_font, px(15.0), px(20.0), px(15.0 * 0.025), window);
    let row = row_box(id, SCENE_ROW)
        .role(Role::Row)
        .aria_label(look.title.clone())
        .aria_selected(look.selected)
        .pt(space(1.5) + px(1.0))
        .child(div().absolute().top_0().bottom_0().left(px(8.0)).right_0().bg(rgb(tinted)))
        .children(stripe(look.color))
        .children(row_lines(true))
        .when(look.found, |this| this.child(found_frame()))
        .child(faded(cell(Col::Chain), content))
        .child(faded(
            cell(Col::Mark)
                .flex()
                .text_color(rgb(if look.done { color::DIM } else { color::FG_2 }))
                .child(icon(Icon::FilmSlate, px(18.0))),
            content,
        ))
        .child(faded(
            span(Col::Number, Col::Status)
                .flex()
                .items_baseline()
                .gap(space(3.0))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .when(look.done, |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
                        .child(title),
                )
                .children(look.flag.as_ref().map(|flag| badge(0, flag)))
                .when_some(look.notes.clone(), |this, notes| {
                    this.child(
                        div()
                            .truncate()
                            .min_w_0()
                            .text(text::XS)
                            .text_color(rgb(color::MUTED_FOREGROUND))
                            .child(notes),
                    )
                }),
            content,
        ))
        .child(faded(handle(editing, look.id, phase, hooks), content))
        // From the row's top (or where the stuck copy draws it back to) to its bottom, over both lines. It is the chain
        // of the cue above, not the marker's: drawn whole across the gap of a marker dragged there too.
        .when_some(
            look.through.filter(|_| cut < SCENE_ROW && content > 0.0 && !matches!(phase, Phase::Float(_))),
            |this, waiting| {
                // Out of the portal on the top edge, where the chain of an open group above comes from.
                let portal = look.portal_in && cut == 0.0;
                let colour = chain_colour(waiting);
                let top = if portal { PORTAL / 2.0 } else { cut };
                this.child(
                    div()
                        .id("chain-through")
                        .test_support()
                        .absolute()
                        .inset_0()
                        .child(line(top, SCENE_ROW, colour))
                        .when(portal, |this| this.child(portal_ring(colour))),
                )
            },
        )
        .children(phase.label().map(|label| drag_count(label)));
    let row = match phase {
        Phase::Float(label) => float_frame(row, label.is_some()),
        Phase::Gap(_) | Phase::Normal => row
            .on_click(on_click(store, look.id, true, hooks.suppress_click.clone()))
            .on_mouse_down(MouseButton::Right, aim_menu(hooks, look.id, editing)),
    };
    row.test_support()
}

/// The end row: "End", with the playhead mark when the playhead is past the last cue.
pub fn end_row(at_end: bool) -> impl IntoElement {
    row_box("end".into(), CUE_ROW)
        .role(Role::Row)
        .aria_label(t!("cuelist.end"))
        .children(row_lines(false))
        .when(at_end, |this| this.bg(rgb(color::ROW_NEXT)).child(head_frame()))
        .child(cell(Col::Chain))
        .child(
            cell(Col::Mark)
                .flex()
                .text_color(rgb(color::PRIMARY))
                .when(at_end, |this| this.child(icon(Icon::StopFill, px(15.6)))),
        )
        .child(cell(Col::Number))
        .child(cell(Col::Title).truncate().font_weight(FontWeight::MEDIUM).child(t!("cuelist.end")))
        .test_support()
}

/// The header of column titles: semibold 11 px capitals, tracked wide, in `muted_foreground` on `panel`, `line` under
/// them.
pub fn header(window: &Window) -> impl IntoElement + use<> {
    let font = gpui_kit::Font { weight: FontWeight::SEMIBOLD, ..gpui_kit::font(font::SANS) };
    let title = |key: String| tracked(&key.to_uppercase(), font.clone(), px(11.0), px(16.0), px(0.8), window);
    let titled = |col: Col, key: String| cell(col).overflow_hidden().child(title(key));
    grid(div())
        .id("header")
        .role(Role::Row)
        .flex_none()
        .h(px(super::grid::HEADER))
        .border_b_1()
        .border_color(rgb(color::LINE))
        .bg(rgb(color::PANEL))
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(cell(Col::Chain))
        .child(cell(Col::Mark))
        .child(titled(Col::Number, t!("cuelist.col_number")))
        .child(titled(Col::Title, t!("cuelist.col_title")))
        .child(titled(Col::Script, t!("playhead.script_ref")))
        .child(titled(Col::Type, t!("cuelist.col_type")))
        .child(titled(Col::Status, t!("cuelist.col_status")))
        .child(cell(Col::Handle))
        .test_support()
}

/// The list's message when it has no cues: 13 px in `muted_foreground`, `space(4)` around it.
pub fn empty(editing: bool) -> Div {
    div().p(space(4.0)).text_size(px(13.0)).text_color(rgb(color::MUTED_FOREGROUND)).child(if editing {
        t!("cuelist.empty_edit")
    } else {
        t!("playhead.no_cues")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_tints_mix_like_css() {
        // CSS: `color-mix(in oklab, #ff0000 22%, #16191e)`.
        let mixed = tint(0xff0000, color::PANEL_2);
        let red = (mixed >> 16) & 0xff;
        assert!(red > 0x40 && red < 0x70, "{mixed:06x}");
        assert_eq!(tint(color::PANEL_2, color::PANEL_2), color::PANEL_2);
    }
}
