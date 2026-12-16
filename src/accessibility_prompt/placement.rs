//! Locate Settings without asking for AX, window titles, or screen contents.
use objc2::MainThreadMarker;
use objc2_app_kit::{NSScreen, NSWorkspace};
use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowBounds, kCGWindowLayer, kCGWindowOwnerPID,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, ns_string};

pub(super) const SIZE: NSSize = NSSize::new(232., 244.);
const GAP: f64 = 12.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Placement {
    pub origin: NSPoint,
    pub arrow: Arrow,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Arrow {
    Left,
    Right,
    Up,
    Down,
}

pub(super) fn find(mtm: MainThreadMarker) -> Option<Placement> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    if !app
        .bundleIdentifier()?
        .isEqualToString(ns_string!("com.apple.systempreferences"))
    {
        return None;
    }
    let windows = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        kCGNullWindowID,
    )?;
    // SAFETY: CGWindowListCopyWindowInfo returns immutable window dictionaries
    // keyed by CFString. Their heterogeneous values are checked individually.
    let windows = unsafe { windows.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    let pid = app.processIdentifier();
    let frame = windows
        .iter()
        .filter_map(|row| settings_frame(&row, pid))
        .max_by(|a, b| area(*a).total_cmp(&area(*b)))?;

    let screens = NSScreen::screens(mtm);
    let primary_top = screens.firstObject()?.frame().max().y;
    place(
        frame,
        primary_top,
        screens.iter().map(|screen| screen.visibleFrame()),
    )
}

fn settings_frame(row: &CFDictionary<CFString, CFType>, pid: i32) -> Option<NSRect> {
    let number = |key: &CFString| row.get(key)?.downcast_ref::<CFNumber>()?.as_i32();
    // SAFETY: CoreGraphics exports these constant keys for every supported OS.
    let (owner, layer, bounds) = unsafe { (kCGWindowOwnerPID, kCGWindowLayer, kCGWindowBounds) };
    if number(owner)? != pid || number(layer)? != 0 {
        return None;
    }
    let value = row.get(bounds)?;
    let dict = value.downcast_ref::<CFDictionary>()?;
    let mut frame = NSRect::ZERO;
    // SAFETY: kCGWindowBounds uses the CGRect dictionary representation.
    let valid = unsafe { CGRectMakeWithDictionaryRepresentation(Some(dict), &raw mut frame) };
    (valid
        && frame.size.width >= 300.
        && frame.size.height >= 200.
        && [
            frame.origin.x,
            frame.origin.y,
            frame.size.width,
            frame.size.height,
        ]
        .into_iter()
        .all(f64::is_finite))
    .then_some(frame)
}

fn area(r: NSRect) -> f64 {
    r.size.width * r.size.height
}

fn overlap(a: NSRect, b: NSRect) -> f64 {
    let x = a.max().x.min(b.max().x) - a.min().x.max(b.min().x);
    let y = a.max().y.min(b.max().y) - a.min().y.max(b.min().y);
    x.max(0.) * y.max(0.)
}

fn place(
    mut window: NSRect,
    primary_top: f64,
    screens: impl Iterator<Item = NSRect>,
) -> Option<Placement> {
    // Quartz's origin is the upper left of the *primary* display. AppKit's
    // is its lower left, even for screens above or left of the primary.
    window.origin.y = primary_top - window.max().y;
    let screen = screens
        .filter(|s| {
            overlap(window, *s) > 0. && s.size.width >= SIZE.width && s.size.height >= SIZE.height
        })
        .max_by(|a, b| overlap(window, *a).total_cmp(&overlap(window, *b)))?;
    let left = screen.min().x;
    let bottom = screen.min().y;
    let right = screen.max().x - SIZE.width;
    let top = screen.max().y - SIZE.height;
    let x = (window.mid().x - SIZE.width / 2.).clamp(left, right);
    let y = (window.mid().y - SIZE.height / 2.).clamp(bottom, top);
    let (x, y, arrow) = if window.max().x + GAP <= right {
        (window.max().x + GAP, y, Arrow::Left)
    } else if window.min().x - GAP - SIZE.width >= left {
        (window.min().x - GAP - SIZE.width, y, Arrow::Right)
    } else if window.min().y - GAP - SIZE.height >= bottom {
        (x, window.min().y - GAP - SIZE.height, Arrow::Up)
    } else if window.max().y + GAP <= top {
        (x, window.max().y + GAP, Arrow::Down)
    } else {
        // Maximized Settings: cover the sidebar, not the switches on the right.
        ((left + GAP).min(right), y, Arrow::Right)
    };
    Some(Placement {
        origin: NSPoint::new(x, y),
        arrow,
    })
}

#[cfg(test)]
mod tests {
    use super::super::rect;
    use super::*;

    #[test]
    fn follows_settings_across_displays_with_different_origins() {
        let primary = rect(0., 40., 1440., 832.);
        let second = rect(-1280., 900., 1280., 760.);
        let at = |w| place(w, 900., [primary, second].into_iter()).unwrap();
        let right = at(rect(50., 100., 740., 600.));
        assert_eq!(right.origin, NSPoint::new(802., 500. - SIZE.height / 2.));
        let left = at(rect(-830., -650., 800., 400.));
        assert_eq!(
            left.origin,
            NSPoint::new(-842. - SIZE.width, 1350. - SIZE.height / 2.)
        );
        assert_eq!(left.arrow, Arrow::Right);
        let crossing = at(rect(-560., -350., 720., 500.));
        assert!(crossing.origin.x < 0. && crossing.origin.y >= second.min().y);
    }

    #[test]
    fn cramped_display_uses_free_space_then_keeps_switches_clear() {
        let screen = rect(0., 30., 990., 840.);
        let at = |w| place(w, 900., [screen].into_iter());
        let below = at(rect(20., 60., 940., 440.)).unwrap();
        assert_eq!(below.origin.y + SIZE.height + GAP, 400.);
        assert_eq!(below.arrow, Arrow::Up);
        let above = at(rect(20., 400., 940., 440.)).unwrap();
        assert_eq!(above.origin.y, 500. + GAP);
        assert_eq!(above.arrow, Arrow::Down);
        let full = at(rect(0., 0., 990., 900.)).unwrap();
        assert!(full.origin.x + SIZE.width < screen.mid().x);
        assert!(at(rect(0., 1000., 800., 500.)).is_none());
        assert!(place(screen, 900., std::iter::empty()).is_none());
    }
}
