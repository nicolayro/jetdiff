//! `NextDiff` and `PreviousDiff` past the last hunk in the file. As in IntelliJ, the first one says
//! that the next one goes on to the next file, and the second goes there.

use jetdiff_viewmodel::Command;

/// A `NextDiff` or `PreviousDiff` that found no more hunks in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PastLastHunk {
    forward: bool,
    goes_on: bool,
}

impl PastLastHunk {
    pub fn forward(&self) -> bool {
        self.forward
    }

    /// The command before was the same, with the same result, so this one goes on to the next file.
    pub fn goes_on(&self) -> bool {
        self.goes_on
    }

    /// Shown for the first one, when there is a file to go on to.
    pub fn hint(&self) -> &'static str {
        if self.forward {
            "Press F7 again to go to the next file"
        } else {
            "Press Shift+F7 again to go to the previous file"
        }
    }
}

/// The direction of the last `NextDiff` or `PreviousDiff` that found no more hunks, until the user
/// does something else in the diff.
#[derive(Debug, Default)]
pub struct PastLastHunkMemory {
    forward: Option<bool>,
}

impl PastLastHunkMemory {
    /// Before every command in the diff, also the ones the diff mode doesn't run, like zoom or `y`.
    pub fn before(&mut self, command: Command) {
        if direction(command).is_none() {
            self.forget();
        }
    }

    /// After a command the diff mode ran. `changed` is from its `Outcome`.
    pub fn after(&mut self, command: Command, changed: bool) -> Option<PastLastHunk> {
        let Some(forward) = direction(command).filter(|_| !changed) else {
            self.forget();
            return None;
        };
        let goes_on = self.forward.take() == Some(forward);
        if !goes_on {
            self.forward = Some(forward);
        }
        Some(PastLastHunk { forward, goes_on })
    }

    pub fn forget(&mut self) {
        self.forward = None;
    }
}

/// Forward for `NextDiff`, back for `PreviousDiff`.
fn direction(command: Command) -> Option<bool> {
    match command {
        Command::NextDiff => Some(true),
        Command::PreviousDiff => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEXT: Command = Command::NextDiff;
    const PREVIOUS: Command = Command::PreviousDiff;

    fn past(forward: bool, goes_on: bool) -> Option<PastLastHunk> {
        Some(PastLastHunk { forward, goes_on })
    }

    #[test]
    fn a_step_to_a_hunk_is_not_past_the_last() {
        let mut memory = PastLastHunkMemory::default();
        assert_eq!(memory.after(NEXT, true), None);
        assert_eq!(memory.after(PREVIOUS, true), None);
    }

    #[test]
    fn the_second_step_past_the_last_hunk_goes_on() {
        let mut memory = PastLastHunkMemory::default();
        assert_eq!(memory.after(NEXT, false), past(true, false));
        assert_eq!(memory.after(NEXT, false), past(true, true));
        assert_eq!(memory.after(PREVIOUS, false), past(false, false));
        assert_eq!(memory.after(PREVIOUS, false), past(false, true));
    }

    #[test]
    fn after_going_on_the_hint_comes_again() {
        let mut memory = PastLastHunkMemory::default();
        memory.after(NEXT, false);
        memory.after(NEXT, false);
        assert_eq!(memory.after(NEXT, false), past(true, false));
    }

    #[test]
    fn the_other_direction_starts_over() {
        let mut memory = PastLastHunkMemory::default();
        memory.after(NEXT, false);
        assert_eq!(memory.after(PREVIOUS, false), past(false, false));
        assert_eq!(memory.after(NEXT, false), past(true, false));
    }

    #[test]
    fn another_command_or_a_click_starts_over() {
        let mut memory = PastLastHunkMemory::default();
        memory.after(NEXT, false);
        assert_eq!(memory.after(Command::MoveDown, true), None);
        assert_eq!(memory.after(NEXT, false), past(true, false));
        memory.forget();
        assert_eq!(memory.after(NEXT, false), past(true, false));
    }

    #[test]
    fn a_command_the_diff_mode_does_not_run_starts_over() {
        let mut memory = PastLastHunkMemory::default();
        memory.after(NEXT, false);
        memory.before(NEXT);
        assert_eq!(memory.after(NEXT, false), past(true, true));
        memory.after(NEXT, false);
        memory.before(Command::CopyCursorLocation);
        assert_eq!(memory.after(NEXT, false), past(true, false));
    }

    #[test]
    fn a_step_to_a_hunk_starts_over() {
        let mut memory = PastLastHunkMemory::default();
        memory.after(NEXT, false);
        memory.after(PREVIOUS, true);
        assert_eq!(memory.after(NEXT, false), past(true, false));
    }
}
