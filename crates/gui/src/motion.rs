//! Whether the window animates: the `[gui] motion` setting, and for "system" the operating
//! system's own switch. Windows has one (Settings > Accessibility > Visual effects > Animation
//! effects); the other systems are taken to want motion. The answer goes to the theme, which turns
//! every duration to 0 when it is off.

use chatcli_core::settings::GuiMotion;

/// Animations on or off for `setting`, given what the system says (`None`: it cannot say).
pub fn enabled(setting: GuiMotion, system: Option<bool>) -> bool {
    match setting {
        GuiMotion::On => true,
        GuiMotion::Off => false,
        GuiMotion::System => system.unwrap_or(true),
    }
}

/// The system's animation setting. Only Windows has one to read: anywhere else this is `None`
/// without asking.
pub fn system_animations() -> Option<bool> {
    #[cfg(windows)]
    {
        win::animations()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    /// "Animation effects" for windows of programs. None when the question fails.
    pub fn animations() -> Option<bool> {
        // A BOOL is an i32. SAFETY: the call writes one BOOL into `on`, which lives past it.
        let mut on: i32 = 1;
        let read = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(std::ptr::addr_of_mut!(on).cast::<c_void>()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        read.ok().map(|()| on != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_and_off_ignore_the_system_and_system_follows_it() {
        for system in [None, Some(true), Some(false)] {
            assert!(enabled(GuiMotion::On, system));
            assert!(!enabled(GuiMotion::Off, system));
        }
        assert!(enabled(GuiMotion::System, Some(true)));
        assert!(!enabled(GuiMotion::System, Some(false)));
        assert!(
            enabled(GuiMotion::System, None),
            "a system that cannot say wants motion"
        );
    }

    /// Only Windows has a setting to read: the other systems never ask.
    #[test]
    #[cfg(not(windows))]
    fn off_windows_the_system_is_never_asked() {
        assert_eq!(system_animations(), None);
    }

    /// Windows answers (a read can fail on a server with no desktop, so only the shape is checked).
    #[test]
    #[cfg(windows)]
    fn on_windows_the_system_is_asked() {
        let answer = system_animations();
        assert_eq!(
            enabled(GuiMotion::System, answer),
            answer.unwrap_or(true),
            "the setting 'system' is exactly the answer"
        );
    }
}
