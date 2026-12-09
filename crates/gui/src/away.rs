//! Is anyone at this PC? Locking Windows (Win+L) and disconnecting a Remote Desktop session send
//! the window no focus change, so a chat left open would go on sending read receipts to nobody.
//! The window asks the session itself, every couple of seconds while it has focus. The question
//! only ever reads: nothing here locks, disconnects or changes the session.

/// The session is away when it is not the active one (disconnected, shadowing, idle in the
/// logon screen) or when it is locked. A lock flag that cannot be read counts as unlocked: a
/// working connect state alone then decides. Only Windows asks; the tests run it everywhere.
#[cfg(any(windows, test))]
pub fn away(active: bool, locked: Option<bool>) -> bool {
    !active || locked == Some(true)
}

/// True while the session is locked or disconnected. Anywhere but Windows: never.
pub fn is_away() -> bool {
    // Tests run in whatever session the machine has, and a disconnected Remote Desktop one
    // counts as away: they always see someone at the PC.
    if cfg!(test) {
        return false;
    }
    #[cfg(windows)]
    {
        match win::query() {
            Some((active, locked)) => away(active, locked),
            // Could not ask: counted as present, so a failing call never silences reads.
            None => false,
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    use windows::core::PWSTR;
    use windows::Win32::System::RemoteDesktop::{
        WTSActive, WTSConnectState, WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx,
        WTSINFOEXW, WTS_CONNECTSTATE_CLASS, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
    };

    /// `WTS_SESSIONSTATE_LOCK`: the flag value of a locked session (1 is unlocked).
    const LOCKED: i32 = 0;
    const UNLOCKED: i32 = 1;

    /// (connected and active, locked) for this process's own session. The lock flag is None
    /// when the second question fails.
    pub fn query() -> Option<(bool, Option<bool>)> {
        // SAFETY: both calls fill a buffer the system allocates; it is read once, as the type
        // the information class documents, and freed with `WTSFreeMemory`.
        unsafe {
            let mut buf = PWSTR::null();
            let mut len = 0u32;
            WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                WTS_CURRENT_SESSION,
                WTSConnectState,
                &mut buf,
                &mut len,
            )
            .ok()?;
            let state = if buf.is_null() || (len as usize) < std::mem::size_of::<i32>() {
                None
            } else {
                Some(*(buf.0 as *const WTS_CONNECTSTATE_CLASS))
            };
            WTSFreeMemory(buf.0 as *mut c_void);
            let active = state? == WTSActive;

            let mut buf = PWSTR::null();
            let mut len = 0u32;
            let asked = WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                WTS_CURRENT_SESSION,
                WTSSessionInfoEx,
                &mut buf,
                &mut len,
            );
            let locked = if asked.is_ok()
                && !buf.is_null()
                && (len as usize) >= std::mem::size_of::<WTSINFOEXW>()
            {
                let info = &*(buf.0 as *const WTSINFOEXW);
                // Level 1 is the only one defined; any other leaves the flag unread.
                if info.Level == 1 {
                    match info.Data.WTSInfoExLevel1.SessionFlags {
                        LOCKED => Some(true),
                        UNLOCKED => Some(false),
                        _ => None,
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if !buf.is_null() {
                WTSFreeMemory(buf.0 as *mut c_void);
            }
            Some((active, locked))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_or_disconnected_session_is_away_and_an_active_unlocked_one_is_not() {
        assert!(!away(true, Some(false)));
        assert!(away(true, Some(true)), "locked");
        assert!(away(false, Some(false)), "disconnected");
        assert!(away(false, Some(true)));
        assert!(!away(true, None), "an unreadable lock flag is not a lock");
        assert!(
            away(false, None),
            "not active is away whatever the flag says"
        );
    }

    /// Reads the real session of the machine the test runs on. Ignored by default: a build
    /// server may have no interactive session. Run with `--ignored` at a logged-in PC.
    #[test]
    #[ignore = "reads the real Windows session"]
    #[cfg(windows)]
    fn the_session_this_test_runs_in_is_active_and_unlocked() {
        assert_eq!(win::query(), Some((true, Some(false))));
        assert!(!is_away());
    }
}
