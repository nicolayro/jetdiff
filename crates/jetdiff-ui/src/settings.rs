//! Settings for the whole app. Whoever opens the window sets them with `cx.set_global`.

use gpui::Global;

use jetdiff_app::Config;
use jetdiff_app::walkthrough::Writer;
use jetdiff_viewmodel::Theme;

use crate::theme::UiTheme;

pub struct Settings {
    pub theme: UiTheme,
    /// Where zoom starts, and where `ResetZoom` goes back to.
    pub font_size: f32,
    /// Where folding starts. `f` switches for the session.
    pub fold_unchanged: bool,
    /// The diff mode at startup. `v` switches.
    pub unified: bool,
    pub side_panel_open: bool,
    /// Only the files in the side panel, without the folders. `t` switches for all views.
    pub flat_file_list: bool,
    pub walkthrough: Writer,
    /// Shown at the right of the keymap bar.
    pub version: &'static str,
    /// Only `?` and the notifications in the keymap bar, without the version.
    pub compact_keymap_bar: bool,
}

impl Global for Settings {}

impl Settings {
    /// `version` is shown at the right of the keymap bar. It is the version of the app that shows
    /// the views, which is jetdiff's own only in the jetdiff app.
    pub fn new(config: &Config, version: &'static str) -> Self {
        Self {
            theme: UiTheme::new(&Theme::built_in()),
            font_size: config.font_size,
            fold_unchanged: config.fold_unchanged,
            unified: config.unified,
            side_panel_open: config.side_panel.open,
            flat_file_list: false,
            walkthrough: Writer {
                command: config.walkthrough.command.clone(),
                model: config.walkthrough.model.clone(),
                language: config.walkthrough.language.clone(),
            },
            version,
            compact_keymap_bar: false,
        }
    }
}
