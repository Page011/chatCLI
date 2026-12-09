//! How much room the screen gives the window. The smallest window grows with the zoom (at 200%
//! it is 1520 x 960), so it is capped to the screen's usable area: on Windows the work area (the
//! taskbar left out), elsewhere the monitor the window is on. The window's own frame takes a
//! little of it. The cap never goes under the smallest window at zoom 100 (or under its zoomed
//! size when the zoom is below 100), so a very small screen keeps the old minimum.

use slint::winit_030::WinitWindowAccessor;

/// The smallest window at zoom 100, in logical pixels (the `min-width` and `min-height` of the
/// window before the zoom).
pub const MIN_SIZE: (f32, f32) = (760.0, 480.0);
/// What the window's frame and title bar take from the screen, in logical pixels.
const FRAME: (f32, f32) = (16.0, 48.0);

/// The room the window's content may ask for, in logical pixels: `screen` physical pixels at
/// `scale`, less the frame, and not less than the smallest window at `zoom`.
pub fn limit(screen: (u32, u32), scale: f32, zoom: f32) -> (f32, f32) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let floor = (MIN_SIZE.0 * zoom.min(1.0), MIN_SIZE.1 * zoom.min(1.0));
    (
        (screen.0 as f32 / scale - FRAME.0).max(floor.0),
        (screen.1 as f32 / scale - FRAME.1).max(floor.1),
    )
}

/// The screen's usable size in physical pixels, when it can be told.
pub fn screen_of(window: &slint::Window) -> Option<(u32, u32)> {
    work_area().or_else(|| {
        window
            .with_winit_window(|w| {
                w.current_monitor()
                    .map(|m| (m.size().width, m.size().height))
            })
            .flatten()
    })
}

#[cfg(windows)]
fn work_area() -> Option<(u32, u32)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let mut r = RECT::default();
    // SAFETY: `r` is a RECT, which is what SPI_GETWORKAREA writes.
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(std::ptr::from_mut(&mut r).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    (w > 0 && h > 0).then_some((w as u32, h as u32))
}

#[cfg(not(windows))]
fn work_area() -> Option<(u32, u32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_room_is_the_screen_in_logical_pixels_less_the_frame() {
        // A 1920 x 1040 work area at scale 1.5.
        assert_eq!(limit((1920, 1040), 1.5, 2.0), (1264.0, 645.3333));
        assert_eq!(limit((1920, 1040), 1.0, 2.0), (1904.0, 992.0));
    }

    #[test]
    fn a_tiny_screen_keeps_the_old_minimum_and_a_small_zoom_its_smaller_one() {
        assert_eq!(limit((600, 400), 1.0, 1.0), (760.0, 480.0));
        assert_eq!(limit((600, 400), 1.0, 2.0), (760.0, 480.0));
        assert_eq!(limit((300, 300), 1.0, 0.8), (608.0, 384.0));
    }

    #[test]
    fn a_scale_of_nothing_is_taken_as_one() {
        assert_eq!(limit((1000, 800), 0.0, 1.0), (984.0, 752.0));
    }
}
