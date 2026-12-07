//! What the window's own events say about whether anyone can see it: a focus change, and a size
//! of nothing (minimised) or of something (restored). Decided from the event alone: Slint runs
//! the event filter before it updates its own minimised flag, so asking the window at that
//! point would still give the old answer.

use std::path::PathBuf;

use slint::winit_030::winit::event::WindowEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Focus(bool),
    Minimised(bool),
}

/// A file dragged from the file manager: over the window, away again, or dropped on it. The
/// window system sends one event per file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drag {
    Over(PathBuf),
    Left,
    Dropped(PathBuf),
}

/// The drag an event is part of, or None for any other event.
pub fn drag_of(ev: &WindowEvent) -> Option<Drag> {
    match ev {
        WindowEvent::HoveredFile(p) => Some(Drag::Over(p.clone())),
        WindowEvent::HoveredFileCancelled => Some(Drag::Left),
        WindowEvent::DroppedFile(p) => Some(Drag::Dropped(p.clone())),
        _ => None,
    }
}

/// The change an event makes, or None for an event that does not touch either.
pub fn change_of(ev: &WindowEvent) -> Option<Change> {
    match ev {
        WindowEvent::Focused(f) => Some(Change::Focus(*f)),
        WindowEvent::Resized(size) => Some(Change::Minimised(size.width == 0 || size.height == 0)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use slint::winit_030::winit::dpi::PhysicalSize;

    use super::*;

    fn resized(w: u32, h: u32) -> WindowEvent {
        WindowEvent::Resized(PhysicalSize::new(w, h))
    }

    #[test]
    fn minimising_is_a_size_of_nothing_and_restoring_any_size() {
        assert_eq!(change_of(&resized(0, 0)), Some(Change::Minimised(true)));
        assert_eq!(change_of(&resized(0, 600)), Some(Change::Minimised(true)));
        assert_eq!(change_of(&resized(800, 0)), Some(Change::Minimised(true)));
        assert_eq!(
            change_of(&resized(1280, 800)),
            Some(Change::Minimised(false))
        );
        assert_eq!(change_of(&resized(1, 1)), Some(Change::Minimised(false)));
    }

    #[test]
    fn a_minimise_then_a_restore_ends_not_minimised() {
        let mut minimised = false;
        for ev in [resized(1280, 800), resized(0, 0), resized(1280, 800)] {
            if let Some(Change::Minimised(m)) = change_of(&ev) {
                minimised = m;
            }
        }
        assert!(!minimised, "the restore is not forgotten");
    }

    #[test]
    fn a_drag_over_the_window_is_one_event_per_file() {
        let p = PathBuf::from("C:/a/b.txt");
        assert_eq!(
            drag_of(&WindowEvent::HoveredFile(p.clone())),
            Some(Drag::Over(p.clone()))
        );
        assert_eq!(
            drag_of(&WindowEvent::HoveredFileCancelled),
            Some(Drag::Left)
        );
        assert_eq!(
            drag_of(&WindowEvent::DroppedFile(p.clone())),
            Some(Drag::Dropped(p))
        );
        assert_eq!(drag_of(&WindowEvent::Focused(true)), None);
        assert_eq!(change_of(&WindowEvent::HoveredFileCancelled), None);
    }

    #[test]
    fn focus_loss_and_gain_are_read_from_the_event() {
        assert_eq!(
            change_of(&WindowEvent::Focused(false)),
            Some(Change::Focus(false))
        );
        assert_eq!(
            change_of(&WindowEvent::Focused(true)),
            Some(Change::Focus(true))
        );
        assert_eq!(change_of(&WindowEvent::CloseRequested), None);
        assert_eq!(change_of(&WindowEvent::Destroyed), None);
    }
}
