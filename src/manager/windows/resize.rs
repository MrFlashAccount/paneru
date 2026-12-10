//! Bounded native resize transactions. Staging never changes the layout origin.

use bevy::math::IRect;
use tracing::debug;

use super::resize_staging_origin;
use crate::errors::Result;
use crate::manager::{Origin, Size};
use crate::platform::WinID;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Intent {
    Layout,
    RestoreOversized,
}

/// Native attribute operations, separated so tests can reproduce `WindowServer`
/// accepting a size write without actually applying the requested width.
pub(super) trait Backend {
    fn frame(&self) -> IRect;
    fn read_frame(&mut self) -> Result<IRect>;
    fn set_size(&mut self, size: Size) -> Result<()>;
    fn set_position(&mut self, origin: Origin) -> Result<()>;
    fn size_is_settable(&self) -> Result<bool>;
}

pub(super) fn apply(
    backend: &mut impl Backend,
    window_id: WinID,
    size: Size,
    intent: Intent,
) -> Result<IRect> {
    let original = backend.frame();
    backend.set_size(size)?;
    let mut staged = false;
    let mut previous = original;
    let resized = (|| {
        for attempt in 1..=3 {
            let actual = backend.read_frame()?;
            debug!(target: "paneru::restore_diagnostics", event = "ax_size_readback",
                window_id, requested_width = size.x, actual_width = actual.width(),
                actual_x = actual.min.x, attempt, ?intent);
            let origin = resize_staging_origin(previous, actual, size.x);
            let origin = if origin.is_none()
                && intent == Intent::RestoreOversized
                && attempt == 1
                && actual.width() <= original.width()
                && actual.width() < size.x
                && backend.size_is_settable()?
            {
                // A screen-wide window has no room to grow at all from x=0.
                // A persisted oversized target permits one reversible probe;
                // ordinary layout writes still require observed width growth.
                Some(actual.min.with_x(actual.min.x - (size.x - actual.width())))
            } else {
                origin
            };
            let Some(origin) = origin else {
                return Ok(actual);
            };
            debug!(target: "paneru::restore_diagnostics", event = "ax_resize_staging",
                window_id, requested_width = size.x, actual_width = actual.width(),
                staging_x = origin.x, return_x = original.min.x, attempt, ?intent);
            staged = true;
            previous = actual;
            backend.set_position(origin)?;
            backend.set_size(size)?;
        }
        backend.read_frame()
    })();

    if !staged {
        return resized;
    }
    // Also runs after a staged size/position/readback error. Do not leave the
    // window at a temporary offscreen origin or persist that temporary frame.
    backend.set_position(original.min)?;
    let final_frame = backend.read_frame()?;
    debug!(target: "paneru::restore_diagnostics", event = "ax_resize_returned",
        window_id, requested_width = size.x, actual_width = final_frame.width(),
        expected_x = original.min.x, actual_x = final_frame.min.x,
        expected_y = original.min.y, actual_y = final_frame.min.y);
    resized.map(|_| final_frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::Error;

    struct NativeWindow {
        frame: IRect,
        right_edge: i32,
        settable: bool,
        maximum_width: Option<i32>,
        fail_staged_size: bool,
        fail_staged_read: bool,
        moved: bool,
        writes: usize,
    }

    impl NativeWindow {
        fn new(origin_x: i32, display_width: i32) -> Self {
            Self {
                frame: IRect::from_corners(
                    Origin::new(origin_x, 39),
                    Origin::new(origin_x + display_width, 1328),
                ),
                right_edge: origin_x + display_width,
                settable: true,
                maximum_width: None,
                fail_staged_size: false,
                fail_staged_read: false,
                moved: false,
                writes: 0,
            }
        }
    }

    impl Backend for NativeWindow {
        fn frame(&self) -> IRect {
            self.frame
        }

        fn read_frame(&mut self) -> Result<IRect> {
            if self.moved && self.fail_staged_read {
                self.fail_staged_read = false;
                return Err(Error::InvalidWindow);
            }
            Ok(self.frame)
        }

        fn set_size(&mut self, size: Size) -> Result<()> {
            self.writes += 1;
            if self.moved && self.fail_staged_size {
                return Err(Error::InvalidWindow);
            }
            if self.settable {
                let width = size.x.min(self.right_edge - self.frame.min.x);
                let width = self.maximum_width.map_or(width, |limit| width.min(limit));
                self.frame.max = self.frame.min + size.with_x(width);
            }
            Ok(())
        }

        fn set_position(&mut self, origin: Origin) -> Result<()> {
            let size = self.frame.size();
            self.moved = true;
            self.frame = IRect::from_corners(origin, origin + size);
            Ok(())
        }

        fn size_is_settable(&self) -> Result<bool> {
            Ok(self.settable)
        }
    }

    #[test]
    fn restored_150_percent_grows_from_screen_width_and_returns_to_original_origin() {
        for origin_x in [0, 2056, -2056] {
            let mut window = NativeWindow::new(origin_x, 2056);
            let original = window.frame;
            let frame = apply(
                &mut window,
                1,
                Size::new(3084, 1289),
                Intent::RestoreOversized,
            )
            .unwrap();
            assert_eq!(frame.width(), 3084);
            assert_eq!(frame.min, original.min);
            assert_eq!(window.frame, frame);
        }
    }

    #[test]
    fn ordinary_zero_growth_resize_does_not_stage() {
        let mut window = NativeWindow::new(0, 2056);
        let original = window.frame;
        assert_eq!(
            apply(&mut window, 1, Size::new(3084, 1289), Intent::Layout).unwrap(),
            original
        );
        assert!(!window.moved);
    }

    #[test]
    fn ordinary_partial_growth_still_completes_without_moving_the_final_origin() {
        let mut window = NativeWindow::new(-514, 2056);
        window.right_edge = 2056;
        let original = window.frame;
        let frame = apply(&mut window, 1, Size::new(3084, 1289), Intent::Layout).unwrap();
        assert_eq!(frame.width(), 3084);
        assert_eq!(frame.min, original.min);
    }

    #[test]
    fn restored_offscreen_window_can_recover_when_the_initial_write_shrinks_it() {
        let mut window = NativeWindow::new(2051, 2056);
        window.right_edge = 2056;
        let original = window.frame;
        let frame = apply(
            &mut window,
            1,
            Size::new(3084, 1289),
            Intent::RestoreOversized,
        )
        .unwrap();
        assert_eq!(frame.width(), 3084);
        assert_eq!(frame.min, original.min);
    }

    #[test]
    fn fixed_size_windows_are_not_moved_even_during_restore() {
        let mut window = NativeWindow::new(0, 2056);
        window.settable = false;
        let original = window.frame;
        assert_eq!(
            apply(
                &mut window,
                1,
                Size::new(3084, 1289),
                Intent::RestoreOversized
            )
            .unwrap(),
            original
        );
        assert!(!window.moved);
    }

    #[test]
    fn application_maximum_width_cannot_cause_unbounded_staging() {
        let mut window = NativeWindow::new(0, 2056);
        window.maximum_width = Some(2056);
        let original = window.frame;
        assert_eq!(
            apply(
                &mut window,
                1,
                Size::new(3084, 1289),
                Intent::RestoreOversized
            )
            .unwrap(),
            original
        );
        assert!(window.writes <= 2);
    }

    #[test]
    fn staged_size_error_still_returns_to_original_origin() {
        let mut window = NativeWindow::new(0, 2056);
        window.fail_staged_size = true;
        let original = window.frame;
        assert!(
            apply(
                &mut window,
                1,
                Size::new(3084, 1289),
                Intent::RestoreOversized
            )
            .is_err()
        );
        assert_eq!(window.frame.min, original.min);
    }

    #[test]
    fn staged_readback_error_still_returns_to_original_origin() {
        let mut window = NativeWindow::new(0, 2056);
        window.fail_staged_read = true;
        let original = window.frame;
        assert!(
            apply(
                &mut window,
                1,
                Size::new(3084, 1289),
                Intent::RestoreOversized
            )
            .is_err()
        );
        assert_eq!(window.frame.min, original.min);
    }
}
