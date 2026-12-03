//! Comments on a line: `c` or a double click writes one under the cursor's line, and Enter sends
//! it to whoever embeds the view. A comment that is sent shows under its line when the cursor is
//! there.

use gpui::{ClipboardItem, Context, Div, Keystroke, div, prelude::*, px};
use jetdiff_core::side::Side;
use jetdiff_viewmodel::{Cursor, ModeState, Viewport};

use super::FileDiffView;
use crate::theme::UiTheme;

/// Sent when a comment is written. `line` is 1-based, and `code` is the text on the line.
#[derive(Debug, Clone)]
pub struct CommentWritten {
    pub path: String,
    pub side: Side,
    pub line: usize,
    pub code: String,
    pub text: String,
}

pub(super) struct Draft {
    cursor: Cursor,
    text: String,
}

pub(super) struct Sent {
    paths: [String; 2],
    cursor: Cursor,
    text: String,
}

impl FileDiffView {
    pub(crate) fn is_writing_comment(&self) -> bool {
        self.draft.is_some()
    }

    /// The cursor where it is, also on Left in Split, and the top of its line in the document.
    fn cursor_with_top(&self, viewport: Viewport) -> (Cursor, Side, f32) {
        match self.mode.state() {
            ModeState::Split(state) => {
                let cursor = state.cursor;
                let layout = state.folding.layout(cursor.side, viewport.line_height);
                (cursor, cursor.side, layout.line_top(cursor.line))
            }
            ModeState::Rows(state) => {
                let row = state.diff.row(state.row);
                let top = state
                    .folding
                    .layout(viewport.line_height)
                    .line_top(state.row);
                (Cursor::new(row.side(), row.line()), Side::Right, top)
            }
        }
    }

    pub(super) fn start_comment(&mut self, cx: &mut Context<Self>) {
        let Some(viewport) = self.viewport() else {
            return;
        };
        if self.paths.iter().all(String::is_empty) {
            return;
        }
        let (cursor, _, _) = self.cursor_with_top(viewport);
        self.draft = Some(Draft {
            cursor,
            text: String::new(),
        });
        cx.notify();
    }

    /// `false` for a key that should go on to whoever is around the view, like Cmd keys.
    pub(super) fn comment_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(draft) = &mut self.draft else {
            return false;
        };
        let platform = k.modifiers.platform;
        match k.key.as_str() {
            "escape" => self.draft = None,
            "enter" if k.modifiers.shift => draft.text.push('\n'),
            "enter" => self.send_comment(cx),
            "backspace" => {
                draft.text.pop();
            }
            "v" if platform => {
                if let Some(text) = cx
                    .read_from_clipboard()
                    .and_then(|c: ClipboardItem| c.text())
                {
                    draft.text.push_str(&text);
                }
            }
            _ if platform => return false,
            _ if !k.modifiers.control => match &k.key_char {
                Some(text) => draft.text.push_str(text),
                None => return true,
            },
            _ => {}
        }
        cx.notify();
        true
    }

    fn send_comment(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.take() else {
            return;
        };
        let text = draft.text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let side = draft.cursor.side;
        let path = self.paths[side.select(0, 1)].clone();
        let code = self
            .mode
            .diff()
            .line(side, draft.cursor.line)
            .trim_end()
            .to_owned();
        self.sent.push(Sent {
            paths: self.paths.clone(),
            cursor: draft.cursor,
            text: text.clone(),
        });
        cx.emit(CommentWritten {
            path,
            side,
            line: draft.cursor.line + 1,
            code,
            text,
        });
        self.show_brief("Comment sent", cx);
    }

    /// Under the cursor's line: the comment being written, or the ones sent on that line.
    pub(super) fn comment_box(&self, theme: &UiTheme, scale: f32) -> Option<Div> {
        let viewport = self.viewport()?;
        let (cursor, side, top) = self.cursor_with_top(viewport);
        let (heading, text, writing) = match &self.draft {
            Some(draft) => (
                "Comment · Enter sends · ⇧Enter new line · Esc cancels",
                format!("{}▏", draft.text),
                true,
            ),
            None => {
                let sent: Vec<&str> = self
                    .sent
                    .iter()
                    .filter(|s| s.paths == self.paths && s.cursor == cursor)
                    .map(|s| s.text.as_str())
                    .collect();
                if sent.is_empty() {
                    return None;
                }
                ("Sent", sent.join("\n\n"), false)
            }
        };
        let y = top - self.scroll.shown().y(side) + viewport.line_height;
        if y < 0. || y > self.viewport_height {
            return None;
        }
        let palette = theme.palette;
        let scaled = |size: f32| px(size * scale);
        Some(
            div()
                .absolute()
                .top(px(y))
                .left(scaled(48.))
                .right(scaled(24.))
                .px(scaled(10.))
                .py(scaled(6.))
                .flex()
                .flex_col()
                .gap(scaled(4.))
                .rounded(scaled(6.))
                .bg(palette.selected)
                .border_1()
                .border_color(if writing {
                    palette.accent
                } else {
                    palette.border
                })
                .child(
                    div()
                        .text_size(scaled(11.))
                        .text_color(palette.muted)
                        .child(heading),
                )
                .child(div().text_color(palette.primary).child(text)),
        )
    }
}
