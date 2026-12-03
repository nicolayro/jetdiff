//! The diff of one file, Split or Unified. `DiffMode` owns the cursor, folding and the scroll target.
//! This is where the parts that need GPUI live: keys, mouse, animation toward the target and zoom.
//! The diff header sits above it.

mod comments;
mod diff_header;
mod file_controls;
mod split_share;

use std::rc::Rc;
use std::time::Instant;

use gpui::{
    ClipboardItem, Context, ElementInputHandler, Entity, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render,
    ScrollWheelEvent, Window, actions, canvas, div, prelude::*, px,
};
use jetdiff_app::help::DIFF_KEYMAP_BAR;
use jetdiff_app::{
    Notification, Overlay, OverlaySlot, RollbackRequest, cursor_location, rollback_request,
};
use jetdiff_core::side::Side;
use jetdiff_viewmodel::metrics::{FONT_SIZE, zoomed};
use jetdiff_viewmodel::{
    Command, DiffMode, FileDiff, FoldId, Horizontal, HunkMinimapMark, KeyParser, ModeState, Parsed,
    PointerTarget, ScrollAnimator, SplitRows, SplitShare, Viewport, hunk_minimap_marks,
};

pub use comments::CommentWritten;

use crate::NAV_ANIMATION_MS;
use crate::code_viewer::{self, CodeLayout, Painter, Shared};
use crate::confirm_dialog::confirm_dialog;
use crate::help::{HideHelp, KEYMAP_BAR_HEIGHT, KeyHelp, ToggleHelp, keymap_bar};
use crate::keystroke::to_key;
use crate::notification_slot_view::NotificationSlotView;
use crate::settings::Settings;
use crate::text::TextStyle;

actions!(jetdiff, [ZoomIn, ZoomOut, ResetZoom, ToggleDiffMode]);

const SIDES: [Side; 2] = [Side::Left, Side::Right];

/// The user wants to roll back a hunk. Sent to whoever can write the file.
pub struct Rollback(pub RollbackRequest);

/// F7 or Shift+F7 found no more hunks in the file. `again` when the key before was the same, with
/// the same result, so whoever has the files can go on to the next one.
pub struct PastLastHunk {
    pub forward: bool,
    pub again: bool,
}

/// New font size after zoom, so the rest of the window can follow.
pub struct Zoomed {
    pub font_size: f32,
}

pub struct FileDiffView {
    mode: DiffMode,
    font_size: f32,
    style: Option<TextStyle>,
    /// What is shown now. The target is `mode.scroll()`.
    scroll: ScrollAnimator,
    keys: KeyParser,
    initialized: bool,
    /// The hunk to land on when the file is shown for the first time.
    landing: Option<usize>,
    viewport_height: f32,
    hunk_minimap_marks: Rc<[Vec<HunkMinimapMark>; 2]>,
    /// The longest line in characters, computed once. Gives max horizontal scroll without shaping everything.
    max_cols: usize,
    /// Split or Unified for all files, until `v` switches.
    unified: bool,
    /// Folds closed for all files, until `f` switches.
    fold_unchanged: bool,
    /// Left's share of the width in Split, for all files until jetdiff is closed.
    split_share: SplitShare,
    /// Right is a file in Local changes, so hunks can be rolled back.
    can_rollback: bool,
    overlay: OverlaySlot,
    /// The direction of an F7 that found no more hunks, until another key.
    past_last_hunk: Option<bool>,
    draft: Option<comments::Draft>,
    /// For every file, so they show again when you come back to one.
    sent: Vec<comments::Sent>,
    /// Left and Right path for `y`. Empty when there is no file.
    paths: [String; 2],
    /// Owned by whoever makes the diff, and drawn above the keymap bar.
    notification_slot: Entity<NotificationSlotView>,
    /// A File pair has no repo view around it to draw the keymap bar.
    draws_keymap_bar: bool,
    shared: Rc<Shared>,
    focus: FocusHandle,
}

impl FileDiffView {
    /// One file, which draws the keymap bar itself.
    pub(crate) fn standalone(
        diff: FileDiff,
        paths: [String; 2],
        notification_slot: Entity<NotificationSlotView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::new(diff, paths, notification_slot, cx);
        view.draws_keymap_bar = true;
        view
    }

    pub(crate) fn new(
        diff: FileDiff,
        paths: [String; 2],
        notification_slot: Entity<NotificationSlotView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = cx.global::<Settings>();
        let (unified, fold_unchanged) = (settings.unified, settings.fold_unchanged);
        let view = Self {
            max_cols: diff.max_display_width(),
            mode: DiffMode::new(Rc::new(diff), unified, fold_unchanged, SplitRows::Synced),
            unified,
            fold_unchanged,
            split_share: SplitShare::default(),
            font_size: cx.global::<Settings>().font_size,
            style: None,
            scroll: ScrollAnimator::new(NAV_ANIMATION_MS),
            keys: KeyParser::default(),
            initialized: false,
            landing: None,
            viewport_height: 0.,
            hunk_minimap_marks: Rc::new([Vec::new(), Vec::new()]),
            can_rollback: false,
            overlay: OverlaySlot::default(),
            past_last_hunk: None,
            draft: None,
            sent: Vec::new(),
            paths,
            notification_slot,
            draws_keymap_bar: false,
            shared: Rc::new(Shared::new()),
            focus: cx.focus_handle(),
        };
        view.scale_notifications(cx);
        view
    }

    /// The cursor's line in Right, the file on disk in Branch and Local changes, 1-based.
    pub(crate) fn source_location(&self) -> Option<(String, usize)> {
        let cursor = self.mode.cursor_location();
        let line = match cursor.side {
            Side::Right => cursor.line,
            Side::Left => self.mode.diff().mapping().transfer(Side::Left, cursor.line),
        };
        let path = &self.paths[1];
        (!path.is_empty()).then(|| (path.clone(), line + 1))
    }

    pub fn set_can_rollback(&mut self, can_rollback: bool) {
        self.can_rollback = can_rollback;
    }

    /// With the same landing as `n`. A file not shown yet lands there when it is.
    pub fn land_on_hunk(&mut self, hunk: usize, cx: &mut Context<Self>) {
        if hunk >= self.mode.diff().hunks().len() {
            return;
        }
        let Some(viewport) = self.viewport().filter(|_| self.initialized) else {
            self.landing = Some(hunk);
            return;
        };
        self.scroll.stop(self.mode.scroll_mut());
        self.mode.land_on_hunk(hunk, viewport);
        self.scroll.animate(self.mode.scroll(), Instant::now());
        cx.notify();
    }

    pub fn land_on_last_hunk(&mut self, cx: &mut Context<Self>) {
        if let Some(last) = self.mode.diff().hunks().len().checked_sub(1) {
            self.land_on_hunk(last, cx);
        }
    }

    /// A new file in the same view. Zoom is kept; cursor and scroll start over.
    pub fn set_diff(&mut self, diff: FileDiff, paths: [String; 2], cx: &mut Context<Self>) {
        self.overlay.cancel_rollback();
        self.draft = None;
        self.paths = paths;
        self.max_cols = diff.max_display_width();
        self.mode = DiffMode::new(
            Rc::new(diff),
            self.unified,
            self.fold_unchanged,
            SplitRows::Synced,
        );
        self.scroll = ScrollAnimator::new(NAV_ANIMATION_MS);
        self.keys.reset();
        self.past_last_hunk = None;
        self.initialized = false;
        self.landing = None;
        self.shared.clear();
        self.update_hunk_minimap_marks();
        cx.notify();
    }

    /// The same file with new content, after a rollback or a save. Cursor and scroll are kept.
    pub fn update_diff(&mut self, diff: FileDiff, paths: [String; 2], cx: &mut Context<Self>) {
        let Some(vp) = self.viewport().filter(|_| self.initialized) else {
            self.set_diff(diff, paths, cx);
            return;
        };
        self.overlay.cancel_rollback();
        self.paths = paths;
        self.max_cols = diff.max_display_width();
        self.scroll.stop(self.mode.scroll_mut());
        self.mode
            .replace_diff(Rc::new(diff), self.unified, self.fold_unchanged, vp);
        self.shared.clear();
        self.jump_to_clamped_scroll();
        self.update_hunk_minimap_marks();
        cx.notify();
    }

    pub(crate) fn is_unified(&self) -> bool {
        self.unified
    }

    /// `v`: switches between Split and Unified for all files.
    pub(crate) fn toggle_diff_mode(
        &mut self,
        _: &ToggleDiffMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Added and deleted files are always shown Unified, so `v` does nothing there
        if !self.mode.diff().can_split() {
            return;
        }
        self.set_unified(!self.unified, cx);
        self.show_brief(if self.unified { "Unified" } else { "Split" }, cx);
    }

    /// Split or Unified for all files. The cursor stays on the same line and height.
    pub(crate) fn set_unified(&mut self, unified: bool, cx: &mut Context<Self>) {
        if unified == self.unified {
            return;
        }
        self.unified = unified;
        if !self.mode.diff().can_split() {
            return;
        }
        self.scroll.stop(self.mode.scroll_mut());
        match self.viewport().filter(|_| self.initialized) {
            Some(vp) => self.mode.toggle(self.fold_unchanged, vp),
            // Nothing is shown yet, so `step` lands on the first hunk
            None => {
                let diff = self.mode.diff().clone();
                self.mode =
                    DiffMode::new(diff, self.unified, self.fold_unchanged, SplitRows::Synced);
            }
        }
        self.update_hunk_minimap_marks();
        self.jump_to_clamped_scroll();
        cx.notify();
    }

    /// Shows the scroll target at once, with horizontal scroll kept within the text width. The width
    /// differs between Split and Unified and with the split share, and the content may have become shorter.
    fn jump_to_clamped_scroll(&mut self) {
        let max_x = self.max_scroll_x();
        let scroll = self.mode.scroll_mut();
        scroll.scroll_x_to(scroll.x, max_x);
        self.scroll.jump(self.mode.scroll());
    }

    fn viewport(&self) -> Option<Viewport> {
        let style = self.style.as_ref()?;
        Some(Viewport {
            height: self.viewport_height,
            line_height: style.line_height(),
        })
    }

    fn ensure_style(&mut self, window: &mut Window) {
        if self
            .style
            .as_ref()
            .is_some_and(|s| s.font_size == px(self.font_size))
        {
            return;
        }
        let style = TextStyle::new(self.font_size, window);
        self.shared.set_style(&style);
        self.style = Some(style);
        self.update_hunk_minimap_marks();
    }

    /// The hunk minimap follows visual lines, so it must be recomputed when the folds change. Unified
    /// computes its marks when the hunk minimap is drawn.
    fn update_hunk_minimap_marks(&mut self) {
        self.shared.clear_hunk_minimaps();
        let (Some(style), ModeState::Split(state)) = (&self.style, self.mode.state()) else {
            return;
        };
        let line_height = style.line_height();
        let (diff, folding) = (&state.diff, &state.folding);
        self.hunk_minimap_marks =
            Rc::new(SIDES.map(|side| hunk_minimap_marks(diff, folding, side, line_height)));
    }

    /// `None` before the text style is known.
    fn code_layout(&self) -> Option<CodeLayout<'_>> {
        Some(CodeLayout {
            style: self.style.as_ref()?,
            split_share: self.split_share,
        })
    }

    fn horizontal(&self) -> Horizontal {
        let (Some(bounds), Some(code_layout)) = (self.shared.bounds.get(), self.code_layout())
        else {
            return Horizontal::default();
        };
        Horizontal {
            text_width: code_viewer::text_width(&self.mode, code_layout, bounds),
            char_width: code_layout.style.char_width,
            max_x: self.max_scroll_x(),
        }
    }

    fn execute(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        let size = match cmd {
            Command::ZoomIn => Some(zoomed(self.font_size, 1.)),
            Command::ZoomOut => Some(zoomed(self.font_size, -1.)),
            Command::ResetZoom => Some(cx.global::<Settings>().font_size),
            Command::Rollback => {
                self.rollback(cx);
                return;
            }
            Command::CopyCursorLocation => {
                if let Some(cursor_location) =
                    cursor_location(self.mode.cursor_location(), &self.paths)
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(cursor_location.clone()));
                    self.show_brief(format!("Copied {cursor_location}"), cx);
                }
                return;
            }
            _ => None,
        };
        if let Some(size) = size {
            self.zoom(size, window);
            self.scale_notifications(cx);
            cx.emit(Zoomed {
                font_size: self.font_size,
            });
            cx.notify();
            return;
        }
        let Some(vp) = self.viewport() else {
            return;
        };
        let out = self.mode.execute(cmd, vp, self.horizontal());
        let diff_step = match cmd {
            Command::NextDiff => Some(true),
            Command::PreviousDiff => Some(false),
            _ => None,
        };
        let past = diff_step.filter(|_| !out.changed);
        let again = past.is_some() && past == self.past_last_hunk;
        self.past_last_hunk = past.filter(|_| !again);
        if let Some(forward) = past {
            cx.emit(PastLastHunk { forward, again });
        }
        if let (Command::ToggleFolds, true) = (cmd, out.changed) {
            let closed = self.mode.any_fold_closed();
            self.fold_unchanged = closed;
            self.show_brief(
                if closed {
                    "Folds closed"
                } else {
                    "Folds opened"
                },
                cx,
            );
        }
        if !out.changed {
            return;
        }
        if out.folding_changed {
            self.update_hunk_minimap_marks();
        }
        if out.animate {
            self.scroll.animate(self.mode.scroll(), Instant::now());
        } else {
            self.scroll.jump(self.mode.scroll());
        }
        cx.notify();
    }

    /// Checks that the hunk can be rolled back and opens the dialog. `on_key_down` sends
    /// `Rollback` on Enter.
    fn rollback(&mut self, cx: &mut Context<Self>) {
        match rollback_request(self.mode.diff(), self.mode.cursor_hunk(), self.can_rollback) {
            Ok(request) => {
                self.overlay.ask_rollback(request);
                cx.notify();
            }
            Err(text) => self.show_brief(text, cx),
        }
    }

    /// Comes as an action, so `?` also works when the tree has focus. Cancels the rollback, which
    /// otherwise doesn't see the key.
    pub(crate) fn toggle_help(&mut self, _: &ToggleHelp, _: &mut Window, cx: &mut Context<Self>) {
        self.overlay.toggle_help();
        cx.notify();
    }

    /// Esc passes through when help is not shown, so the rollback dialog gets it.
    pub(crate) fn hide_help(&mut self, _: &HideHelp, _: &mut Window, cx: &mut Context<Self>) {
        if !self.overlay.hide_help() {
            cx.propagate();
            return;
        }
        cx.notify();
    }

    fn scale_notifications(&self, cx: &mut Context<Self>) {
        let scale = self.font_size / FONT_SIZE;
        self.notification_slot
            .update(cx, |slot, cx| slot.set_scale(scale, cx));
    }

    fn show_brief(&self, text: impl Into<String>, cx: &mut Context<Self>) {
        let brief = Notification::info(text);
        self.notification_slot
            .update(cx, |slot, cx| slot.show_brief(brief, cx));
    }

    /// `EditorFontSizeAction`: new font size, and the cursor line is kept at the same place.
    fn zoom(&mut self, size: f32, window: &mut Window) {
        if size == self.font_size {
            return;
        }
        let Some((previous_line_height, previous_char_width)) = self
            .style
            .as_ref()
            .map(|style| (style.line_height(), style.char_width))
        else {
            self.font_size = size;
            return;
        };
        self.font_size = size;
        self.ensure_style(window);
        let Some(viewport) = self.viewport() else {
            return;
        };
        let char_width = self
            .style
            .as_ref()
            .map_or(previous_char_width, |style| style.char_width);
        self.mode.rescale(
            previous_line_height,
            viewport,
            char_width / previous_char_width,
        );
        self.jump_to_clamped_scroll();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // While the rollback waits for an answer, no keys go to the diff
        if let Some(request) = self.overlay.take_rollback() {
            let k = &ev.keystroke;
            if k.key == "enter" && !k.modifiers.modified() {
                cx.emit(Rollback(request));
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.draft.is_some() {
            if self.comment_key(&ev.keystroke, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if ev.keystroke.key == "c" && !ev.keystroke.modifiers.modified() {
            self.keys.reset();
            self.start_comment(cx);
            cx.stop_propagation();
            return;
        }
        match self.keys.feed(to_key(&ev.keystroke)) {
            Parsed::Command(cmd) => {
                self.execute(cmd, window, cx);
                cx.stop_propagation();
            }
            // macOS swallows ctrl keys that don't stop propagation (`handle_key_equivalent`)
            Parsed::Pending => cx.stop_propagation(),
            Parsed::Ignored => {}
        }
    }

    fn hit(&self, position: Point<Pixels>) -> Option<PointerTarget> {
        let (bounds, code_layout) = (self.shared.bounds.get()?, self.code_layout()?);
        let scroll_y = self.scroll.shown().y;
        code_viewer::hit(&self.mode, code_layout, bounds, scroll_y, position)
    }

    fn fold_at(&self, position: Point<Pixels>) -> Option<FoldId> {
        self.mode.fold_at(self.hit(position)?)
    }

    /// `FoldingModelSupport.MyMouseListener`: hover applies to the fold on both sides.
    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.fold_at(ev.position);
        if self.mode.set_hovered_fold(id) {
            cx.notify();
        }
    }

    fn max_scroll_x(&self) -> f32 {
        let (Some(bounds), Some(code_layout)) = (self.shared.bounds.get(), self.code_layout())
        else {
            return 0.;
        };
        let content = (self.max_cols + 1) as f32 * code_layout.style.char_width;
        content.max(self.shared.widest.get())
            - code_viewer::text_width(&self.mode, code_layout, bounds)
    }

    fn on_scroll(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(viewport) = self.viewport() else {
            return;
        };
        let delta = ev.delta.pixel_delta(px(viewport.line_height));
        let (delta_x, delta_y) = (f32::from(delta.x), f32::from(delta.y));
        self.scroll.stop(self.mode.scroll_mut());
        if delta_y != 0. {
            let (bounds, split_share, x) =
                (self.shared.bounds.get(), self.split_share, ev.position.x);
            code_viewer::wheel(&mut self.mode, bounds, split_share, x, -delta_y, viewport);
        }
        if delta_x != 0. {
            let max_x = self.max_scroll_x();
            let scroll = self.mode.scroll_mut();
            scroll.scroll_x_to(scroll.x - delta_x, max_x);
        }
        self.scroll.jump(self.mode.scroll());
        cx.notify();
    }

    /// A click gives focus and moves the cursor to the line. A click on a fold opens it on both sides
    /// (`DiffLineSeparatorRenderer.doAction`).
    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        // The comment stays where it was begun
        if self.draft.is_some() {
            return;
        }
        self.keys.reset();
        self.past_last_hunk = None;
        self.overlay.close();
        let Some(target) = self.hit(ev.position) else {
            return;
        };
        self.scroll.stop(self.mode.scroll_mut());
        self.mode.click(target);
        if self.mode.fold_at(target).is_some() {
            self.execute(Command::FoldOpen, window, cx);
        }
        self.scroll.jump(self.mode.scroll());
        if ev.click_count == 2 {
            self.start_comment(cx);
        }
        cx.notify();
    }

    pub(crate) fn zoom_in(&mut self, _: &ZoomIn, w: &mut Window, cx: &mut Context<Self>) {
        self.execute(Command::ZoomIn, w, cx);
    }

    pub(crate) fn zoom_out(&mut self, _: &ZoomOut, w: &mut Window, cx: &mut Context<Self>) {
        self.execute(Command::ZoomOut, w, cx);
    }

    pub(crate) fn reset_zoom(&mut self, _: &ResetZoom, w: &mut Window, cx: &mut Context<Self>) {
        self.execute(Command::ResetZoom, w, cx);
    }

    fn step(&mut self, window: &mut Window) {
        let Some(vp) = self.viewport() else {
            return;
        };
        if !self.initialized {
            self.initialized = true;
            // `InitialScrollPositionSupport` falls back to the first hunk
            self.mode.init(vp);
            if let Some(hunk) = self.landing.take() {
                self.mode.land_on_hunk(hunk, vp);
            }
            self.scroll.jump(self.mode.scroll());
        }
        self.scroll.step(Instant::now());
        if self.scroll.is_animating() {
            window.request_animation_frame();
        }
    }

    /// New viewport height: the target is computed for the new height, and the animation jumps there.
    fn resize(&mut self, height: f32) {
        if height == self.viewport_height {
            return;
        }
        self.viewport_height = height;
        let Some(vp) = self.viewport() else {
            return;
        };
        self.mode.resize(vp);
        self.scroll.jump(self.mode.scroll());
    }
}

impl EventEmitter<Zoomed> for FileDiffView {}
impl EventEmitter<PastLastHunk> for FileDiffView {}
impl EventEmitter<Rollback> for FileDiffView {}
impl EventEmitter<CommentWritten> for FileDiffView {}

impl Focusable for FileDiffView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FileDiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_style(window);
        // The height comes from the previous layout, and before the first one it is a guess
        let height = self.shared.bounds.get().map_or(
            f32::from(window.viewport_size().height) - KEYMAP_BAR_HEIGHT,
            |b| f32::from(b.size.height),
        );
        self.resize(height);
        self.step(window);

        let theme = cx.global::<Settings>().theme;
        let focused = self.focus.is_focused(window) && window.is_window_active();
        let painter = self.code_layout().map(|layout| {
            let shown = self.scroll.shown();
            let scale = window.scale_factor();
            Painter::new(
                &self.mode,
                &self.hunk_minimap_marks,
                layout,
                shown,
                focused,
                scale,
                theme,
            )
        });
        let hovered = self.mode.hovered_fold().is_some();
        let shared = self.shared.clone();
        let input = self
            .is_writing_comment()
            .then(|| (cx.entity(), self.focus.clone()));
        let code = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                if let Some(painter) = &painter {
                    painter.paint(bounds, &shared, window, cx);
                }
                if let Some((view, focus)) = &input {
                    let handler = ElementInputHandler::new(bounds, view.clone());
                    window.handle_input(focus, handler, cx);
                }
            },
        )
        .flex_1()
        .w_full()
        .into_any_element();
        let comment_box = self.comment_box(&theme, self.font_size / FONT_SIZE);
        let code = self
            .with_split_share_handle(code, cx)
            .relative()
            .children(comment_box);

        let scale = self.font_size / FONT_SIZE;
        let diff_header = self.diff_header(scale, cx);
        let keys = KeyHelp { theme, scale };
        let footer = self.draws_keymap_bar.then(|| {
            keymap_bar(
                &DIFF_KEYMAP_BAR,
                cx.global::<Settings>().version,
                self.notification_slot.clone(),
                &theme.palette,
                scale,
            )
        });
        let overlay = self.overlay.current().map(|overlay| match overlay {
            Overlay::Help => keys.popup(),
            Overlay::Rollback(_) => confirm_dialog("Roll back this hunk?", &theme.palette, scale),
        });

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.editor_bg)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::reset_zoom))
            .on_action(cx.listener(Self::toggle_help))
            .on_action(cx.listener(Self::hide_help))
            .on_action(cx.listener(Self::toggle_diff_mode))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .when(hovered, |d| d.cursor_pointer())
            .children(diff_header)
            .child(code)
            .children(footer)
            .children(overlay)
    }
}
