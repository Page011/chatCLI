//! On Windows the window takes its title-bar and taskbar icons from the exe's own icon
//! resource, so the small sizes show the two-bar drawing the icon file holds for them. Slint's
//! `icon` property (the full 256 px mark) stays as the picture for every other system and as the
//! fallback here.

use chatcli_core::log;
use slint::winit_030::winit::dpi::PhysicalSize;
use slint::winit_030::winit::platform::windows::{IconExtWindows, WindowExtWindows};
use slint::winit_030::winit::window::{Icon, Window};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Timer};
use std::time::Duration;

/// The resource id `icon.rc` gives the icon.
const RESOURCE_ID: u16 = 1;
/// How long after the loop starts the window has had its first icon from Slint.
const DELAY: Duration = Duration::from_millis(200);
/// The title bar's icon and the taskbar's, in pixels at 100% scale. Windows draws taskbar
/// buttons at 24 px, not the 32 px of a classic big icon: a 32 px icon there is shrunk and its
/// slanted edges blur, so the taskbar gets the 24 px drawing (30 and 36 px at 125% and 150%).
const SMALL_PX: f64 = 16.0;
const BIG_PX: f64 = 24.0;

/// Sets the icons just after the event loop starts: Slint puts its own icon on the window as
/// it opens, so an earlier call would be overwritten.
pub fn apply_soon<C: ComponentHandle + 'static>(component: &C) {
    let weak = component.as_weak();
    Timer::single_shot(DELAY, move || {
        if let Some(c) = weak.upgrade() {
            apply(c.window());
        }
    });
}

/// A failure is logged and the Slint icon stays.
fn apply(window: &slint::Window) {
    let done = window.with_winit_window(set);
    match done {
        Some(Ok(())) => {}
        Some(Err(e)) => log::error("gui", &format!("window icon: {e}")),
        None => log::error("gui", "window icon: no window to set it on"),
    }
}

fn set(w: &Window) -> Result<(), String> {
    let scale = w.scale_factor();
    let load = |px: f64| {
        let side = (px * scale).round() as u32;
        Icon::from_resource(RESOURCE_ID, Some(PhysicalSize::new(side, side)))
            .map_err(|e| e.to_string())
    };
    let small = load(SMALL_PX)?;
    let big = load(BIG_PX)?;
    w.set_window_icon(Some(small));
    w.set_taskbar_icon(Some(big));
    Ok(())
}
