//! Whether the fullscreen window must hold itself above the taskbar.
//!
//! SDL's borderless fullscreen covers the monitor; a shell that keeps its taskbar on top still
//! paints over it, and only an explicit topmost window wins. Topmost is sticky, so the hold is
//! dropped when focus leaves: Alt+Tab and taskbar previews need to come back.

/// The state this pass needs: fullscreen and focused, else released.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn want(fullscreen: bool, focused: bool) -> bool {
    fullscreen && focused
}

/// `Some(state)` when the window's applied z-order differs from `want`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn step(want: bool, actual: bool) -> Option<bool> {
    (want != actual).then_some(want)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_only_while_fullscreen_and_focused() {
        assert!(want(true, true));
        assert!(!want(true, false), "focus loss must release the hold");
        assert!(!want(false, true), "windowed never rides above the shell");
        assert!(!want(false, false));
    }

    #[test]
    fn applies_each_transition_once() {
        assert_eq!(step(true, false), Some(true));
        assert_eq!(step(true, true), None, "a steady frame makes no call");
        assert_eq!(step(false, true), Some(false));
        assert_eq!(step(false, false), None);
        assert_eq!(
            step(true, false),
            Some(true),
            "an external clear re-asserts"
        );
    }
}
