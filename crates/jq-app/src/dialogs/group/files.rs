//! Audio files dragged from the file manager over the group dialog's list: where they go, and the row standing for
//! them.

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Role, TestSupportExt, Window, div, px, rgb};

use super::{GroupDialog, INDENT, PADDING, cues_of, rails};
use crate::commands::{self, Place};
use crate::i18n::t;
use crate::panels::cues::chains::CARET;
use crate::panels::cues::drag::{self, FileDrag, FilesLook};
use crate::panels::cues::rows::drag_count;
use crate::theme::{StyleExt, alpha, color, radius, space, text};
use crate::widgets::hint;

impl GroupDialog {
    /// Where files over the list go: their index among the rows, found as the cue list finds it
    /// (`drag::slot_at`, the row standing for them as high as a cue's), from where the rows were drawn with that row
    /// among them, so it stays put while the pointer is over it.
    pub(super) fn files_index(&self) -> Option<usize> {
        if let Some((index, _, _)) = &self.dropped {
            return Some(*index);
        }
        let at = self.files.over()?;
        let rows = self.row_bounds.borrow();
        let Some(first) = rows.first() else {
            return Some(0);
        };
        let height = first.size.height;
        let top = if self.files_at == Some(0) { first.top() - height } else { first.top() };
        let heights = rows.iter().map(|row| f32::from(row.size.height));
        Some(drag::slot_at(heights, f32::from(height), f32::from(at.y - top)))
    }

    /// Where files put at row `slot` go: before the cue of that row, in its list; below the last row at the end of the
    /// group.
    pub(super) fn files_place(&self, slot: usize, cx: &App) -> Place {
        let rows = self.rows(cx);
        let at = rows.get(slot).and_then(|row| {
            let list = cues_of(self.store.read(cx), row.parent)?;
            Some(Place::in_group(row.parent, list.iter().position(|cue| cue.id == row.cue.id)?))
        });
        at.unwrap_or_else(|| Place::in_group(self.group, self.cues(cx).len()))
    }

    /// Files let go over the list become sound cues there, the first one picked; the row standing for them stays until
    /// they are shown (in the same update), or goes when nothing is added.
    pub(super) fn files_dropped(&mut self, files: FileDrag, _: &mut Window, cx: &mut Context<Self>) {
        self.files.drag = Some(files);
        let target = self.files_index();
        let files = self.files.drag.take();
        let (Some(index), Some(files)) = (target.filter(|_| !self.locked(cx)), files) else {
            return;
        };
        let place = self.files_place(index, cx);
        self.drops += 1;
        let drop = self.drops;
        self.dropped = Some((index, files.look(), drop));
        let this = cx.entity().downgrade();
        let shown = {
            let this = this.clone();
            move |cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.files_landed(drop, cx));
            }
        };
        let group = self.group;
        let added = commands::add_dropped_audio(&self.store, files.paths, place, shown, cx);
        cx.spawn(async move |_, cx| {
            let added = added.await;
            let _ = this.update(cx, |this, cx| {
                this.files_landed(drop, cx);
                if let Some(id) = added.filter(|_| this.group == group) {
                    this.select(Some(id), cx);
                }
            });
        })
        .detach();
    }

    /// The cues of drop `drop` are shown, or nothing was added: its row goes.
    pub(super) fn files_landed(&mut self, drop: u64, cx: &mut Context<Self>) {
        if self.dropped.as_ref().is_some_and(|(_, _, each)| *each == drop) {
            self.dropped = None;
            self.files_at = None;
            cx.notify();
        }
    }
}

/// The row standing for audio files dragged over the list, where they would go (as in the cue list, `rows::files_row`):
/// tinted with `primary` at 10 %, with the sound cue a file becomes at 30 %, or only the count of several; indented as
/// the row it goes before.
pub(super) fn files_row(look: &FilesLook, depth: usize, first: bool, last: bool) -> impl IntoElement + use<> {
    let corner = radius::LG - px(1.0);
    let content = if look.count.is_some() { 0.0 } else { 0.3 };
    div()
        .id("files-row")
        .role(Role::ListBoxOption)
        .aria_label(look.label())
        .relative()
        .when(!last, |this| this.border_b_1().border_color(rgb(color::ROW_LINE)))
        .when(first, |this| this.rounded_t(corner))
        .when(last, |this| this.rounded_b(corner))
        .bg(alpha(color::PRIMARY, 0.1))
        .pl(px(PADDING + depth as f32 * INDENT))
        .pr(space(3.0))
        .py(space(2.0))
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(space(2.0))
                .text(text::arbitrary(13.0))
                .opacity(content)
                .child(div().flex_none().size(px(CARET)))
                .child(div().min_w_0().flex_grow(1.0).truncate().child(look.title.clone()))
                .child(hint(t!("type.sound"))),
        )
        .children(rails(depth))
        .children(look.count.as_deref().map(drag_count))
        .test_support()
}
