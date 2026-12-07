//! Whether the fullscreen window must hold itself above the taskbar.
//!
//! SDL's borderless fullscreen covers the monitor; a shell that keeps its taskbar on top still
//! paints over it, and only an explicit topmost window wins. Topmost is sticky, so the hold is
//! dropped when focus leaves: Alt+Tab and taskbar previews need to come back.

/// What the window should ask the OS for, from its own state.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hold {
    /// The applied state, so a steady frame costs no Win32 call.
    held: bool,
}

impl Hold {
    /// The state this frame needs: fullscreen and focused, else released.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn want(fullscreen: bool, focused: bool) -> bool {
        fullscreen && focused
    }

    /// `Some(state)` when the window must change, `None` on a steady frame.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn step(&mut self, want: bool) -> Option<bool> {
        (self.held != want).then(|| {
            self.held = want;
            want
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_only_while_fullscreen_and_focused() {
        assert!(Hold::want(true, true));
        assert!(!Hold::want(true, false), "focus loss must release the hold");
        assert!(!Hold::want(false, true), "windowed never rides above the shell");
        assert!(!Hold::want(false, false));
    }

    #[test]
    fn applies_each_transition_once() {
        let mut h = Hold::default();
        assert_eq!(h.step(true), Some(true));
        assert_eq!(h.step(true), None, "a steady frame makes no call");
        assert_eq!(h.step(false), Some(false));
        assert_eq!(h.step(false), None);
        assert_eq!(h.step(true), Some(true), "re-entering fullscreen re-asserts");
    }
}
